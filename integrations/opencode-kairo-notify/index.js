// kairo-notify: forwards OpenCode attention events (permission requests and
// forms) to the watch through kairo-relay's /api/private/commands endpoint.
//
// Credentials are resolved without keeping them in opencode.json:
//   1. ~/.config/kairo/relay.json ({"endpoint": "...", "token": "..."}), or options.configFile
//   2. options.endpoint / options.token
//   3. KAIRO_RELAY_ENDPOINT / KAIRO_RELAY_TOKEN (or options.tokenEnv)
import crypto from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import {
  KUI_TEMPLATE_ID_MAX,
  KUI_TEMPLATE_ID_MIN,
  applyFormOption,
  buildFormFill,
  createInteractiveForm,
  describeFormAnswer,
  renderResultDocument,
  updateFormHint,
  updateInteractiveFormDocument,
  validateFormAnswer,
} from "./kui-form.js";

export const TITLE_MAX_BYTES = 63;
export const BODY_MAX_BYTES = 255;
export const SOURCE_MAX_BYTES = 63;
export const ACTION_LABEL_MAX_BYTES = 23;
const DEDUPE_TTL_MS = 10 * 60 * 1000;

function text(value) {
  return typeof value === "string" ? value.trim() : "";
}

function expandHome(file) {
  if (file === "~") return os.homedir();
  if (file.startsWith("~/")) return path.join(os.homedir(), file.slice(2));
  return file;
}

export function truncateUtf8(value, maxBytes) {
  const input = typeof value === "string" ? value : String(value ?? "");
  if (Buffer.byteLength(input, "utf8") <= maxBytes) return input;
  let used = 0;
  let out = "";
  for (const char of input) {
    const size = Buffer.byteLength(char, "utf8");
    if (used + size > maxBytes) break;
    used += size;
    out += char;
  }
  return out;
}

export function normalizeEndpoint(raw) {
  let endpoint = text(raw);
  if (!endpoint) return "";
  if (endpoint.startsWith("wss://")) endpoint = "https://" + endpoint.slice(6);
  else if (endpoint.startsWith("ws://")) endpoint = "http://" + endpoint.slice(5);
  endpoint = endpoint.replace(/\/+$/, "");
  endpoint = endpoint.replace(/\/ws\/(device|client)$/, "");
  return endpoint.replace(/\/+$/, "");
}

export function readRelayConfig(options = {}) {
  let endpoint = "";
  let token = "";

  const configFile = options.configFile;
  if (configFile !== false) {
    const file = expandHome(text(configFile) || "~/.config/kairo/relay.json");
    try {
      const raw = JSON.parse(fs.readFileSync(file, "utf8"));
      endpoint = text(raw?.endpoint);
      token = text(raw?.token);
    } catch (error) {
      if (error?.code !== "ENOENT") {
        console.warn(`[kairo-notify] unable to read ${file}: ${error?.message || error}`);
      }
    }
  }

  const endpointEnv = text(options.endpointEnv) || "KAIRO_RELAY_ENDPOINT";
  const tokenEnv = text(options.tokenEnv) || "KAIRO_RELAY_TOKEN";
  endpoint = text(options.endpoint) || text(process.env[endpointEnv]) || endpoint;
  token = text(options.token) || text(process.env[tokenEnv]) || token;
  return { endpoint: normalizeEndpoint(endpoint), token };
}

function joinLimited(items, limit = 2) {
  const shown = items.slice(0, limit).join("、");
  return items.length > limit ? `${shown} 等 ${items.length} 项` : shown;
}

function formatPermission(data, vibrate) {
  const id = text(data?.id);
  if (!id) return null;
  const action = text(data?.action) || text(data?.permission) || "执行操作";
  const resources = Array.isArray(data?.resources)
    ? data.resources.map(text).filter(Boolean)
    : Array.isArray(data?.patterns)
      ? data.patterns.map(text).filter(Boolean)
      : [];
  let body = action;
  if (resources.length > 0) body += `：${joinLimited(resources)}`;
  const message = text(data?.message);
  if (message) body += `\n${message}`;
  return {
    key: `permission:${id}`,
    title: "OpenCode 需要授权",
    body,
    vibrate,
  };
}

function formatForm(form, vibrate) {
  const id = text(form?.id);
  if (!id) return null;
  const fields = Array.isArray(form?.fields) ? form.fields : [];
  // OpenCode V2 uses a generic form title ("Questions"); prefer the first
  // field's title so the notification summary shows the actual question.
  const title = text(fields[0]?.title) || text(form?.title) || "有问题需要确认";
  const count = fields.length > 0 ? `（${fields.length} 个问题）` : "";
  return {
    key: `form:${id}`,
    title: "OpenCode 等待你的回答",
    body: `${title}${count}`,
    vibrate,
  };
}

function formatCompletion(event, sessionTitle, vibrate) {
  const data = event.data || {};
  const sessionID = text(data.sessionID);
  if (!sessionID) return null;
  const failed = event.type === "session.execution.failed";
  const error = failed ? (text(data.error?.message) || "未知错误") : "";
  // Keep the session title in the notification's logical title; buildNotifyBody
  // maps it to the watch notification's source field and uses "opencode" as
  // the watch title. The completion status lives in the body.
  const title = sessionTitle || (failed ? "OpenCode 任务失败" : "OpenCode 任务已完成");
  const body = failed
    ? `执行失败：${error}`
    : sessionTitle
      ? "任务已完成，点按查看结果"
      : "本次回复已完成，点按查看结果";
  return {
    key: `completion:${text(event.id) || `${sessionID}:${event.created || Date.now()}`}`,
    sessionID,
    title,
    body,
    vibrate,
  };
}

export function formatEvent(event, options = {}) {
  if (!event || typeof event !== "object") return null;
  const vibrate = options.vibrate !== false;
  const type = event.type;
  const data = event.data;
  const sessionTitle = text(options.sessionTitle) || text(event.sessionTitle);

  if (type === "permission.asked") return formatPermission(data, vibrate);
  if (type === "form.created") return formatForm(data?.form, vibrate);
  // V2 execution lifecycle: a message/turn finished (success or failure).
  if (type === "session.execution.succeeded" || type === "session.execution.failed") {
    return formatCompletion(event, sessionTitle, vibrate);
  }
  // OpenCode 1 fallback for the same completion.
  if (type === "session.idle") {
    const data = event.data || {};
    if (!text(data.sessionID)) return null;
    return formatCompletion(
      { ...event, type: "session.execution.succeeded" },
      sessionTitle || text(data.title),
      vibrate,
    );
  }
  // OpenCode 1 legacy question event; harmless fallback for older servers.
  if (type === "question.asked") {
    const id = text(data?.id);
    if (!id) return null;
    const questions = Array.isArray(data?.questions) ? data.questions : [];
    const first = text(questions[0]?.question) || text(questions[0]?.header) || "有问题需要确认";
    const count = questions.length > 1 ? `（共 ${questions.length} 个问题）` : "";
    return {
      key: `question:${id}`,
      title: "OpenCode 等待你的回答",
      body: `${first}${count}`,
      vibrate,
    };
  }
  return null;
}

const VIBRATION_PRESETS = new Set(["click", "double_click", "heavy", "alert", "tick"]);

function notificationVibration(notification, options) {
  const vibrate = notification.vibrate !== false;
  if (!vibrate) return { vibrate };
  const preset = text(options.vibrationPreset);
  if (preset) {
    if (!VIBRATION_PRESETS.has(preset)) {
      console.warn(
        `[kairo-notify] unknown vibrationPreset "${preset}"; expected click, double_click, heavy, alert, tick`,
      );
      return { vibrate };
    }
    return { vibrate, preset };
  }
  if (Array.isArray(options.vibrationPattern) && options.vibrationPattern.length > 0) {
    const pattern = options.vibrationPattern.map((step) => Number(step));
    if (
      pattern.length <= 16 &&
      pattern.every((step) => Number.isInteger(step) && step >= 1 && step <= 5000)
    ) {
      return { vibrate, pattern };
    }
    console.warn("[kairo-notify] vibrationPattern must contain 1-16 integers between 1 and 5000 ms");
  }
  return { vibrate };
}

// Direct UI pages are opened without a notification, so they need their own
// vibrate command. Notifications fall back to the system default vibration,
// while a standalone vibrate action requires an explicit mode.
export function buildVibrateAction(options = {}) {
  const vibration = notificationVibration({ vibrate: options.vibrate !== false }, options);
  if (!vibration.vibrate) return null;
  if (vibration.preset) return { type: "vibrate", preset: vibration.preset };
  if (vibration.pattern) return { type: "vibrate", pattern: vibration.pattern };
  return { type: "vibrate", duration_ms: 250 };
}

export function buildNotifyBody(notification, options = {}) {
  const ttl = Number.isFinite(options.ttlSec) && options.ttlSec > 0 ? Math.round(options.ttlSec) : 120;
  const commandSource = truncateUtf8(text(options.source) || "opencode", SOURCE_MAX_BYTES).trim() || "opencode";
  // Watch card header is always "opencode"; the event's title (permission
  // prompt, session title, completion status) is shown as the source field.
  const title = truncateUtf8("opencode", TITLE_MAX_BYTES);
  const source = truncateUtf8(text(notification.title) || commandSource, SOURCE_MAX_BYTES).trim() || commandSource;
  const action = {
    type: "notify",
    title,
    body: truncateUtf8(notification.body, BODY_MAX_BYTES),
    source,
    ...notificationVibration(notification, options),
    reminder: options.reminder === true,
    events: options.events === true,
  };
  if (action.events) {
    const label = truncateUtf8(text(options.actionLabel) || "打开", ACTION_LABEL_MAX_BYTES);
    const numericId = Number(options.actionId ?? 1);
    action.action_label = label;
    action.action_id = String(
      Number.isInteger(numericId) && numericId >= 0 && numericId <= 4294967295 ? numericId : 1,
    );
    if (options.actionLabel && Buffer.byteLength(text(options.actionLabel), "utf8") > ACTION_LABEL_MAX_BYTES) {
      console.warn("[kairo-notify] actionLabel truncated to 23 UTF-8 bytes");
    }
  }
  if (
    action.events &&
    Number.isInteger(notification.uiTemplateId) &&
    notification.uiTemplateId >= 1 &&
    notification.uiTemplateId <= 255
  ) {
    action.ui = notification.uiTemplateId;
  }
  return {
    action,
    source: commandSource,
    ttl_sec: Math.min(Math.max(ttl, 5), 3600),
  };
}

// OpenCode can load the same plugin in more than one process (for example the
// server and the TUI host). In-memory de-duplication cannot see the other
// process, so claim each notification with an atomic lock file in a shared
// temp directory. Returns null when another process already claimed it.
function claimSharedLock(lockDir, scope, key, ttlMs) {
  try {
    fs.mkdirSync(lockDir, { recursive: true, mode: 0o700 });
  } catch {
    return { release() {} };
  }
  const digest = crypto
    .createHash("sha256")
    .update(`${scope}\n${key}`)
    .digest("hex");
  const file = path.join(lockDir, `${digest}.lock`);
  const now = Date.now();
  for (let attempt = 0; attempt < 3; attempt++) {
    try {
      const fd = fs.openSync(file, "wx", 0o600);
      fs.writeSync(fd, JSON.stringify({ at: now, pid: process.pid, scope, key }));
      fs.closeSync(fd);
      return {
        release() {
          try {
            fs.unlinkSync(file);
          } catch {}
        },
      };
    } catch (error) {
      if (error?.code !== "EEXIST") {
        // Locking is best-effort; never suppress a notification because the
        // lock directory is unavailable.
        return { release() {} };
      }
      try {
        const stat = fs.statSync(file);
        if (now - stat.mtimeMs > ttlMs) {
          fs.unlinkSync(file);
          continue;
        }
      } catch (statError) {
        if (statError?.code === "ENOENT") continue;
        return { release() {} };
      }
      return null;
    }
  }
  return null;
}

function pruneSharedLocks(lockDir, maxAgeMs) {
  try {
    const cutoff = Date.now() - maxAgeMs;
    for (const name of fs.readdirSync(lockDir)) {
      if (!name.endsWith(".lock")) continue;
      const file = path.join(lockDir, name);
      try {
        if (fs.statSync(file).mtimeMs < cutoff) fs.unlinkSync(file);
      } catch {}
    }
  } catch {}
}

export function createCommandSender(config, options = {}) {
  const fetchImpl = options.fetchImpl || globalThis.fetch;
  return async function sendAction(action, overrides = {}) {
    if (typeof fetchImpl !== "function") throw new Error("fetch is unavailable");
    const ttl =
      Number.isFinite(overrides.ttlSec) && overrides.ttlSec > 0
        ? Math.min(Math.max(Math.round(overrides.ttlSec), 5), 3600)
        : 120;
    const commandSource =
      truncateUtf8(text(overrides.source) || text(options.source) || "opencode", SOURCE_MAX_BYTES).trim() || "opencode";
    const response = await fetchImpl(`${config.endpoint}/api/private/commands`, {
      method: "POST",
      headers: {
        authorization: `Bearer ${config.token}`,
        "content-type": "application/json",
        accept: "application/json",
      },
      body: JSON.stringify({ action, source: commandSource, ttl_sec: ttl }),
      signal: AbortSignal.timeout(8000),
    });
    if (!response.ok) {
      let detail = "";
      try {
        detail = (await response.text()).slice(0, 200);
      } catch {}
      throw new Error(`relay HTTP ${response.status}${detail ? `: ${detail}` : ""}`);
    }
    try {
      return await response.json();
    } catch {
      return null;
    }
  };
}

export function createNotifier(config, options = {}) {
  const sendAction = createCommandSender(config, options);
  return async function send(notification) {
    const payload = buildNotifyBody(notification, options);
    return sendAction(payload.action, { ttlSec: payload.ttl_sec, source: payload.source });
  };
}

export function relayClientUrl(endpoint, token) {
  const base = normalizeEndpoint(endpoint);
  const wsBase = base.replace(/^https:/, "wss:").replace(/^http:/, "ws:");
  return `${wsBase}/ws/client?token=${encodeURIComponent(token)}`;
}

export function createRelayEventClient(config, onEvent, options = {}) {
  const WebSocketImpl = options.WebSocket === undefined ? globalThis.WebSocket : options.WebSocket;
  if (typeof WebSocketImpl !== "function") return null;
  let closed = false;
  let socket = null;
  let timer = null;
  let attempts = 0;

  const schedule = () => {
    if (closed) return;
    const delay = Math.min(30000, 500 * 2 ** Math.min(attempts, 6));
    attempts += 1;
    timer = setTimeout(connect, delay);
    timer.unref?.();
  };

  const connect = () => {
    if (closed) return;
    try {
      socket = new WebSocketImpl(relayClientUrl(config.endpoint, config.token));
    } catch {
      schedule();
      return;
    }
    socket.addEventListener("message", (message) => {
      if (closed) return;
      let frame;
      try {
        const raw =
          typeof message.data === "string"
            ? message.data
            : Buffer.from(message.data).toString("utf8");
        frame = JSON.parse(raw);
      } catch {
        return;
      }
      try {
        onEvent(frame);
      } catch (error) {
        console.warn(`[kairo-notify] relay event handler failed: ${error?.message || error}`);
      }
    });
    socket.addEventListener("open", () => {
      attempts = 0;
    });
    socket.addEventListener("error", () => {
      try {
        socket?.close();
      } catch {}
    });
    socket.addEventListener("close", () => {
      if (closed) return;
      socket = null;
      schedule();
    });
  };

  connect();
  return {
    close() {
      closed = true;
      if (timer) clearTimeout(timer);
      try {
        socket?.close();
      } catch {}
    },
  };
}

export default {
  id: "kairo-notify",
  setup(ctx) {
    const options = ctx?.options || {};
    const config = readRelayConfig(options);
    if (!config.endpoint || !config.token) {
      console.warn("[kairo-notify] relay endpoint/token not configured; notifications disabled");
      return () => {};
    }
    if (typeof ctx?.event?.subscribe !== "function") {
      console.warn("[kairo-notify] event subscription unavailable; notifications disabled");
      return () => {};
    }

    const send = createNotifier(config, options);
    const sendAction = createCommandSender(config, options);
    const controller = new AbortController();
    const pending = new Set();
    const sent = new Map();
    const sessionTitles = new Map();
    const lastCompletion = new Map();
    const activeForms = new Map();
    const resultTimers = new Map();
    const wsImpl = options.WebSocket === undefined ? globalThis.WebSocket : options.WebSocket;
    const interactiveForms =
      options.interactiveForms !== false &&
      typeof ctx?.session?.form?.reply === "function" &&
      typeof wsImpl === "function";
    let nextActionId = 1;
    let nextTemplateId = KUI_TEMPLATE_ID_MIN;
    const dedupeMs = Number.isFinite(options.dedupeMs) && options.dedupeMs >= 0 ? options.dedupeMs : DEDUPE_TTL_MS;
    const completionDedupeMs =
      Number.isFinite(options.completionDedupeMs) && options.completionDedupeMs >= 0
        ? options.completionDedupeMs
        : 2000;
    const trackCompletions = options.completions !== false;
    const resultPageTtlMs =
      Number.isFinite(options.resultPageTtlMs) && options.resultPageTtlMs >= 0
        ? options.resultPageTtlMs
        : 15000;
    const lockRoot = path.join(
      expandHome(text(options.dedupeDir) || os.tmpdir()),
      "kairo-notify-locks",
    );
    // Share locks only between plugin instances targeting the same relay.
    const lockScope = crypto.createHash("sha256").update(config.endpoint).digest("hex").slice(0, 16);
    pruneSharedLocks(lockRoot, 24 * 60 * 60 * 1000);

    const prune = (now) => {
      for (const [key, at] of sent) {
        if (now - at > dedupeMs) sent.delete(key);
      }
      for (const [sessionID, at] of lastCompletion) {
        if (now - at > completionDedupeMs) lastCompletion.delete(sessionID);
      }
      if (sessionTitles.size > 200) {
        const oldest = sessionTitles.keys().next().value;
        sessionTitles.delete(oldest);
      }
    };

    const rememberSession = (event) => {
      const data = event?.data;
      if (!data) return;
      const id =
        event.type === "session.created"
          ? text(data.sessionID) || text(data.id) || text(data.info?.id)
          : text(data.sessionID);
      const title = text(data.title) || text(data.info?.title);
      if (!id || !title) return;
      sessionTitles.delete(id);
      sessionTitles.set(id, title);
    };

    const extractTitle = (result) => {
      if (!result || typeof result !== "object") return "";
      return (
        text(result.title) ||
        text(result.data?.title) ||
        text(result.data?.data?.title) ||
        text(result.data?.info?.title) ||
        text(result.info?.title)
      );
    };

    const lookupSessionTitle = async (sessionID) => {
      const sessionApi = ctx?.session;
      if (!sessionID || typeof sessionApi?.get !== "function") return "";
      // OpenCode V2 exposes ctx.session.get(input, options). Try the known
      // input shapes; older or test doubles may accept a bare session id.
      const calls = [[{ sessionID }], [{ path: { id: sessionID } }], [sessionID]];
      for (const args of calls) {
        try {
          const title = extractTitle(await sessionApi.get(...args));
          if (title) return title;
        } catch {
          // Try the next calling convention.
        }
      }
      return "";
    };

    const allocateActionId = () => {
      const id = nextActionId;
      nextActionId = nextActionId >= 4294967295 ? 1 : nextActionId + 1;
      return id;
    };

    const clearResultTimer = (id) => {
      const timer = resultTimers.get(id);
      if (!timer) return;
      clearTimeout(timer);
      resultTimers.delete(id);
    };

    const allocateTemplateId = () => {
      const span = KUI_TEMPLATE_ID_MAX - KUI_TEMPLATE_ID_MIN + 1;
      for (let i = 0; i < span; i++) {
        const candidate = nextTemplateId;
        nextTemplateId =
          nextTemplateId >= KUI_TEMPLATE_ID_MAX ? KUI_TEMPLATE_ID_MIN : nextTemplateId + 1;
        if (!activeForms.has(candidate)) {
          clearResultTimer(candidate);
          return candidate;
        }
      }
      clearResultTimer(KUI_TEMPLATE_ID_MIN);
      return KUI_TEMPLATE_ID_MIN;
    };

    const queueUiDelete = (id) => {
      clearResultTimer(id);
      const task = Promise.resolve()
        .then(() => sendAction({ type: "ui_delete", id }, { ttlSec: options.ttlSec }))
        .catch((error) => {
          console.warn(`[kairo-notify] ui_delete failed for template ${id}: ${error?.message || error}`);
        })
        .finally(() => {
          pending.delete(task);
        });
      pending.add(task);
      return task;
    };

    const cleanupTemplate = (id) => {
      queueUiDelete(id);
    };

    const scheduleResultCleanup = (state) => {
      const id = state.templateId;
      clearResultTimer(id);
      if (resultPageTtlMs <= 0) {
        cleanupTemplate(id);
        return;
      }
      const timer = setTimeout(() => {
        resultTimers.delete(id);
        cleanupTemplate(id);
      }, resultPageTtlMs);
      timer.unref?.();
      resultTimers.set(id, timer);
    };

    const removeActiveForm = (state, deleteTemplate = true) => {
      if (!state) return;
      if (activeForms.get(state.templateId) === state) activeForms.delete(state.templateId);
      if (deleteTemplate) queueUiDelete(state.templateId);
    };

    const prepareInteractiveForm = (form) => {
      if (!interactiveForms) return null;
      const templateId = allocateTemplateId();
      const state = createInteractiveForm(form, templateId, allocateActionId, {
        allowCancel: typeof ctx?.session?.form?.cancel === "function",
      });
      if (!state) return null;
      while (activeForms.size >= 4) {
        const oldest = activeForms.values().next().value;
        if (!oldest) break;
        removeActiveForm(oldest);
      }
      activeForms.set(state.templateId, state);
      return state;
    };

    const formatApiError = (error) => {
      if (!error) return "未知错误";
      if (typeof error === "string") return error;
      return (
        text(error.message) ||
        text(error.data?.message) ||
        text(error.error?.message) ||
        JSON.stringify(error).slice(0, 160)
      );
    };

    const invokeFormApi = async (method, payload) => {
      const formApi = ctx?.session?.form;
      if (typeof formApi?.[method] !== "function") {
        throw new Error(`session.form.${method} is unavailable`);
      }
      const result = await formApi[method](payload);
      if (result && typeof result === "object" && result.error) {
        throw new Error(formatApiError(result.error));
      }
      return result;
    };

    const sendFormPage = async (state) => {
      const document = updateInteractiveFormDocument(state);
      if (!document) throw new Error("form page exceeds watch limits");
      await sendAction(
        { type: "ui_store", id: state.templateId, persist: false, document },
        { ttlSec: options.ttlSec },
      );
    };

    const sendFormFill = async (state) => {
      await sendAction(
        { type: "ui_fill", id: state.templateId, values: buildFormFill(state) },
        { ttlSec: options.ttlSec },
      );
    };

    const openInteractiveForm = async (state, notification) => {
      await sendFormPage(state);
      await sendFormFill(state);
      // reminder=true makes the watch wake its screen and show the
      // notification directly; opening it renders the stored KUI template.
      const formOptions = {
        ...options,
        reminder: true,
        events: true,
        actionLabel: options.actionLabel || "回答",
      };
      const payload = buildNotifyBody(
        { ...notification, uiTemplateId: state.templateId },
        formOptions,
      );
      return sendAction(payload.action, {
        ttlSec: payload.ttl_sec,
        source: payload.source,
      });
    };

    const refreshFormUi = async (state) => {
      if (activeForms.get(state.templateId) !== state) return;
      // The template is stored once with placeholders; updates only send fill
      // values so the watch re-renders in place without re-uploading the page.
      await sendFormFill(state);
    };

    const showResultPage = async (state, { status, message }) => {
      if (activeForms.get(state.templateId) === state) activeForms.delete(state.templateId);
      const document = renderResultDocument(state, { status, message });
      if (!document) {
        cleanupTemplate(state.templateId);
        return;
      }
      state.document = document;
      let stored = false;
      try {
        await sendAction(
          { type: "ui_store", id: state.templateId, persist: false, document },
          { ttlSec: options.ttlSec },
        );
        stored = true;
      } catch (error) {
        console.warn(
          `[kairo-notify] result page store failed for template ${state.templateId}: ${error?.message || error}`,
        );
      }
      if (!stored) {
        cleanupTemplate(state.templateId);
        return;
      }
      try {
        await sendAction(
          { type: "ui_fill", id: state.templateId, values: {} },
          { ttlSec: options.ttlSec },
        );
      } catch (error) {
        console.warn(
          `[kairo-notify] result page refresh failed for template ${state.templateId}: ${error?.message || error}`,
        );
      }
      scheduleResultCleanup(state);
    };

    const replyActiveForm = async (state, answer, options = {}) => {
      if (activeForms.get(state.templateId) !== state) return false;
      // Ignore the matching form.replied event triggered by this RPC so it
      // cannot delete the result page before we render it.
      state.finishing = true;
      try {
        await invokeFormApi("reply", {
          sessionID: state.sessionID,
          formID: state.formID,
          answer,
        });
      } catch (error) {
        state.finishing = false;
        state.hint = "提交失败";
        console.warn(
          `[kairo-notify] form reply failed for ${state.formID}: ${formatApiError(error)}`,
        );
        try {
          await refreshFormUi(state);
        } catch {}
        return false;
      }
      console.log(`[kairo-notify] answered ${state.formID}`);
      const summary = describeFormAnswer(state, answer);
      await showResultPage(state, {
        status: options.status || "已提交",
        message: options.message || (summary ? `已提交：\n${summary}` : "已提交给 OpenCode"),
      });
      return true;
    };

    const cancelActiveForm = async (state) => {
      if (activeForms.get(state.templateId) !== state) return false;
      state.finishing = true;
      try {
        await invokeFormApi("cancel", {
          sessionID: state.sessionID,
          formID: state.formID,
        });
      } catch (error) {
        state.finishing = false;
        state.hint = "取消失败";
        console.warn(
          `[kairo-notify] form cancel failed for ${state.formID}: ${formatApiError(error)}`,
        );
        try {
          await refreshFormUi(state);
        } catch {}
        return false;
      }
      console.log(`[kairo-notify] cancelled ${state.formID}`);
      await showResultPage(state, { status: "已取消", message: "已取消提问" });
      return true;
    };

    const handleWatchAction = async (state, action) => {
      if (activeForms.get(state.templateId) !== state || state.busy) return;
      state.busy = true;
      try {
        if (action.kind === "answer" || action.kind === "choose" || action.kind === "toggle") {
          const result = applyFormOption(state, action.fi, action.oi);
          if (!result.changed) {
            state.hint = result.error || "无效选项";
            try {
              await refreshFormUi(state);
            } catch {}
            return;
          }
          if (action.kind === "answer") {
            const validated = validateFormAnswer(state.fields, state.answers);
            if (!validated.ok) {
              state.hint = validated.error;
              try {
                await refreshFormUi(state);
              } catch {}
              return;
            }
            await replyActiveForm(state, validated.answer);
            return;
          }
          updateFormHint(state);
          try {
            await refreshFormUi(state);
          } catch (error) {
            console.warn(
              `[kairo-notify] updating form page failed for template ${state.templateId}: ${error?.message || error}`,
            );
          }
          return;
        }
        if (action.kind === "skip") {
          await replyActiveForm(state, {}, { status: "已跳过", message: "已跳过此题" });
          return;
        }
        if (action.kind === "submit") {
          const validated = validateFormAnswer(state.fields, state.answers);
          if (!validated.ok) {
            state.hint = validated.error;
            try {
              await refreshFormUi(state);
            } catch {}
            return;
          }
          await replyActiveForm(state, validated.answer);
          return;
        }
        if (action.kind === "cancel") {
          await cancelActiveForm(state);
        }
      } catch (error) {
        console.warn(
          `[kairo-notify] watch action failed for ${state.formID}: ${error?.message || error}`,
        );
      } finally {
        state.busy = false;
      }
    };

    const handleRelayEvent = (frame) => {
      if (controller.signal.aborted) return;
      if (!frame || typeof frame !== "object" || frame.type !== "event" || frame.name !== "notify.event") {
        return;
      }
      let data = frame.data;
      if (typeof data === "string") {
        try {
          data = JSON.parse(data);
        } catch {
          return;
        }
      }
      if (!data || typeof data !== "object" || data.kind !== "ui") return;
      const templateId = Number(data.notificationId);
      const actionId = Number(data.actionId);
      if (!Number.isInteger(templateId) || !Number.isInteger(actionId)) return;
      const state = activeForms.get(templateId);
      if (!state) return;
      const action = state.actions.get(actionId);
      if (!action) return;
      const task = Promise.resolve()
        .then(() => handleWatchAction(state, action))
        .catch((error) => {
          console.warn(
            `[kairo-notify] relay action handling failed for ${state.formID}: ${error?.message || error}`,
          );
        })
        .finally(() => {
          pending.delete(task);
        });
      pending.add(task);
    };

    const relayClient = interactiveForms
      ? createRelayEventClient(config, handleRelayEvent, { WebSocket: wsImpl })
      : null;

    const handleEvent = (event) => {
      if (!event || typeof event !== "object") return;
      rememberSession(event);
      if (event.type === "form.replied" || event.type === "form.cancelled") {
        const formID = text(event.data?.id) || text(event.data?.formID);
        const sessionID = text(event.data?.sessionID);
        for (const state of [...activeForms.values()]) {
          if (
            !state.finishing &&
            state.formID === formID &&
            (!sessionID || state.sessionID === sessionID)
          ) {
            removeActiveForm(state);
          }
        }
        return;
      }
      const isCompletion =
        event.type === "session.execution.succeeded" ||
        event.type === "session.execution.failed" ||
        event.type === "session.idle";
      if (!trackCompletions && isCompletion) return;
      const sessionID = text(event.data?.sessionID);
      let notification = formatEvent(event, {
        vibrate: options.vibrate,
        sessionTitle: sessionTitles.get(sessionID),
      });
      if (!notification) return;
      const now = Date.now();
      prune(now);
      if (sent.has(notification.key)) return;
      // OpenCode 1 and 2 may emit both session.idle and an execution event for
      // the same completed turn; only remind once per session burst.
      if (isCompletion && notification.sessionID && lastCompletion.has(notification.sessionID)) return;
      const keyLock = claimSharedLock(
        lockRoot,
        lockScope,
        `key:${notification.key}`,
        isCompletion ? completionDedupeMs : dedupeMs,
      );
      if (!keyLock) return;
      const sessionLock =
        isCompletion && notification.sessionID
          ? claimSharedLock(
              lockRoot,
              lockScope,
              `completion-session:${notification.sessionID}`,
              completionDedupeMs,
            )
          : null;
      if (isCompletion && notification.sessionID && !sessionLock) {
        keyLock.release();
        return;
      }
      sent.set(notification.key, now);
      if (isCompletion && notification.sessionID) lastCompletion.set(notification.sessionID, now);
      let interactive = null;
      if (event.type === "form.created" && interactiveForms) {
        try {
          interactive = prepareInteractiveForm(event.data?.form);
        } catch (error) {
          console.warn(`[kairo-notify] unable to build watch form: ${error?.message || error}`);
          interactive = null;
        }
      }
      const needsTitle = Boolean(isCompletion && notification.sessionID) && !sessionTitles.get(notification.sessionID);
      const task = Promise.resolve()
        .then(async () => {
          if (needsTitle) {
            const title = await lookupSessionTitle(notification.sessionID);
            if (title) {
              sessionTitles.delete(notification.sessionID);
              sessionTitles.set(notification.sessionID, title);
              notification = formatEvent(event, {
                vibrate: options.vibrate,
                sessionTitle: title,
              }) || notification;
            }
          }
          if (interactive) {
            try {
              return await openInteractiveForm(interactive, notification);
            } catch (error) {
              console.warn(
                `[kairo-notify] interactive form setup failed for ${notification.key}: ${error?.message || error}`,
              );
              removeActiveForm(interactive);
              return;
            }
          }
          return send(notification);
        })
        .then((result) => {
          const id = result?.command?.id;
          console.log(`[kairo-notify] sent ${notification.key}${id ? ` (${id})` : ""}`);
        })
        .catch((error) => {
          // Allow a later retry if delivery failed.
          sent.delete(notification.key);
          keyLock.release();
          sessionLock?.release();
          if (isCompletion && notification.sessionID && lastCompletion.get(notification.sessionID) === now) {
            lastCompletion.delete(notification.sessionID);
          }
          console.warn(`[kairo-notify] send failed for ${notification.key}: ${error?.message || error}`);
        })
        .finally(() => {
          pending.delete(task);
        });
      pending.add(task);
    };

    const consume = async () => {
      try {
        for await (const event of ctx.event.subscribe({ signal: controller.signal })) {
          if (controller.signal.aborted) break;
          handleEvent(event);
        }
      } catch (error) {
        if (!controller.signal.aborted) {
          console.warn(`[kairo-notify] event subscription failed: ${error?.message || error}`);
        }
      }
    };
    const consumer = consume();

    return async () => {
      controller.abort();
      relayClient?.close();
      for (const state of [...activeForms.values()]) removeActiveForm(state);
      for (const id of [...resultTimers.keys()]) {
        clearResultTimer(id);
        cleanupTemplate(id);
      }
      while (pending.size > 0) {
        await Promise.allSettled([...pending]);
      }
      await consumer.catch(() => {});
    };
  },
};
