# OpenCode → Kairo 通知提醒

把 OpenCode 中需要你介入的事件通过 `kairo-relay` 下发到手环：

- `permission.asked`（需要授权）→ 来源为 `OpenCode 需要授权`
- `form.created`（需要回答问题，OpenCode 1 的 `question.asked` 也兼容）→ 来源为 `OpenCode 等待你的回答`
- `session.execution.succeeded`（任务/消息完成，OpenCode 1 的 `session.idle` 也兼容）→ 来源为会话标题（未取到标题时回退为 `OpenCode 任务已完成`），正文为 `任务已完成，点按查看结果`
- `session.execution.failed`（任务执行失败）→ 来源为会话标题（未取到标题时回退为 `OpenCode 任务失败`），正文为 `执行失败：<错误信息>`
- 手环通知卡片的标题固定为 `opencode`，通知的“来源（source）”字段取上述事件标题/会话标题
- 默认开启一次系统振动（`vibrate: true`）；可选 `vibrationPreset` 或 `vibrationPattern` 自定义节奏
- 所有通知默认使用手环通知目标内置的 Kairo 图标（`/data/canopus/kairo_icon.bin`）；插件发送通知时省略 `action.icon`，由手环在未指定图标时自动回退到该默认图标。自定义 `action.icon` 必须是模块可读的 LVGL ARGB8888 `.bin` 路径，不能直接引用 `/data/canopus/` 根目录下的受保护文件，否则手环会以 `notify failed` / `rc=-13` 拒绝。

`form.created` 在条件允许时会生成 Kairo 自定义页面（KUI），通过振动提醒并直接在手环上打开，选择答案后回传给 OpenCode；其余通知仍只负责提醒，在手机上点开或回到 OpenCode 处理即可。

## 在手表上回答表单

当 `form.created` 的所有可见字段都能在手表上作答时，插件会：

1. 通过 `ui_store` 下发一次带占位符的临时 KUI 模板（id 240–255，`persist: false`）；
2. 发送 `ui_fill` 填入手环本次打开所需的初始提示、选项文字和按钮文字；
3. 发送 `notify` 通知（附带 `ui` 模板 id、`events: true`、`action_label: "回答"`，并固定开启 `reminder: true` 提醒标记），让手环直接亮屏显示通知，点开后展示交互页面；
4. 监听中继的 `/ws/client` WebSocket；手环 `emit` 事件（`notify.event`，`kind: "ui"`）到达后处理选择；
5. 每次选择变化或需要提示校验错误时，只发送一次新的 `ui_fill` 更新占位符（✓/○、按钮“勾选/取消”和状态提示），不再重新 `ui_store`，让手环原地刷新正在显示的页面；
6. 提交后调用 OpenCode 的 `ctx.session.form.reply({ sessionID, formID, answer })`，并把同一页面刷新为“已提交”结果页；结果显示 `resultPageTtlMs` 后自动删除临时模板（结果页不带关闭按钮，用户可直接侧滑关闭）。表单被取消、外部回复或插件卸载时也会清理模板。

支持的表单字段：

- `string` + 预设 `options`（≤12 项）：单选；单字段时点选项直接提交。
- `boolean`：显示“是 / 否”；单字段时点选直接提交。
- `multiselect` + 预设 `options`（≤12 项）：点选项切换选中状态，点“提交答案”提交；会校验 `required`、`minItems`、`maxItems`。
- 多字段表单需逐题选择后点“提交答案”；可选字段可以留空。
- 选项标题和描述会放进可自动换行的文本节点（不塞进原生按钮的短文本行），按钮只保留“选择 1”“勾选 2”这类短标签；单个文本节点最多 255 字节，过长内容会按页面空间截断。
- 页面同时提供“取消”，调用 `ctx.session.form.cancel({ sessionID, formID })`。

无法在手表完成输入，或页面超出 KUI 限制（需要手输的文字、`number`/`integer`、`external`、带 `when` 的条件字段、选项超过 12 个、模板超过 2048 字节或 28 个节点等）时，会自动退回为普通通知，请在 OpenCode 客户端作答。旧版 `question.asked` 事件也仍然只发送提醒。

需要 OpenCode 运行在带全局 `WebSocket` 的 Node.js（Node 22+）上；手环需支持 `ui_state`（小米手环 10 Pro 3.101.043 已支持）。可通过 `interactiveForms: false` 关闭交互式表单。

## 配置

凭据不写进 `opencode.json`。插件按以下优先级读取：

1. `~/.config/kairo/relay.json`（推荐，权限 `600`）
2. 环境变量 `KAIRO_RELAY_ENDPOINT` / `KAIRO_RELAY_TOKEN`
3. 插件 `options.endpoint` / `options.token`

`relay.json` 格式：

```json
{
  "endpoint": "https://kairo-relay.example.com",
  "token": "relay-token"
}
```

`endpoint` 也兼容 `wss://host/ws/device` 形式，会自动归一化为 API 根地址。

在 `~/.config/opencode/opencode.json` 中加入：

```json
{
  "plugins": [
    {
      "package": "/absolute/path/to/MiFitness-sync/integrations/opencode-kairo-notify",
      "options": {
        "configFile": "~/.config/kairo/relay.json",
        "vibrationPreset": "double_click"
      }
    }
  ]
}
```

本机 OpenCode 2 的本地插件路径必须指向包含 `index.js` 和 `package.json` 的目录。

## 可选项

| option | 默认值 | 说明 |
| --- | --- | --- |
| `configFile` | `~/.config/kairo/relay.json` | 设为 `false` 可禁用配置文件 |
| `endpoint` / `token` | 空 | 直接指定中继地址与 token（优先生效） |
| `endpointEnv` / `tokenEnv` | `KAIRO_RELAY_ENDPOINT` / `KAIRO_RELAY_TOKEN` | 自定义环境变量名 |
| `vibrate` | `true` | 通知与交互式表单是否振动 |
| `vibrationPreset` | 空（系统默认振动） | 选择预设节奏：`click` 短促、`double_click` 两下、`heavy` 重振、`alert` 长振、`tick` 轻点 |
| `vibrationPattern` | 空 | 自定义节奏（毫秒数组，1–16 个 1–5000 的整数，奇偶位交替为振动/间隔），例如 `[100, 80, 200]`；与 `vibrationPreset` 同时配置时优先生效 |
| `completions` | `true` | 是否发送任务完成/失败通知 |
| `completionDedupeMs` | `2000` | 同一会话短时间内同时收到 idle 与 execution 事件时的去重窗口 |
| `dedupeDir` | 系统临时目录 | 跨进程去重锁文件目录（OpenCode 可能在多个进程加载同一插件，默认放在系统临时目录即可） |
| `ttlSec` | `120` | 离线时的命令有效期（5–3600 秒） |
| `source` | `opencode` | 命令来源标记（顶层 `source`，UTF-8 截断到 63 字节）；手环通知的 `source` 字段优先使用事件标题 |
| `reminder` | `false` | 是否请求手表弹出提醒（`REMINDER` 标志；部分目标会忽略）。开启后手环直接亮屏展示通知，该路径不产生 `open` 事件，只有从下滑通知中心点入才会上报 `open` |
| `interactiveForms` | `true` | 是否为可在手表作答的 `form.created` 生成 KUI 页面并监听回传；设为 `false` 退回纯通知 |
| `resultPageTtlMs` | `15000` | 提交/取消/跳过后，手表上的结果页保留多久再自动删除临时模板；设为 `0` 时立即删除 |
| `events` | `false` | 是否请求通知事件监听（`FLAG_EVENTS`，需目标固件支持事件后端；小米手环 10 Pro 3.101.043 已支持）；交互式表单会自动为表单通知开启 |
| `actionLabel` | `打开` | 开启 `events` 时的动作按钮文字，UTF-8 截断到 23 字节 |
| `actionId` | `1` | 开启 `events` 时回传给客户端的动作 ID，0–4294967295 的整数 |
| `dedupeMs` | `600000` | 同一授权/提问事件的去重窗口；发送失败会立即允许重试 |

## 发送格式

插件调用 `POST {endpoint}/api/private/commands`：

```json
{
  "action": {
    "type": "notify",
    "title": "opencode",
    "body": "bash：rm -rf build",
    "source": "OpenCode 需要授权",
    "vibrate": true,
    "reminder": false,
    "events": false
  },
  "source": "opencode",
  "ttl_sec": 120
}
```

通知标题固定为 `opencode`；事件标题/会话标题写入通知 `source`，正文写入 `body`，三者按 UTF-8 截断到 63 / 255 / 63 字节（上限与固件一致）；不发送 `action.icon`，由手环使用默认 Kairo 图标（`.bin`，LVGL ARGB8888；不是 PNG）；开启 `events` 时还会附带 `action_label` 和 `action_id`。交互式表单向 `/api/private/commands` 发送 `ui_store`、`ui_fill`、`notify`（`reminder: true`、`events: true`、带 `ui` 模板 id 和 `action_label: "回答"`）以及清理时的 `ui_delete` 命令。命令最终状态由 relay 记录（`succeeded` 表示手机已执行并回执）。小米手环 10 Pro（3.101.043）已提供通知事件后端，开启 `events` 后设备会上报 `open` / `action` / `destroy` 事件（中继记录为 `notify.event`）；其他目标尚未提供事件后端，开启 `events` 会被设备以不支持拒绝。设计备注：开启 `reminder` 时手环直接亮屏展示通知，此路径不产生 `open` 事件；只有用户从下滑通知中心点入该通知才会上报 `open`。

## 测试

```bash
cd integrations/opencode-kairo-notify
node --test index.test.mjs
```
