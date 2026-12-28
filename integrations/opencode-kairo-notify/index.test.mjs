import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { buildFormFill, createInteractiveForm, updateInteractiveFormDocument } from "./kui-form.js";
import plugin, {
  BODY_MAX_BYTES,
  TITLE_MAX_BYTES,
  buildNotifyBody,
  buildVibrateAction,
  createNotifier,
  formatEvent,
  normalizeEndpoint,
  readRelayConfig,
  truncateUtf8,
} from "./index.js";

test("normalizes websocket device endpoints to a relay base URL", () => {
  assert.equal(normalizeEndpoint("wss://relay.example.com/ws/device"), "https://relay.example.com");
  assert.equal(normalizeEndpoint("ws://127.0.0.1:8787/ws/client/"), "http://127.0.0.1:8787");
  assert.equal(normalizeEndpoint("https://relay.example.com///"), "https://relay.example.com");
  assert.equal(normalizeEndpoint(""), "");
});

test("reads relay config from file with env and option overrides", () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "kairo-notify-"));
  const file = path.join(dir, "relay.json");
  fs.writeFileSync(file, JSON.stringify({ endpoint: "wss://file.example/ws/device", token: "file-token" }));
  try {
    assert.deepEqual(readRelayConfig({ configFile: file, tokenEnv: "KAIRO_TEST_MISSING" }), {
      endpoint: "https://file.example",
      token: "file-token",
    });
    process.env.KAIRO_TEST_TOKEN = "env-token";
    process.env.KAIRO_TEST_ENDPOINT = "https://env.example";
    assert.deepEqual(
      readRelayConfig({ configFile: file, endpointEnv: "KAIRO_TEST_ENDPOINT", tokenEnv: "KAIRO_TEST_TOKEN" }),
      { endpoint: "https://env.example", token: "env-token" },
    );
    assert.deepEqual(
      readRelayConfig({
        configFile: file,
        endpointEnv: "KAIRO_TEST_ENDPOINT",
        tokenEnv: "KAIRO_TEST_TOKEN",
        endpoint: "https://opt.example",
        token: "opt-token",
      }),
      { endpoint: "https://opt.example", token: "opt-token" },
    );
    assert.deepEqual(readRelayConfig({ configFile: path.join(dir, "missing.json"), tokenEnv: "KAIRO_TEST_MISSING" }), {
      endpoint: "",
      token: "",
    });
  } finally {
    delete process.env.KAIRO_TEST_TOKEN;
    delete process.env.KAIRO_TEST_ENDPOINT;
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test("formats permission and form events", () => {
  const permission = formatEvent({
    type: "permission.asked",
    data: {
      id: "per_1",
      action: "bash",
      resources: ["rm -rf build", "git status", "npm test"],
      message: "allow command?",
    },
  });
  assert.equal(permission.key, "permission:per_1");
  assert.equal(permission.title, "OpenCode 需要授权");
  assert.match(permission.body, /^bash：rm -rf build、git status 等 3 项/);
  assert.match(permission.body, /allow command\?/);
  assert.equal(permission.vibrate, true);

  const form = formatEvent({
    type: "form.created",
    data: { form: { id: "frm_1", title: "我应该继续吗？", fields: [{}, {}] } },
  });
  assert.equal(form.key, "form:frm_1");
  assert.equal(form.title, "OpenCode 等待你的回答");
  assert.equal(form.body, "我应该继续吗？（2 个问题）");

  const questionForm = formatEvent({
    type: "form.created",
    data: {
      form: {
        id: "frm_2",
        title: "Questions",
        fields: [{ title: "理性讨论", description: "谁是中推圈最可爱的人？（可多选）" }],
      },
    },
  });
  assert.equal(questionForm.body, "理性讨论（1 个问题）");

  assert.equal(formatEvent({ type: "session.idle", data: {} }), null);
  assert.equal(formatEvent({ type: "permission.asked", data: {} }), null);
  assert.equal(formatEvent({ type: "form.created", data: { form: {} } }), null);
});

test("formats task completion and failure events", () => {
  const done = formatEvent(
    { type: "session.execution.succeeded", id: "evt_1", data: { sessionID: "ses_1" } },
    { sessionTitle: "修复插件通知" },
  );
  assert.equal(done.key, "completion:evt_1");
  assert.equal(done.sessionID, "ses_1");
  assert.equal(done.title, "修复插件通知");
  assert.equal(done.body, "任务已完成，点按查看结果");

  const idle = formatEvent({ type: "session.idle", id: "evt_2", data: { sessionID: "ses_1" } });
  assert.equal(idle.key, "completion:evt_2");
  assert.equal(idle.title, "OpenCode 任务已完成");
  assert.equal(idle.body, "本次回复已完成，点按查看结果");

  const failed = formatEvent({
    type: "session.execution.failed",
    id: "evt_3",
    data: { sessionID: "ses_1", error: { type: "ProviderError", message: "rate limited" } },
  });
  assert.equal(failed.title, "OpenCode 任务失败");
  assert.match(failed.body, /rate limited/);
});

test("supports selecting notification vibration preset or pattern", () => {
  const preset = buildNotifyBody({ title: "T", body: "B", vibrate: true }, { vibrationPreset: "double_click" });
  assert.deepEqual(preset.action, {
    type: "notify",
    title: "opencode",
    body: "B",
    source: "T",
    vibrate: true,
    preset: "double_click",
    reminder: false,
    events: false,
  });
  const pattern = buildNotifyBody(
    { title: "T", body: "B", vibrate: true },
    { vibrationPattern: [100, 80, 200] },
  );
  assert.deepEqual(pattern.action.pattern, [100, 80, 200]);
  const off = buildNotifyBody(
    { title: "T", body: "B", vibrate: false },
    { vibrationPreset: "alert" },
  );
  assert.equal(off.action.preset, undefined);
  assert.equal(off.action.vibrate, false);

  assert.deepEqual(buildVibrateAction({ vibrationPreset: "double_click" }), {
    type: "vibrate",
    preset: "double_click",
  });
  assert.deepEqual(buildVibrateAction({ vibrationPattern: [100, 80, 200] }), {
    type: "vibrate",
    pattern: [100, 80, 200],
  });
  assert.deepEqual(buildVibrateAction({}), { type: "vibrate", duration_ms: 250 });
  assert.equal(buildVibrateAction({ vibrate: false, vibrationPreset: "alert" }), null);
});

test("supports notify v2 source, reminder, and action events", () => {
  const payload = buildNotifyBody(
    { title: "T", body: "B", vibrate: false },
    { source: "build-bot", reminder: true, events: true, actionLabel: "打开任务详情", actionId: 42 },
  );
  assert.equal(payload.source, "build-bot");
  assert.deepEqual(payload.action, {
    type: "notify",
    title: "opencode",
    body: "B",
    source: "T",
    vibrate: false,
    reminder: true,
    events: true,
    action_label: "打开任务详情",
    action_id: "42",
  });
  const defaultLabel = buildNotifyBody({ title: "T", body: "B" }, { events: true });
  assert.equal(defaultLabel.action.action_label, "打开");
  assert.equal(defaultLabel.action.action_id, "1");
  const invalidId = buildNotifyBody({ title: "T", body: "B" }, { events: true, actionId: -5 });
  assert.equal(invalidId.action.action_id, "1");
});

test("truncates title and body to watch byte limits without splitting UTF-8", () => {
  const longChinese = "测".repeat(100);
  const title = truncateUtf8(longChinese, TITLE_MAX_BYTES);
  const body = truncateUtf8(longChinese, BODY_MAX_BYTES);
  assert.ok(Buffer.byteLength(title, "utf8") <= TITLE_MAX_BYTES);
  assert.ok(Buffer.byteLength(body, "utf8") <= BODY_MAX_BYTES);
  assert.equal(title, "测".repeat(21));
  assert.equal(body, "测".repeat(85));

  const payload = buildNotifyBody(
    { title: longChinese, body: longChinese, vibrate: false },
    { source: "opencode", ttlSec: 90 },
  );
  assert.deepEqual(payload, {
    action: {
      type: "notify",
      title: "opencode",
      body: "测".repeat(85),
      source: "测".repeat(21),
      vibrate: false,
      reminder: false,
      events: false,
    },
    source: "opencode",
    ttl_sec: 90,
  });
});

test("posts a notify command to the relay API", async () => {
  let request;
  const send = createNotifier(
    { endpoint: "https://relay.example", token: "secret" },
    {
      fetchImpl: async (url, init) => {
        request = { url, init };
        return new Response(JSON.stringify({ command: { id: "cmd_1" } }), { status: 202 });
      },
    },
  );
  const result = await send({ title: "T", body: "B", vibrate: true });
  assert.equal(result.command.id, "cmd_1");
  assert.equal(request.url, "https://relay.example/api/private/commands");
  assert.equal(request.init.method, "POST");
  assert.equal(request.init.headers.authorization, "Bearer secret");
  const payload = JSON.parse(request.init.body);
  assert.deepEqual(payload.action, {
    type: "notify",
    title: "opencode",
    body: "B",
    source: "T",
    vibrate: true,
    reminder: false,
    events: false,
  });
  assert.equal(payload.source, "opencode");
  assert.equal(payload.ttl_sec, 120);
});

test("plugin looks up session title when completion arrives before session.created", async () => {
  const requests = [];
  const dedupeDir = fs.mkdtempSync(path.join(os.tmpdir(), "kairo-notify-test-"));
  const realFetch = globalThis.fetch;
  globalThis.fetch = async (url, init) => {
    requests.push({ url, init, body: JSON.parse(init.body) });
    return new Response(JSON.stringify({ command: { id: `cmd_${requests.length}` } }), { status: 202 });
  };
  try {
    let lookedUp;
    const ctx = {
      options: { endpoint: "https://relay.example", token: "secret", configFile: false, dedupeDir },
      session: {
        async get(input) {
          lookedUp = input;
          if (input?.sessionID !== "s2") throw new Error("unexpected input");
          return { data: { id: "s2", title: "修复通知标题" } };
        },
      },
      event: {
        subscribe({ signal }) {
          return {
            async *[Symbol.asyncIterator]() {
              yield { type: "session.execution.succeeded", id: "e3", data: { sessionID: "s2" } };
              await new Promise((resolve) => signal.addEventListener("abort", resolve, { once: true }));
            },
          };
        },
      },
    };
    const dispose = plugin.setup(ctx);
    while (requests.length < 1) await new Promise((resolve) => setTimeout(resolve, 5));
    assert.deepEqual(lookedUp, { sessionID: "s2" });
    assert.equal(requests[0].body.action.title, "opencode");
    assert.equal(requests[0].body.action.source, "修复通知标题");
    assert.equal(requests[0].body.action.body, "任务已完成，点按查看结果");
    assert.equal(requests[0].body.action.vibrate, true);
    await dispose();
  } finally {
    globalThis.fetch = realFetch;
    fs.rmSync(dedupeDir, { recursive: true, force: true });
  }
});

test("plugin sends each attention event once and cleans up", async () => {
  const requests = [];
  const dedupeDir = fs.mkdtempSync(path.join(os.tmpdir(), "kairo-notify-test-"));
  const realFetch = globalThis.fetch;
  globalThis.fetch = async (url, init) => {
    requests.push({ url, init, body: JSON.parse(init.body) });
    return new Response(JSON.stringify({ command: { id: `cmd_${requests.length}` } }), { status: 202 });
  };
  try {
    const listeners = [];
    let aborted;
    const ctx = {
      options: { endpoint: "https://relay.example", token: "secret", configFile: false, dedupeDir },
      event: {
        subscribe({ signal }) {
          return {
            async *[Symbol.asyncIterator]() {
              yield { type: "permission.asked", data: { id: "p1", action: "bash", resources: ["ls"] } };
              yield { type: "permission.asked", data: { id: "p1", action: "bash", resources: ["ls"] } };
              yield { type: "form.created", data: { form: { id: "f1", title: "继续？", fields: [] } } };
              yield { type: "session.created", data: { sessionID: "s1", title: "测试会话" } };
              yield { type: "session.execution.succeeded", id: "e1", data: { sessionID: "s1" } };
              yield { type: "session.idle", id: "e2", data: { sessionID: "s1" } };
              await new Promise((resolve) => {
                aborted = resolve;
                signal.addEventListener("abort", resolve, { once: true });
              });
            },
          };
        },
      },
    };
    const dispose = plugin.setup(ctx);
    while (requests.length < 3) await new Promise((resolve) => setTimeout(resolve, 5));
    await new Promise((resolve) => setTimeout(resolve, 20));
    assert.equal(requests.length, 3);
    assert.equal(requests[0].body.action.title, "opencode");
    assert.equal(requests[0].body.action.source, "OpenCode 需要授权");
    assert.equal(requests[1].body.action.title, "opencode");
    assert.equal(requests[1].body.action.source, "OpenCode 等待你的回答");
    assert.equal(requests[1].body.action.body, "继续？");
    assert.equal(requests[2].body.action.title, "opencode");
    assert.equal(requests[2].body.action.source, "测试会话");
    assert.equal(requests[2].body.action.body, "任务已完成，点按查看结果");
    await dispose();
    assert.ok(aborted);
  } finally {
    globalThis.fetch = realFetch;
    fs.rmSync(dedupeDir, { recursive: true, force: true });
  }
});

test("multiple plugin instances sharing a machine send each event only once", async () => {
  const requests = [];
  const dedupeDir = fs.mkdtempSync(path.join(os.tmpdir(), "kairo-notify-test-"));
  const realFetch = globalThis.fetch;
  globalThis.fetch = async (url, init) => {
    requests.push({ url, init, body: JSON.parse(init.body) });
    return new Response(JSON.stringify({ command: { id: `cmd_${requests.length}` } }), { status: 202 });
  };
  try {
    const events = [
      { type: "permission.asked", data: { id: "p_shared", action: "bash", resources: ["ls"] } },
      { type: "session.execution.succeeded", id: "e_shared", data: { sessionID: "s_shared" } },
      { type: "session.idle", id: "e_shared_idle", data: { sessionID: "s_shared" } },
    ];
    const makeCtx = () => ({
      options: { endpoint: "https://relay.example", token: "secret", configFile: false, dedupeDir },
      event: {
        subscribe({ signal }) {
          return {
            async *[Symbol.asyncIterator]() {
              for (const event of events) yield event;
              await new Promise((resolve) => signal.addEventListener("abort", resolve, { once: true }));
            },
          };
        },
      },
    });
    const disposeA = plugin.setup(makeCtx());
    const disposeB = plugin.setup(makeCtx());
    await new Promise((resolve) => setTimeout(resolve, 30));
    assert.equal(requests.length, 2);
    assert.equal(requests[0].body.action.title, "opencode");
    assert.equal(requests[0].body.action.source, "OpenCode 需要授权");
    assert.equal(requests[1].body.action.title, "opencode");
    assert.equal(requests[1].body.action.source, "OpenCode 任务已完成");
    assert.equal(requests[1].body.action.body, "本次回复已完成，点按查看结果");
    await Promise.all([disposeA(), disposeB()]);
  } finally {
    globalThis.fetch = realFetch;
    fs.rmSync(dedupeDir, { recursive: true, force: true });
  }
});

class FakeWebSocket {
  static instances = [];

  constructor(url) {
    this.url = url;
    this.listeners = new Map();
    this.closed = false;
    FakeWebSocket.instances.push(this);
  }

  addEventListener(type, listener) {
    if (!this.listeners.has(type)) this.listeners.set(type, []);
    this.listeners.get(type).push(listener);
  }

  emit(type, event = {}) {
    for (const listener of this.listeners.get(type) || []) listener(event);
  }

  close() {
    if (this.closed) return;
    this.closed = true;
    this.emit("close", {});
  }

  push(frame) {
    this.emit("message", { data: JSON.stringify(frame) });
  }
}

async function waitFor(predicate, timeoutMs = 1000) {
  const deadline = Date.now() + timeoutMs;
  while (!predicate()) {
    if (Date.now() > deadline) throw new Error("timed out waiting for condition");
    await new Promise((resolve) => setTimeout(resolve, 5));
  }
}

function makeInteractiveCtx({ formApi, dedupeDir, WebSocket = FakeWebSocket }) {
  return {
    options: {
      endpoint: "https://relay.example",
      token: "secret",
      configFile: false,
      dedupeDir,
      WebSocket,
      vibrationPreset: "double_click",
    },
    session: { form: formApi },
    event: {
      subscribe({ signal }) {
        return {
          async *[Symbol.asyncIterator]() {
            yield {
              type: "form.created",
              data: {
                form: {
                  id: "f1",
                  sessionID: "s1",
                  title: "继续执行？",
                  fields: [
                    {
                      key: "choice",
                      type: "string",
                      title: "下一步",
                      required: true,
                      options: [
                        { value: "yes", label: "继续" },
                        { value: "no", label: "停止" },
                      ],
                    },
                  ],
                },
              },
            };
            await new Promise((resolve) => signal.addEventListener("abort", resolve, { once: true }));
          },
        };
      },
    },
  };
}

test("answerable form is sent as a KUI page and a watch choice replies to OpenCode", async () => {
  FakeWebSocket.instances = [];
  const requests = [];
  const replies = [];
  const dedupeDir = fs.mkdtempSync(path.join(os.tmpdir(), "kairo-notify-test-"));
  const realFetch = globalThis.fetch;
  globalThis.fetch = async (url, init) => {
    requests.push({ url, init, body: JSON.parse(init.body) });
    return new Response(JSON.stringify({ command: { id: `cmd_${requests.length}` } }), { status: 202 });
  };
  try {
    const formApi = {
      reply: async (payload) => {
        replies.push(payload);
        return { ok: true };
      },
      cancel: async () => ({ ok: true }),
    };
    const dispose = plugin.setup(makeInteractiveCtx({ formApi, dedupeDir }));
    await waitFor(() => requests.length === 3);
    assert.equal(FakeWebSocket.instances.length, 1);
    assert.equal(
      FakeWebSocket.instances[0].url,
      "wss://relay.example/ws/client?token=secret",
    );

    const store = requests[0].body.action;
    assert.equal(store.type, "ui_store");
    assert.equal(store.id, 240);
    assert.equal(store.persist, false);
    assert.equal(store.document.id, 240);
    assert.equal(store.document.persist, false);
    assert.ok(Buffer.byteLength(JSON.stringify(store.document), "utf8") <= 2048);
    const nodes = store.document.pages[0].nodes;
    assert.equal(nodes.find((node) => node.type === "status").value, "{{h}}");
    const optionTexts = nodes.filter((node) => node.type === "text").map((node) => node.text);
    assert.ok(optionTexts.includes("{{t0_0}}"));
    assert.ok(optionTexts.includes("{{t0_1}}"));
    const optionNodes = nodes.filter(
      (node) => node.type === "action" && node.action.startsWith("emit:") && /^\{\{a\d+_\d+\}\}$/.test(node.label),
    );
    assert.equal(optionNodes.length, 2);
    assert.equal(optionNodes[0].label, "{{a0_0}}");
    assert.equal(optionNodes[0].detail, undefined);
    const optionAction = Number(optionNodes[0].action.slice("emit:".length));

    assert.deepEqual(requests[1].body.action, {
      type: "ui_fill",
      id: 240,
      values: {
        h: "0/1 必答已选",
        t0_0: "1. 继续",
        a0_0: "选择 1",
        t0_1: "2. 停止",
        a0_1: "选择 2",
      },
    });
    // Interactive forms open via notification with reminder flag so the watch
    // lights up and displays the notification directly.
    const notify = requests[2].body.action;
    assert.equal(notify.type, "notify");
    assert.equal(notify.reminder, true);
    assert.equal(notify.events, true);
    assert.equal(notify.ui, 240);
    assert.equal(notify.action_label, "回答");
    assert.equal(notify.action_id, "1");
    assert.equal(notify.title, "opencode");
    assert.equal(notify.source, "OpenCode 等待你的回答");
    assert.equal(notify.body, "下一步（1 个问题）");
    assert.equal(requests.some((request) => request.body.action.type === "vibrate"), false);
    assert.equal(requests.some((request) => request.body.action.type === "ui_open"), false);
    assert.equal(requests.some((request) => request.body.action.type === "wakelock"), false);

    FakeWebSocket.instances[0].push({
      type: "event",
      name: "notify.event",
      data: { kind: "ui", notificationId: 240, actionId: optionAction },
    });
    await waitFor(() => replies.length === 1);
    assert.deepEqual(replies[0], {
      sessionID: "s1",
      formID: "f1",
      answer: { choice: "yes" },
    });
    await waitFor(() => requests.length === 5);
    const resultStore = requests[3].body.action;
    assert.equal(resultStore.type, "ui_store");
    assert.equal(resultStore.id, 240);
    const resultNodes = resultStore.document.pages[0].nodes;
    assert.ok(resultNodes.some((node) => node.type === "status" && node.value === "已提交"));
    assert.ok(
      resultNodes.some(
        (node) => node.type === "text" && node.text.includes("已提交：") && node.text.includes("下一步：继续"),
      ),
    );
    assert.equal(resultNodes.some((node) => node.type === "action"), false);
    assert.deepEqual(requests[4].body.action, { type: "ui_fill", id: 240, values: {} });
    assert.equal(requests.some((request) => request.body.action.type === "ui_delete"), false);
    await dispose();
    assert.deepEqual(requests[5].body.action, { type: "ui_delete", id: 240 });
    assert.equal(requests.some((request) => request.body.action.type === "wakelock"), false);
  } finally {
    globalThis.fetch = realFetch;
    fs.rmSync(dedupeDir, { recursive: true, force: true });
  }
});

test("multiselect form updates watch state with ui_fill and submits selected values", async () => {
  FakeWebSocket.instances = [];
  const requests = [];
  const replies = [];
  const dedupeDir = fs.mkdtempSync(path.join(os.tmpdir(), "kairo-notify-test-"));
  const realFetch = globalThis.fetch;
  globalThis.fetch = async (url, init) => {
    requests.push({ url, init, body: JSON.parse(init.body) });
    return new Response(JSON.stringify({ command: { id: `cmd_${requests.length}` } }), { status: 202 });
  };
  try {
    const ctx = makeInteractiveCtx({
      formApi: { reply: async (payload) => replies.push(payload) },
      dedupeDir,
    });
    ctx.event.subscribe = ({ signal }) => ({
      async *[Symbol.asyncIterator]() {
        yield {
          type: "form.created",
          data: {
            form: {
              id: "f_multi",
              sessionID: "s_multi",
              title: "选择标签",
              fields: [
                {
                  key: "tags",
                  type: "multiselect",
                  title: "标签",
                  required: true,
                  minItems: 1,
                  maxItems: 2,
                  options: [
                    { value: "a", label: "甲" },
                    { value: "b", label: "乙" },
                    { value: "c", label: "丙" },
                  ],
                },
              ],
            },
          },
        };
        await new Promise((resolve) => signal.addEventListener("abort", resolve, { once: true }));
      },
    });
    const dispose = plugin.setup(ctx);
    await waitFor(() => requests.length === 3);
    assert.equal(requests[0].body.action.type, "ui_store");
    assert.deepEqual(requests[1].body.action, {
      type: "ui_fill",
      id: 240,
      values: {
        h: "已选 0 项（1–2 项）",
        t0_0: "○ 1. 甲",
        a0_0: "勾选 1",
        t0_1: "○ 2. 乙",
        a0_1: "勾选 2",
        t0_2: "○ 3. 丙",
        a0_2: "勾选 3",
      },
    });
    assert.equal(requests[2].body.action.type, "notify");
    assert.equal(requests[2].body.action.reminder, true);
    assert.equal(requests[2].body.action.events, true);
    assert.equal(requests[2].body.action.ui, 240);
    assert.equal(requests[2].body.action.action_label, "回答");
    assert.equal(requests[2].body.action.action_id, "1");
    assert.equal(requests.some((request) => request.body.action.type === "vibrate"), false);
    assert.equal(requests.some((request) => request.body.action.type === "ui_open"), false);
    assert.equal(requests.some((request) => request.body.action.type === "wakelock"), false);

    const nodes = requests[0].body.action.document.pages[0].nodes;
    assert.equal(nodes.find((node) => node.type === "status").value, "{{h}}");
    assert.ok(nodes.some((node) => node.type === "text" && node.text === "{{t0_0}}"));
    const optionNodes = nodes.filter(
      (node) => node.type === "action" && node.action.startsWith("emit:") && node.label !== "提交答案",
    );
    assert.deepEqual(
      optionNodes.map((node) => node.label),
      ["{{a0_0}}", "{{a0_1}}", "{{a0_2}}"],
    );
    const actionIds = optionNodes.map((node) => Number(node.action.slice("emit:".length)));
    const submitAction = Number(
      nodes.find((node) => node.type === "action" && node.label === "提交答案").action.slice("emit:".length),
    );

    const push = (actionId) =>
      FakeWebSocket.instances[0].push({
        type: "event",
        name: "notify.event",
        data: { kind: "ui", notificationId: 240, actionId },
      });
    const fillValues = (request) => {
      assert.equal(request.body.action.type, "ui_fill");
      assert.equal(request.body.action.id, 240);
      return request.body.action.values;
    };

    // Submitting with no selection is rejected and refreshes via ui_fill only.
    push(submitAction);
    await waitFor(() => requests.length === 4);
    assert.equal(replies.length, 0);
    assert.match(fillValues(requests[3]).h, /至少选择 1 项/);

    push(actionIds[0]);
    await waitFor(() => requests.length === 5);
    assert.match(fillValues(requests[4]).h, /已选 1 项/);
    assert.match(fillValues(requests[4]).t0_0, /✓ 1\. 甲/);
    assert.equal(fillValues(requests[4]).a0_0, "取消 1");
    assert.equal(
      requests.slice(0, 5).filter((request) => request.body.action.type === "ui_store").length,
      1,
    );

    push(actionIds[1]);
    await waitFor(() => requests.length === 6);
    assert.match(fillValues(requests[5]).h, /已选 2 项/);

    push(actionIds[2]);
    await waitFor(() => requests.length === 7);
    assert.match(fillValues(requests[6]).h, /最多选择 2 项/);
    assert.match(fillValues(requests[6]).t0_2, /○ 3\. 丙/);
    assert.equal(
      requests.slice(0, 7).filter((request) => request.body.action.type === "ui_store").length,
      1,
    );

    push(submitAction);
    await waitFor(() => replies.length === 1);
    assert.deepEqual(replies[0], {
      sessionID: "s_multi",
      formID: "f_multi",
      answer: { tags: ["a", "b"] },
    });
    await waitFor(() => requests.length === 9);
    const resultStore = requests[7].body.action;
    assert.equal(resultStore.type, "ui_store");
    assert.equal(
      resultStore.document.pages[0].nodes.find((node) => node.type === "status").value,
      "已提交",
    );
    assert.ok(
      resultStore.document.pages[0].nodes.some(
        (node) => node.type === "text" && node.text.includes("标签：甲、乙"),
      ),
    );
    assert.deepEqual(requests[8].body.action, { type: "ui_fill", id: 240, values: {} });
    assert.equal(requests.some((request) => request.body.action.type === "ui_delete"), false);
    await dispose();
    assert.equal(requests[9].body.action.type, "ui_delete");
    assert.equal(requests.some((request) => request.body.action.type === "wakelock"), false);
  } finally {
    globalThis.fetch = realFetch;
    fs.rmSync(dedupeDir, { recursive: true, force: true });
  }
});

test("long option titles and descriptions render as wrapped text, not action-row text", () => {
  const longTitle = "这是一个很长很长的选项标题，用来验证手表端不会把它放进会滚动截断的原生动作行里面";
  const longDescription =
    "这是一段同样很长的选项描述，应该换行显示在选项文字块中，而不是塞进 action 的 detail 字段导致横向滚动。";
  let nextActionId = 1;
  const state = createInteractiveForm(
    {
      id: "f_long",
      sessionID: "s_long",
      title: "长文本测试",
      fields: [
        {
          key: "choice",
          type: "string",
          title: "请选择一个方案",
          description: "这段说明也应该自动换行显示。",
          required: true,
          options: [
            { value: "a", label: longTitle, description: longDescription },
            { value: "b", label: "短选项" },
          ],
        },
      ],
    },
    240,
    () => nextActionId++,
  );
  assert.ok(state);
  const document = updateInteractiveFormDocument(state);
  assert.ok(document);
  assert.ok(Buffer.byteLength(JSON.stringify(document), "utf8") <= 2048);
  const nodes = document.pages[0].nodes;
  assert.ok(nodes.length <= 28);
  const values = buildFormFill(state);
  assert.ok(Buffer.byteLength(JSON.stringify(values), "utf8") <= 512);
  assert.ok(nodes.some((node) => node.type === "text" && node.text === "{{t0_0}}"));
  const optionText = values.t0_0;
  assert.ok(optionText.includes("1. 这是一个很长很长的选项标题"));
  assert.ok(optionText.includes("\n"));
  assert.ok(optionText.includes("这是一段同样很长的选项描述"));
  const actions = nodes.filter((node) => node.type === "action");
  assert.ok(actions.length >= 2);
  for (const action of actions) {
    assert.equal(action.detail, undefined);
    assert.ok(Buffer.byteLength(action.label, "utf8") < 32);
  }
  assert.ok(actions.some((action) => action.label === "{{a0_0}}"));
});

test("form without watch-renderable fields falls back to a plain notification", async () => {
  FakeWebSocket.instances = [];
  const requests = [];
  const dedupeDir = fs.mkdtempSync(path.join(os.tmpdir(), "kairo-notify-test-"));
  const realFetch = globalThis.fetch;
  globalThis.fetch = async (url, init) => {
    requests.push({ url, init, body: JSON.parse(init.body) });
    return new Response(JSON.stringify({ command: { id: `cmd_${requests.length}` } }), { status: 202 });
  };
  try {
    const ctx = makeInteractiveCtx({
      formApi: { reply: async () => ({ ok: true }) },
      dedupeDir,
    });
    ctx.event.subscribe = ({ signal }) => ({
      async *[Symbol.asyncIterator]() {
        yield {
          type: "form.created",
          data: {
            form: {
              id: "f_text",
              sessionID: "s_text",
              title: "输入文字",
              fields: [{ key: "text", type: "string", title: "内容", required: true }],
            },
          },
        };
        await new Promise((resolve) => signal.addEventListener("abort", resolve, { once: true }));
      },
    });
    const dispose = plugin.setup(ctx);
    await waitFor(() => requests.length === 1);
    assert.equal(requests[0].body.action.type, "notify");
    assert.equal(requests[0].body.action.ui, undefined);
    assert.equal(requests[0].body.action.events, false);
    await dispose();
  } finally {
    globalThis.fetch = realFetch;
    fs.rmSync(dedupeDir, { recursive: true, force: true });
  }
});
