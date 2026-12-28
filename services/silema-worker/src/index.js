const DYNAMIC_GETS = new Set([
  "/api/public/status",
  "/api/public/silema",
]);
const STREAMS = new Set([
  "/api/public/status/stream",
  "/api/public/silema/stream",
]);
const INTERACTION = "/api/public/silema/interaction";
const MAX_INTERACTION_BODY = 4096;

function routeFor(pathname) {
  if (DYNAMIC_GETS.has(pathname)) {
    return { kind: "dynamic", upstreamPath: pathname, methods: ["GET", "HEAD"] };
  }
  if (STREAMS.has(pathname)) {
    return { kind: "stream", upstreamPath: pathname, methods: ["GET"] };
  }
  if (pathname === INTERACTION) {
    return { kind: "interaction", upstreamPath: pathname, methods: ["GET", "POST"] };
  }
  return null;
}

function baseResponseHeaders() {
  return {
    "Cache-Control": "no-store",
    "CDN-Cache-Control": "no-store",
    "Cloudflare-CDN-Cache-Control": "no-store",
    "X-Content-Type-Options": "nosniff",
  };
}

function textResponse(status, message, extraHeaders = {}) {
  return new Response(message + "\n", {
    status,
    headers: {
      "Content-Type": "text/plain; charset=utf-8",
      ...baseResponseHeaders(),
      ...extraHeaders,
    },
  });
}

function jsonResponse(status, payload, extraHeaders = {}) {
  return new Response(JSON.stringify(payload), {
    status,
    headers: {
      "Content-Type": "application/json; charset=utf-8",
      ...baseResponseHeaders(),
      ...extraHeaders,
    },
  });
}

async function readLimitedText(request) {
  const declared = request.headers.get("Content-Length");
  if (declared !== null && Number(declared) > MAX_INTERACTION_BODY) {
    return { tooLarge: true, text: "" };
  }
  if (!request.body) return { tooLarge: false, text: "" };

  const reader = request.body.getReader();
  const chunks = [];
  let total = 0;
  try {
    for (;;) {
      const { done, value } = await reader.read();
      if (done) break;
      total += value.byteLength;
      if (total > MAX_INTERACTION_BODY) {
        await reader.cancel();
        return { tooLarge: true, text: "" };
      }
      chunks.push(value);
    }
  } finally {
    reader.releaseLock();
  }
  const merged = new Uint8Array(total);
  let offset = 0;
  for (const chunk of chunks) {
    merged.set(chunk, offset);
    offset += chunk.byteLength;
  }
  return { tooLarge: false, text: new TextDecoder().decode(merged) };
}

async function proxy(request, env, route, url) {
  if (!env.SILEMA_PROXY_SECRET) {
    return textResponse(500, "worker proxy secret is not configured");
  }

  const upstream = new URL(route.upstreamPath + url.search, env.UPSTREAM_ORIGIN);
  const headers = new Headers();
  for (const name of [
    "accept",
    "accept-language",
    "content-type",
    "origin",
    "referer",
    "user-agent",
  ]) {
    const value = request.headers.get(name);
    if (value !== null) headers.set(name, value);
  }
  if (route.kind === "stream") {
    headers.set("Accept", "text/event-stream");
    headers.set("Accept-Encoding", "identity");
  }
  const clientIP = request.headers.get("CF-Connecting-IP");
  if (clientIP) headers.set("X-Silema-Client-IP", clientIP);
  headers.set("X-Silema-Proxy-Secret", env.SILEMA_PROXY_SECRET);

  const init = {
    method: request.method,
    headers,
    redirect: "manual",
  };
  if (request.method === "POST") {
    const body = await readLimitedText(request);
    if (body.tooLarge) return jsonResponse(413, { error: "request body too large" });
    init.body = body.text;
  }

  let response;
  try {
    response = await fetch(upstream.toString(), init);
  } catch (error) {
    console.error("silema upstream fetch failed", route.kind, route.upstreamPath, error && error.name);
    return textResponse(502, "upstream unavailable");
  }

  const responseHeaders = new Headers(response.headers);
  // Status JSON, SSE, and interaction responses must never be cached.
  responseHeaders.set("Cache-Control", "no-store");
  responseHeaders.set("CDN-Cache-Control", "no-store");
  responseHeaders.set("Cloudflare-CDN-Cache-Control", "no-store");
  responseHeaders.set("X-Content-Type-Options", "nosniff");

  const nullBody = request.method === "HEAD" || response.status === 204 || response.status === 304;
  return new Response(nullBody ? null : response.body, {
    status: response.status,
    statusText: response.statusText,
    headers: responseHeaders,
  });
}

export default {
  async fetch(request, env) {
    const url = new URL(request.url);
    const route = routeFor(url.pathname);
    if (!route) return textResponse(404, "not found");
    if (!route.methods.includes(request.method)) {
      return textResponse(405, "method not allowed", { Allow: route.methods.join(", ") });
    }

    return proxy(request, env, route, url);
  },
};
