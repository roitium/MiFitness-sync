# Kairo Relay v0

Kairo 的薄中继与历史查询服务。它只保存**低频状态、摘要指标和每日汇总**；原始 PPG、高频传感器流、CAP1 原始字节不进入服务端数据库。手机端仍是本地优先：采集、CAP1 落盘和断线补传都由手机负责。

v0 固定假设：

- 全局只有一条手环、一个手机写入者，数据库不做多设备隔离。
- 单设备单例：`device_info` / `device_latest` 固定一行，业务表不带 `device_id`。
- 每日汇总采用**追加快照**：同一天可以有多条 `daily_summary_snapshots`，用 `(local_date, source_ts)` 幂等去重。
- 数据默认**全部保留**，不做自动淘汰。

## 构建与运行

要求 Go >= 1.26（依赖见 `go.mod`）。

```bash
cd services/relay
go build -o kairo-relay .
RELAY_TOKEN='replace-with-a-long-random-secret' \
RELAY_DB='./relay.db' \
./kairo-relay
```

环境变量：

| 变量 | 默认值 | 说明 |
| --- | --- | --- |
| `RELAY_TOKEN` | 无（必填） | 全局 Bearer token，同时用于手机写入者、HTTP API 和 WebSocket 客户端 |
| `RELAY_ADDR` | `:8787` | HTTP 监听地址 |
| `RELAY_DB` | `relay.db` | SQLite 文件路径，自动创建目录需提前存在 |
| `RELAY_ALLOWED_ORIGINS` | 空 | 逗号分隔的跨源白名单；支持 `*`。同源（`Origin` host == 请求 Host）始终允许 |
| `RELAY_INCIDENT_TEMPLATES_FILE` | 空 | 自动事件文案的 JSON 覆盖文件，启动时读取。Docker 中可只读挂载该文件并填写容器内路径 |
| `RELAY_SILEMA_ORIGIN` | 空 | 公开互动页面的 HTTPS Origin，例如 `https://relay.example.com`，与两个 Turnstile 密钥一起设置 |
| `RELAY_TURNSTILE_SITE_KEY` | 空 | Turnstile Widget 的公开 site key，Widget 应允许上述域名 |
| `RELAY_TURNSTILE_SECRET_KEY` | 空 | Relay 用于服务端校验的 Turnstile secret key |
| `RELAY_SILEMA_PROXY_SECRET` | 空 | Worker 与 Relay 共享的代理密钥。设置后，`/api/public/silema*` 和 `/api/public/status*` 请求必须携带匹配的 `X-Silema-Proxy-Secret`，访客来源 IP 只从该请求的单个 `X-Silema-Client-IP` 读取（Worker 从入站 `CF-Connecting-IP` 复制，避免 Cloudflare 在回源子请求中改写 `CF-Connecting-IP`）；与 Worker 的 `SILEMA_PROXY_SECRET` 保持一致 |
| `RELAY_SILEMA_TRUSTED_PROXIES` | 空 | 逗号分隔的可信反代 CIDR。仅在未设置 `RELAY_SILEMA_PROXY_SECRET` 时生效；直连 Relay 的反代会覆盖 `CF-Connecting-IP` 且源站访问受限时填写 |

token 不写入数据库，也不写入日志。服务只监听明文 HTTP，生产环境请放在 Caddy/Nginx/Cloudflare 等 TLS 反向代理之后。

## HTTP API

API 按访问边界分为两组：`/api/public/*` 是脱敏公开接口，`/api/private/*` 是受保护接口。除 `/healthz`、公开页 `/silema` 和 `/api/public/*` 外，都需要 `Authorization: Bearer <token>`；浏览器 WebSocket/SSE 无法自定义 header 时也可以用 `?token=<token>`（注意反向代理访问日志可能记录 query，建议用 header 或代理侧脱敏）。`/api/private/*` 不代理任何 WebSocket 或公开数据；未知的 `/api/private/*` 路径同样要求 token。公开接口只返回脱敏字段，不代理 `/api/private/latest` 或任何 WebSocket。生产环境设置 `RELAY_SILEMA_PROXY_SECRET` 后，`/api/public/*` 只接受 `status.example.com` Worker 携带匹配 `X-Silema-Proxy-Secret` 的请求，直接访问 Relay 的公开接口会返回 `401`；访客互动也只信任该请求转发的 `X-Silema-Client-IP`。

访客互动通过 `GET /api/public/silema/interaction` 获取两种操作的剩余额度和等待秒数，使用同源 `POST` 提交 `kind`（`poke` 或 `feed`）、`token` 和投喂时的 `message`。接口中的 `remaining` 为 `-1` 表示该操作不限次数（页面会隐藏该操作的剩余次数），`retry_after` 为 `0` 表示当前无冷却。Relay 校验 Turnstile 凭据、页面域名及对应操作，投喂支持最多 60 个 Unicode 字符。生产反代可对该 `POST` 路径额外限流。

管理面板的「公开页互动」可独立启用两种操作和通知振动，默认都关闭。免打扰默认是北京时间 `00:00–09:00`，可在管理面板配置起止时间。全站滚动 24 小时次数限额、同一来源冷却以及入口每分钟频率限制都保留机制，但当前默认均设为 `-1`（不限制）；在配置中改为非负整数即可重新启用。不同来源互不触发冷却。Relay 将访客互动写入持久化命令队列（保留 1 小时）：设备在线时立即下发，离线时先返回 `code:"queued"`，待设备重连后在过期前补发；通知帧包含标题和投喂内容，并完整写入受保护的命令历史，供已鉴权的管理面板展示。

- `GET /healthz`：`{"ok":true}`，仅用于存活检查，不暴露在线状态或客户端数量。
- `GET /api/private/latest`：返回 `PublicLatest`，包含 `online`、单例 `device`、`version`、`session_id`、`state`、`metrics`、`timing`、`last_seen_at`、`last_source_ts`、`updated_at`、`server_time`。每个字段形如 `{value, source, source_ts, observed_at, changed_at, client_observed_at, stale}`；`client_observed_at` 为客户端上报时间（旧客户端只发 `observed_at` 时自动回退），服务端 `observed_at` 为接收时刻。`timing` 记录最近一次遥测上行各阶段时间戳（见下）。
- `GET /api/private/history?kind=&name=&from=&to=&limit=200&cursor=<source_ts>:<id>`：返回 `{"items":[...],"next_cursor":"..."}`；`kind` 为 `metric|state|event`，`limit` 1..1000，按 `source_ts DESC, id DESC` 分页。样本包含 `source_ts`、`received_at`（服务端接收毫秒）和 `client_observed_at`（客户端上报毫秒）。
- `GET /api/private/daily?local_date=YYYY-MM-DD&from=&to=&latest=true&limit=200`：返回 `{"items":[...]}`。`local_date`/`date` 都能定位单日；`from`/`from_date`、`to`/`to_date` 可筛选日期范围；`latest=true` 每个日期只返回最新一条。
- `POST /api/private/commands`：创建一条下发给手机/手环的命令。请求体为 `{"action":{"type":"vibrate","pattern":[120,80,200]},"ttl_sec":60,"source":"api"}`，`action` 必须是带 `type` 字符串的对象，`ttl_sec` 缺省 60、限制 5–3600 秒；成功返回 `202` 与 `{"command":{...}}`。手环在线时立即通过设备 WebSocket 下发，离线时持久化在队列中等待重连补发。
- `GET /silema`：对外开放的「似了吗」状态页（Statuspage 风格），使用同源 SSE 订阅 `/api/public/status/stream`，不使用 WebSocket，不需要访问令牌；页面展示 30 天每日状态柱、过去 24 小时每 30 分钟滚动槽、组件状态和近期事件。3D Emoji 资源内嵌在二进制中，由同源 `/api/public/silema/assets/{high,normal,sleep,lost}.png` 提供，不依赖外部 CDN。
- `GET /api/public/silema`：无需鉴权，返回固定 9 字段的旧版公开 JSON（见下节），带 `Cache-Control: no-store, no-transform`。
- `GET /api/public/silema/stream`：无需鉴权的旧版 SSE 流，连接后立即发送 `event: status` + 旧版公开 JSON。
- `GET /api/public/status`：无需鉴权的状态页聚合 JSON，包含 `private`、`overall`、`meta`（30 天窗口、`uptime_pct`、`days_observed`、`slot_settle_minutes`）、`components`、`core_history`（30 根每日柱）、`cardiac_sleep`（48 个 30 分钟滚动槽，每槽带 `phase: current|settling|final`）和 `incidents`。
- `GET /api/public/status/stream`：无需鉴权的新版 SSE 流（`text/event-stream`），连接后立即发送 `event: status` + 聚合 JSON；之后仅在聚合 JSON 变化时发送，每 5 秒发送 `: keep-alive`。
- `GET /api/private/privacy`：受保护，读取 `{"private":bool,"sleep_state":"...","sleep_updated_at":...,"updated_at":...}`。
- `POST /api/private/privacy`：受保护，请求体 `{"private":true|false}`，用于手动隐身开关。隐身时公开接口返回 Private 和空时间线，内部历史及事件持续保留。修改后立即唤醒公开 SSE 推送新状态。
- `GET /api/private/incidents`：受保护，返回全部公开事件（自动事件与手动事件）。
- `POST /api/private/incidents`：受保护，创建手动事件；请求体支持 `component`（`core|cardiac|sleep|telemetry`）、`kind`（`maintenance|incident|degraded|high_load|disconnected`）、`title`、`summary`、`started_at`、`resolved_at`（可选）。
- `PATCH /api/private/incidents/{id}`：受保护，仅允许更新 `manual` 事件的 `title`、`summary`、`resolved_at`，自动生成的事件不可修改。
- `POST /api/private/incidents/{id}/updates`：受保护，仅允许向 `manual` 事件追加后续动态；请求体为 `{"at":毫秒时间戳,"title":"可选标题","text":"动态内容"}`（`at` 省略时使用当前时间），时间按北京时间精确到分钟记录并立即推送到公开状态页。
- `GET /api/private/commands?limit=50`：返回 `{"commands":[...]}`（最新在前，`limit` 最大 200）。
- `GET /api/private/commands/{id}`：查询单条命令状态；不存在返回 `404`。
- `POST /api/private/commands/{id}/cancel` 或 `DELETE /api/private/commands/{id}`：取消 `queued`/`sent` 状态的命令并返回更新后的命令。
- 命令对象字段采用 snake_case：`id`（`cmd_` 前缀）、`action`、`source`、`status`（`queued|sent|succeeded|failed|expired|canceled`）、`created_at`、`sent_at`、`expires_at`、`completed_at`、`ok`、`error`、`rtt_ms`、`updated_at`。过期扫描每 5 秒运行一次，到期的未完成命令会转为 `expired` 并广播给客户端。

示例：

```bash
curl -H "Authorization: Bearer $RELAY_TOKEN" http://127.0.0.1:8787/api/private/latest
curl -H "Authorization: Bearer $RELAY_TOKEN" \
  'http://127.0.0.1:8787/api/private/history?kind=metric&name=hr_bpm&limit=100'
curl -H "Authorization: Bearer $RELAY_TOKEN" \
  'http://127.0.0.1:8787/api/private/daily?local_date=2026-12-21&latest=true'
```

## 公开状态页「似了吗」

`/silema` 是供授权查看者查看的公开只读页面，所有数据都经过服务端白名单与脱敏；认证面板里的「公开状态页」卡片可以一键打开它并切换手动隐身。公开输出仅包含以下字段，绝不包含设备 ID、session、capture/frame 标识、原始采样、睡眠分期明细、HRV、压力/血氧/电量或精确时间戳：

| 字段 | 说明 |
| --- | --- |
| `alive_state` | `alive` / `sleeping` / `signal_lost` / `check_needed` / `private` |
| `alive_text` | 对应的中文状态文案 |
| `sleep_state` | 仅 `awake` / `sleeping` / `unknown`，不暴露 light/deep/rem |
| `hr_approx_bpm` | 最新完整 5 分钟桶的平均心率（5 bpm 取整）；隐私、无有效桶、离腕、超过 15 分钟无新完整桶或失联时为 `null`（绝不填 0） |
| `hr_band` | `rest`(<65) / `normal`(65–89) / `active`(90–119) / `high`(>=120) / `unknown` |
| `hr_delay_min` | 固定 `0`，完整 5 分钟桶展示延迟下限（分钟，兼容字段） |
| `hr_delay_max` | 固定 `5`，等待当前 5 分钟桶结束的延迟上限（分钟，兼容字段） |
| `last_seen_bucket` | `recent`(<15m) / `within_1h` / `hours_ago` / `over_24h` / `sleeping` |
| `last_sleep_text` | 最近一晚睡眠只做 3 档分桶：`<6h` / `6–8h` / `>8h`；隐私或睡眠中为 `null` |
| `snapshot_at` | 服务端时间向下取整到 5 分钟边界（`ts - ts % 300000`） |

防逆推与状态机：

- **隐私优先**：手动隐身 `private=true` 时统一返回 `alive_state=private`、`sleep_state=unknown`、`hr_approx_bpm=null`、`last_sleep_text=null`、`last_seen_bucket=over_24h`；不会清除内部睡眠锁存，取消隐身后恢复当前状态。隐身开关写操作仍必须带 token。
- **5 分钟时间盒**：公开状态只使用 `snapshot_at` 及之前的观测数据；睡眠、心率和最近一晚摘要都按同一时间盒计算与更新，SSE 仅在公开 JSON 变化时推送，避免从推送瞬间逆推精确入睡/醒来/事件时间。
- **心率投影**：只把 `metric/hr_bpm` 中非 stale、有效的样本按 `source_ts` 对齐到已结束的 5 分钟桶，桶内取平均后按 5 bpm 四舍五入并限制在 20–240 bpm；正在进行的桶永远不可见。最新完整桶的结束时间距 `snapshot_at` 超过 15 分钟、没有完整桶、最新 `state.worn=true` 已 stale/为 false、失联/失活/隐私时不输出心率。`worn=false` 只隐藏心率，不直接把整体判为 `signal_lost`。重新佩戴后隐藏旧桶，等待第一个完全位于重新佩戴之后的完整 5 分钟桶结束再显示。
- **睡眠锁存**：从 `health.sleep_stage` 按 `(sessionId, slotStartTs)` 取最高 sequence（同序再取较新 observedTs）的 30 秒时间槽；连续非清醒 ≥ 35 分钟（至少连续非清醒 20 分钟 + 额外 15 分钟展示延迟）且观察足够新才进入 `sleeping`；必须连续清醒 ≥ 30 分钟，或会话结束/`sleep_state=awake` 已超过 30 分钟，或 `state.activity` 持续步行/活动 ≥ 30 分钟才切回 `awake`。短暂翻身/醒来不会翻转，缺少新数据时保持上一个合法锁存状态。
- **失联兜底**：距上次有效数据 `<60m` 才可能返回 `sleeping`/`alive`；`1h–24h` 返回 `signal_lost`，`>=24h` 或无数据返回 `check_needed`，并清除失联中的 `sleeping` 锁存；最新 `worn=false` 且未 stale 只隐藏心率并让 Cardiac Pump 显示掉线，不把整体信号判为失联。失联时 `sleep_state=unknown`、心率 `null`，但不会直接判定死亡。
- **只走 SSE**：状态页只调用 `EventSource('/api/public/status/stream')`，不连接 `/ws/client`，也不在页面中保存或传递 token；SSE 响应禁用缓存和代理缓冲，断开后由浏览器自动重连。

### 状态页粒度投影

新版状态页不再返回原始样本，服务端把已有健康历史按请求时间聚合成两类固定粒度，并写入公开投影表（首次请求即从本地历史回填，之后随新样本和滚动窗口更新）：

- **Core Vitality — 30 天每日柱**：每个本地日一根，共 30 根；按当日已观测时段统计 Operational 比例得到 `uptime_pct`（缺失时段不算故障），无数据的日期为 `unknown/gray`。当前 `days_observed < 30` 时只统计实际记录过的天数。
- **Cardiac & Sleep — 过去 24 小时滚动槽**：每 30 分钟一个槽，共 48 个，以当前时间向前滚动。槽状态按优先级聚合：`maintenance`（睡眠维护，蓝色）、`high_load`（高负载，黄色，公开心率约 100 bpm 以上）、`operational`（正常绿色）、`idle`（久坐/空闲）、`unknown`（无数据灰色）。心率使用该半小时槽内最新一个完整 5 分钟桶的平均值并取整到 5 bpm，不返回原始样本，也不回看更早半小时槽；当前槽仅在最新 `state.worn=true` 且桶结束距 `snapshot_at` 不超过 15 分钟时显示，同时遵守重新佩戴后的首个完整新桶边界。当前半小时槽的 `phase` 为 `current`，会随数据实时变化；刚结束的槽在 5 分钟冷却期内为 `settling`，之后成为 `final` 历史槽。
- **组件**：Consciousness、Cardiac Pump、Sleep Recovery、Kairo Telemetry 只返回粗略状态与短文案，不泄露原始测量。
- **自动事件**：按手环睡眠会话创建事件，按小时合并途中清醒，确认会话结束后追加带时间和阶段标题的起床文案。卡片保留入睡时的标题，匹配该会话的评分迟到时原位更新起床文案。睡醒评分分为 `≥85`、`70–84`、`<70` 和暂无评分。心率达到 100 bpm 并连续观测至少 15 分钟才产生高负载事件。连续 5 分钟低于 100 bpm 是回落，原事件结束并追加恢复文案。心率的公开峰值取整到 5 bpm 并使用完整的 5 分钟桶平均值，不再使用随机延迟窗口；自动事件检测只使用已结束桶边界之前的原始非 stale 样本。手环曾有信号且超过 1 小时没有新信号时生成失联事件，超过 24 小时在同一事件追加长期无响应，收到新信号时追加重连标题和正文并结束事件。公开时间线的事件时间按北京时间精确到分钟展示。失联时间线从最后收到信号起记。
- **手动事件与隐身**：认证面板/API 可获取、创建、更新和删除事件。隐身中的公开接口返回 `alive_state=private` 与空时间线。关闭隐身后，从保留的记录恢复历史与事件展示。

### 自定义自动事件文案

默认文案见 [incident-templates.json](incident-templates.json)。每种事件分别有 `titles` 和 `bodies` 数组，两者各至少一条，也可以只保留自己想覆盖的事件或数组。修改覆盖文件后重启 Relay 即可，覆盖文件可以只读挂载在容器外。选择按事件标识固定，同一个事件在模板不变时不会因为刷新而换文案。

睡醒分档可用 `{score}`，高负载可用 `{hr}`，重连和长期无响应可用 `{hours}`。这些占位符可写在标题或正文，也可以省略。恢复高负载时把 `high_load_recovered` 的标题和正文追加到同一条高负载事件。

## 下发命令 action 格式

通过 `POST /api/private/commands` 下发时，`action` 字段描述要交给手机执行、再由手机下发给手环的语义动作。所有动作都是带 `type` 的 JSON 对象，服务端只校验 `action` 是对象且 `type` 为字符串，具体字段由手机端共享 Rust 核心 `crates/kairo-core/src/device.rs` 解析校验；非法动作会在手机端以失败结果回传 `cmd_ack`。当前支持：

| `type` | 字段 | 说明 |
| --- | --- | --- |
| `vibrate` | 见下方四种模式 | 触发手环振动。`duration_ms`、`pattern`、`preset`、`cancel` 四种模式必须且只能选一种 |
| `notify` | `title?`、`body?`、`source?`、`icon?`、`vibrate?`、`preset?`、`pattern?`、`reminder?`、`events?`、`action_label?`、`action_id?` | 在手表本地显示 Canopus 通知 v2 卡片（不镜像手机系统通知）。`title`/`body` 至少一项非空，超长按 UTF-8 安全截断到 63/255 字节；`source` 最长 63 字节（缺省 `kairo-node`）；`vibrate` 缺省 `true`，可搭配 `preset` 或 1–16 段 `pattern`；`reminder` 请求提醒弹窗（部分目标忽略）；`events` 请求打开/销毁/动作事件；`action_label` 最长 23 字节（`events=true` 时必填），`action_id` 为 0–4294967295（缺省 `1`）。`icon` 是手环上的绝对资源路径（最长 160 字节，空字符串视为不传），且需要手环声明 `notificationIcons` 能力 |
| `brightness` | `percent` | 设置亮度，整数 `0`–`100` |
| `display_wake` | 无 | 点亮屏幕 |
| `wakelock` | `acquire` 或 `operation` | 屏幕常亮锁；`acquire: true/false`，或 `operation: "acquire" \| "release"` |
| `display_info` | 无 | 查询显示信息，结果在命令结果的 `data` 中返回 |
| `system_info` | 无 | 查询系统信息 |
| `device_caps` | 无 | 查询手环能力集（最大振动时长、最大图案段数、通知能力等） |

### 振动 `vibrate` 写法

`vibrate` 支持四种互斥模式，**不能同时传多个模式字段**：

1. **原生预设**：使用 `preset`，可选 `click`、`double_click`、`heavy`、`alert`、`tick`：

```json
{"action": {"type": "vibrate", "preset": "alert"}}
```

2. **指定时长**：使用 `duration_ms`，整数 `1`–`5000` 毫秒：

```json
{"action": {"type": "vibrate", "duration_ms": 500}}
```

3. **自定义振动图案（图形）**：使用 `pattern`，毫秒整数数组，长度 `1`–`16` 段，每段 `1`–`5000`。数组按顺序交替表示“振动段、间隔段、振动段、间隔段……”，第一段是振动：

```json
{"action": {"type": "vibrate", "pattern": [120, 80, 200]}}
```

上面的例子表示：振动 120 ms → 停顿 80 ms → 振动 200 ms。例如“两短一长”可以写成 `[100, 80, 100, 80, 400]`，匀速长震写成 `[1000]`。手机控制页的输入框则用逗号分隔，例如 `120,80,200`，由手机端转换成同样的数组。

4. **停止当前振动**：使用 `cancel: true`：

```json
{"action": {"type": "vibrate", "cancel": true}}
```

### 创建、查询与取消示例

```bash
# 创建一条“两短一长”振动命令，默认 60 秒过期，返回 202 和命令对象（含 id）
curl -X POST http://127.0.0.1:8787/api/private/commands \
  -H "Authorization: Bearer $RELAY_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{"action":{"type":"vibrate","pattern":[100,80,100,80,400]},"ttl_sec":60,"source":"curl"}'

# 创建一条通知命令，不伴随振动
curl -X POST http://127.0.0.1:8787/api/private/commands \
  -H "Authorization: Bearer $RELAY_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{"action":{"type":"notify","title":"提醒","body":"该喝水了","vibrate":false}}'

# 查询最近的命令及执行状态（queued / sent / succeeded / failed / expired / canceled）
curl -H "Authorization: Bearer $RELAY_TOKEN" http://127.0.0.1:8787/api/private/commands

# 查询某条命令（成功时 data 为设备返回内容，失败时 error 为原因）
curl -H "Authorization: Bearer $RELAY_TOKEN" http://127.0.0.1:8787/api/private/commands/<command_id>

# 取消尚未完成的命令
curl -X POST -H "Authorization: Bearer $RELAY_TOKEN" \
  http://127.0.0.1:8787/api/private/commands/<command_id>/cancel
```

正常执行成功时命令对象中 `ok=true`、`status="succeeded"`、`rtt_ms` 为手机从开始执行到拿到手环回复的耗时；手环能力不支（例如设备未声明 `patterns`）或参数不合法时 `ok=false`、`status="failed"` 且 `error` 包含原因。`GET /api/private/commands` 不参与命令下发，只用于轮询/展示执行状态与历史；实时推送仍通过 WebSocket 的 `command` 和 `commands` 帧完成。

## WebSocket 协议

### 手机写入者 `/ws/device`

连接后服务端先发 `{"type":"connected","ok":true,"online":true,"server_time":...}`。同一时间只保留一个设备连接，新连接会顶掉旧连接（旧连接关闭码 1008）。所有上行帧为文本 JSON：

```json
{
  "type": "snapshot",
  "session_id": "boot-or-reconnect-session",
  "seq": 1,
  "source_ts": 1693000000000,
  "source": "band",
  "device": {"display_name": "Xiaomi Smart Band 10 Pro", "model": "C905", "firmware": "..."},
  "state": {
    "worn": {"value": true, "source": "band", "source_ts": 1693000000000},
    "mode": {"value": "balanced"}
  },
  "metrics": {
    "hr_bpm": {"value": 72, "source": "band", "source_ts": 1693000000000, "observed_at": 1693000000000},
    "daily_summary": {
      "value": {
        "local_date": "2026-12-21",
        "tz_offset_min": 480,
        "steps": 7036,
        "calories_kcal": 494,
        "exercise_minutes": 54,
        "hr_max_today": 112,
        "hr_min_today": 53,
        "hr_resting_today": 54,
        "source_ts": 1693000000000
      }
    }
  }
}
```

支持的 `type`：

- `snapshot`：首次/整份快照。样本字段只在实际值变化或首次出现时追加基线行；`daily_summary` 只进入 latest 和每日宽表，不进 samples。
- `update`：增量更新，只提交变化字段；未变化的字段不会追加样本。若同值字段带了更新的 `source_ts`（如实时心率/压力/血氧），会刷新 `latest` 并广播，但仍不追加 `samples` 历史行。
- `keepalive`：可带一个或多个字段刷新 `observed_at`/`source_ts`，值未变不写历史样本；也可只 `{"type":"keepalive","seq":...}`。
- `ping`：回 `{"type":"pong","seq":...,"server_time":...}`，最多每 30 秒持久化一次 `last_seen_at`。
- `event`：带 `name`、`source_ts`、`source`、`data`；按 `(name, source_ts)` 幂等去重，回 ack（含该事件自身 `timing`）后向所有客户端广播 `{"type":"event",...,"timing":...}`，事件不覆盖最近一次遥测 `timing`。
- `cmd_ack`：带 `cmd_id`、`ok`、可选 `error`/`rtt_ms`，除 ack 外会把队列中对应 `queued`/`sent` 命令终结为 `succeeded` 或 `failed`（重复 ack 幂等，不改写已终结状态），并向客户端广播 `commands`。

设备连接就绪后，服务端会从队列取出未过期的 `queued`/`sent` 命令，按创建时间顺序发送下行帧：

```json
{
  "type": "command",
  "command": {
    "id": "cmd_0123456789abcdef",
    "action": {"type": "vibrate", "pattern": [120, 80, 200]},
    "created_at": 1693000000000,
    "expires_at": 1693000060000
  }
}
```

命令动作由共享 Rust 核心 `crates/kairo-core/src/device.rs` 解析并校验，例如振动（`vibrate` 预设/时长/图案/取消）、本地通知 v2（`notify`）、亮度（`brightness`）、点亮屏幕（`display_wake`）、屏幕常亮（`wakelock`）以及 `display_info`/`system_info`/`device_caps` 查询。手环通知事件由 Android 客户端以 `type=event, name=notify.event` 上报，`data` 包含 `kind`（`open`/`destroy`/`action`/`ui`）、`notificationId`、`actionId`、`atMs` 与 `sequence`，可在 `/api/private/history?kind=event&name=notify.event` 查询。`kind=ui` 表示自定义页面按钮配置 `emit:<ID>` 后回传的页面事件，此时 `notificationId` 为页面模板 ID，`actionId` 为事件 ID。

`snapshot`/`update`/`keepalive`/`event`/`cmd_ack` 的 ack 形如：

```json
{"type":"ack","seq":1,"ok":true,"session_id":"...","version":1,"changed":true}
```

校验失败回 `{"type":"error","seq":1,"ok":false,"error":"..."}`，连接不会断开。字段只接受已注册的：

- state：`worn`、`activity`（`idle|walking|active`）、`cadence_spm`、`sleep_state`、`sleep_stage`、`battery_pct`、`charging`、`mode`（`eco|balanced|workout|gesture_high_res`）
- metrics：`hr_bpm`、`hr_zone`、`stress_score`、`stress_status`、`vitality_score`、`spo2_pct`、`hrv_ms`、`hrv_status`、`hrv_night`、`hrv_baseline`、`sleep_report`、`sleep_summary`、`sleep_score`、`temp_board_c`、`temp_bat_c`、`daily_summary`

`daily_summary` 固定字段：`local_date`(必填 `YYYY-MM-DD`)、`tz_offset_min`（-840..840，缺省存 0）、`steps`、`distance_m`、`calories_kcal`、`exercise_minutes`、`stand_count`（有效站立次数，不是小时数）、`hr_max_today`、`hr_min_today`、`hr_resting_today`、`source_ts`；未上报的累计指标保留 NULL，不当作 0。数值要求非负。手机端的今日最高/最低/静息心率取自原厂 `daily_report0` 实时记录。

### 睡眠与 HRV 记录

Kairo Node 在实时采集、离线分段回传和已保存离线分段重新加载时，从已校验的 MPP1 解析出低频健康记录。
手机每次将最多 128 条记录作为 `event`（`name=health.capture`，`data.records` 数组）入持久化 outbox，
每条含 `captureId`、`frameSeq`、`recordIndex`、`kind`、`sourceTs`（Unix 毫秒，载荷无时间时为 null）和 `data`。
服务端按捕获 ID、原始帧序号、帧内记录位置和类型去重，独立保存每条数据，迟到记录仍进入历史。
`sleep_summary` 另外按 `(data.sessionId, data.revision)` 作为已提交最终会话的业务身份去重：
手环采集重启后可能用新的 capture ID 和帧号重发相同最终快照，服务端只保留首次入库的历史样本并只向订阅端广播实际新写入的记录，重复记录仍正常 ACK。
通过 `/api/private/history?kind=event&name=health.sleep_stage` 等查询单类记录，`/api/private/latest` 返回最近测量状态。

`source` 统一表示上报端，Kairo Node 的普通遥测和健康事件均为 `android`。服务端从 `health.capture`
独立生成所有睡眠及 HRV 最新字段；普通 `snapshot`/`update` 内的这些字段会被忽略，其他字段正常入库。
实时采集和离线回传采用相同的健康记录协议，原始测量时间与捕获身份用于溯源和去重。

| `kind`（历史 name 加 `health.` 前缀） | 数据 | 最新状态/指标 |
|---|---|---|
| `sleep_state` | 原厂睡眠检测状态事件及原始时间 | `state.sleep_state` |
| `sleep_stage` | 30 秒暂定槽、阶段、槽时间、观察时间、是否补发、会话结束；同一槽后续记录可修订 | `state.sleep_stage` |
| `sleep_summary` | 完整通过 BEGIN/INTERVAL/COMMIT 的最终会话、revision、区间及统计 | `metrics.sleep_summary` |
| `sleep_report` | `algo_sleep0` 扩展报告的入床/离床、入睡/结束、在床时长、潜伏期、效率、睡眠时长、浅睡/REM/深睡分钟 | `metrics.sleep_report` |
| `hrv_cycle` | 周期状态 10/100、有效 RMSSD 或 null | `metrics.hrv_ms`（最近有效值）、`metrics.hrv_status` |
| `hrv_night` | 原厂夜间 HRV 汇总及状态 | `metrics.hrv_night` |
| `hrv_baseline` | 原厂 HRV 基线上下界及状态 | `metrics.hrv_baseline` |
| 服务端派生（不上行） | 根据最终分期的 `sleep_summary`、匹配的 `sleep_report`、`hrv_night`/`hrv_baseline` 及近 60 天最终睡眠历史计算 | `metrics.sleep_score`（`source=relay`） |

实时槽与最终会话使用各自独立的 session ID（十进制字符串以保留完整 u64 精度）。最终会话要按
session ID/revision 采用最新提交版本；实时观察历史保留每个槽的原始修订。扩展报告独立于最终分期，
两者按时间范围关联。字段依据见 [睡眠虚拟协议](../../docs/reference/canopus-sleep-topics.md) 和
[日常 uORB ABI](../../docs/reference/daily-uorb-abi.md)。

### 睡眠评分 `sleep_score`

服务端在每次新写入/更新的 `sleep_summary`、`sleep_report`、`hrv_night` 或 `hrv_baseline` 后自动重算并发布
`metrics.sleep_score`。客户端无需上报该字段；服务端启动时也会为已有数据库的最近最终睡眠补算。
评分不是医学诊断，只用于趋势参考。

- `algorithm`：`kairo_sleep_v1`
- `status`：`ok`（全权重、完整参考）、`partial`（部分数据或历史不足）、`insufficient`（有效权重 < 70%，`score=null`）、`nap`（小睡，`score=null`, `excluded=true`）
- `score`：0–100；`breakdown` 列出每个分项的 `key`/`label`/`score`/`weight`/`weighted`/`detail`
- `durationMinutes`、`targetDurationMinutes`、`historyNights`；`deepPct`、`remPct`、`efficiencyPct`、`latencyMinutes`、`hrvMs`、`hrvBaseline`、`rhythmDeviationMinutes`（可用时）
- `sessionId`、`revision`、`startTs`、`endTs`、`computedAt`、`limitations`

算法口径：

- 硬规则：最终睡眠时长 < 3 小时，或根据 `daily_summary.tz_offset_min` 判断当地开始时间在 08:00–18:00，标为 `nap` 不计分。
- 分项权重：时长 30%、连续性 25%、结构 20%、恢复（HRV）15%、作息规律 10%。缺失的分项不参与，按有效权重归一化；有效权重不足 70% 不出分，70–99% 标为 `partial`，历史不足 14 晚时使用默认目标 8 小时且不计规律项。
- 时长：参考历史不足 14 晚时目标 480 分钟；达到后取近 28 晚主睡眠（≥3 小时且按 `daily_summary.tz_offset_min` 判断非白天）中位时长，限制在 420–540 分钟。低于目标 90% 开始扣分，高于 115% 轻微扣分。
- 连续性：`0.8*效率分 + 0.2*潜伏期分`（缺少匹配的扩展报告时只用效率估算）；效率 55%→0、90%→100；潜伏期 120 分钟→0、20 分钟→100。
- 结构：深睡 15%–25%、REM 20%–30% 为满分，偏离按比例/轻微扣分，下限 60 分；有最终分期阶段时长时优先用分期。
- HRV：同夜窗口内取原厂有效夜间均值与基线；低于基线按比例（70 分基准），在基线区间内 70–100 分，高于上界 100 分。
- 作息：达到 14 晚历史后，以近 14 晚主睡眠中点与本次的圆周差中位数衡量，≤30 分钟满分，≥120 分钟 0 分（正常睡眠跨越午夜时按 24 小时周期处理）。
- 同一 `(sessionId, revision)` 的最终分期重复回传会被业务去重，不触发重算或广播；HRV 或扩展报告稍后到达时会自动重算并更新评分。

网页 `/` 的睡眠区域直接展示 `sleep_score`、状态、有效权重及分项进度条。

### 查询/实时客户端 `/ws/client`

连接后立即收到当前 `PublicLatest`（以及一条 `{"type":"commands","commands":[...]}`），之后在设备连接/断开、快照变化、命令创建/状态变化/过期时收到更新。新的 `health.capture` 批次会以 `type=event`、`name=health.capture` 推送原始记录，再广播最新快照（其中包含服务端重算后的 `metrics.sleep_score`）。页面启动和重连后通过 `/api/private/history` 补取实时分期、修订和 HRV 周期。客户端可发 `{"type":"ping"}` 收 `{"type":"pong","server_time":...}`；可带 `seq` 用于往返耗时测量，服务端会在 pong 中原样返回该 `seq`。慢客户端会丢帧，不阻塞写入者。

### 上行耗时观测

每次 `snapshot`/`update` 的 ack 与服务端广播快照中的 `timing` 包含：

```json
{
  "source_ts": 1693000000000,
  "client_observed_at": 1693000000100,
  "received_at": 1693000000180,
  "stored_at": 1693000000183,
  "ack_at": 1693000000184,
  "broadcast_at": 1693000000185,
  "apply_ms": 2.74
}
```

- `source_ts` 取本次 `state`/`metrics` 字段有效 `source_ts` 的最大值，`client_observed_at` 取本次字段上报时间最大值（旧客户端仅发 `observed_at` 时回退到它）；`received_at` 为服务端开始处理时刻，`stored_at` 为入库提交时刻，`apply_ms` 为 `Apply` 总耗时（毫秒）。
- `ack_at` 在服务端发出 ack 前写入（ack 帧中的 `timing` 带 `ack_at`，但不含 `broadcast_at`），`broadcast_at` 在广播快照前写入；广播快照及后续 `/api/private/latest` 同时包含两者。
- `keepalive` 不覆盖最近一次遥测 `timing`；`event` 的 ack 与事件广播携带事件自身 timing，但不影响设备最近遥测 `timing`。
- `ack` 帧另带 `server_time`（服务端毫秒时间），用于手机/调试侧时钟对比。

## 存储与合并规则

SQLite（`modernc.org/sqlite`，WAL，`busy_timeout=5000`，单连接）表：

- `schema_meta`：schema 版本。
- `device_info`：单行 `id=1`，含 `display_name`、`model`、`firmware`、`created_at`、`last_seen_at`。
- `device_latest`：单行最新快照，`state_json` / `metrics_json` + `session_id`、`version`、`last_source_ts`、`updated_at`、`timing_json`（最近一次遥测上行各阶段耗时）。服务重启后在线状态默认离线，等手机重连上报。
- `samples`：`(kind, name, value_type, value_json, source, source_ts, received_at, client_observed_at, stale, session_id, seq)`，唯一约束 `(session_id, seq, name)`；用于 `hr_bpm`/`worn` 等连续指标与 `event`。
- `daily_summary_snapshots`：每条每日摘要上报一行，主键 `(local_date, source_ts)`，重复不会重复插入；`INSERT OR IGNORE` 保证重发幂等。
- `commands`：服务端到设备的下行命令持久化队列；状态迁移只允许从 `queued`/`sent` 进入 `succeeded`/`failed`/`expired`/`canceled`，已终结命令不会被重复 ack 改写；索引覆盖状态与创建时间。

合并规则：

- 字段带旧 `source_ts` 不会覆盖更新的 latest，也不会把 `last_source_ts` 往回拨；但合法的旧 `daily_summary` 仍写入它所属日期的历史宽表。
- `stale=true` 不能覆盖非 stale 值；只允许在没有值或现有值已 stale 时写入，不追加历史样本。
- dirty/stale 状态恢复后新的非 stale 值正常覆盖。
- `daily_summary` 只保留最新值和宽表快照，不写入 `samples` 字节/TEXT 历史。
- 仅当 latest 的实际内容变化或新字段出现时 `version` 才 +1；同 `source_ts` 同值重发完全幂等（不改 observed_at、不 bump version）。

## 部署示例

### Docker

`services/relay/Dockerfile` 是 runtime-only 镜像：只把本地交叉编译好的 Linux 二进制复制进 distroless 运行环境，不包含 Go 工具链，也不在服务器上编译。部署、回滚和数据库迁移备份统一使用 [deploy-relay](../../.agents/skills/deploy-relay/SKILL.md) 技能脚本：

```bash
# 在仓库根目录执行：本地测试、交叉编译、上传并重建容器
python3 .agents/skills/deploy-relay/scripts/deploy.py

# 需要部署未提交改动时
python3 .agents/skills/deploy-relay/scripts/deploy.py --allow-dirty

# 回滚到上一版
python3 .agents/skills/deploy-relay/scripts/deploy.py --rollback
```

脚本只上传二进制、`Dockerfile` 和空的 `data/` 目录到服务器临时目录，由服务器构建极简运行镜像并执行 `docker compose up -d --force-recreate`，通过 `/healthz` 验证。镜像以 distroless `nonroot` 运行，镜像内 `/data` 已属 uid 65532；使用宿主目录绑定挂载时确保目录对该 uid 可写。

### systemd（先 `go build -o /usr/local/bin/kairo-relay .`）

```ini
[Unit]
Description=Kairo Relay
After=network-online.target
Wants=network-online.target

[Service]
User=kairo
Group=kairo
EnvironmentFile=/etc/kairo-relay.env
ExecStart=/usr/local/bin/kairo-relay
Restart=on-failure
RestartSec=3
NoNewPrivileges=true
ProtectSystem=strict
ReadWritePaths=/var/lib/kairo-relay
WorkingDirectory=/var/lib/kairo-relay

[Install]
WantedBy=multi-user.target
```

`/etc/kairo-relay.env` 示例：

```bash
RELAY_ADDR=127.0.0.1:8787
RELAY_DB=/var/lib/kairo-relay/relay.db
RELAY_TOKEN=<long-random-token>
```

反向代理（Caddy 示例）：

```caddyfile
relay.example.com {
    reverse_proxy 127.0.0.1:8787
}
```

Caddy 自动处理 HTTPS 供手机/浏览器连接；如果浏览器前端与 relay 不同源，在 `RELAY_ALLOWED_ORIGINS` 里加前端 origin。

## 测试

```bash
cd services/relay
go test ./... -count=1
go vet ./...
go test -race ./... -count=1
```

测试覆盖 HTTP 鉴权、CORS、WS 设备/客户端流程、单设备替换、快照幂等、乱序/stale/keepalive、游标分页、daily summary 宽表与 latest 选择。

## Android 客户端

Android 端已经接入这个中继服务，协议和离线队列只在共享 Rust crate `crates/kairo-relay` 中实现：

- `crates/kairo-relay`：WebSocket/TLS 连接、持久化 outbox、`session_id`/`seq` 幂等、ack 删除、重连退避、keepalive，以及手机 BLE 连接/认证状态变化、手环电量和充电状态上报。
- `crates/kairo-jni`：把 `RelayClient` 暴露给 Android；配置、队列和运行状态都保存在手机应用私有目录 `kairo-relay/`。
- `apps/kairo-node`：`RelayService` 是前台服务，`RelayManager` 直接订阅 `BleHub` 的连接/采集状态（Activity 进入后台后也能观察），负责中继轮询领取下行命令并交给 `BleHub` 执行手环动作，完成后回传 `cmd_ack`；NSH 页面负责配置和展示队列/连接状态。
- 通过 SAF 导出 CAP1/MPC 文件成功后，会入队 `capture_exported` 事件（只包含文件名和字节数，不包含原始文件内容）。

手机端上报已确认的实时数据及离线健康记录，包括 BLE 连接/认证、电量、心率、压力、血氧、HRV、睡眠状态、实时阶段和最终分期。CAP1 原始内容和 PPG 高频波形保存在手机本地。

## v0 范围外

- 不做内置 TLS/账户体系/多用户鉴权；按单用户 + 反向代理部署。
- 不存 CAP1 原始文件、PPG 高频波形；后续如需云端查看 CAP1，走独立上传路径（对象存储/文件索引），不塞进 `samples`。
