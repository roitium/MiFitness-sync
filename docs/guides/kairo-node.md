# 独立客户端架构与当前进度

目标是不依赖 AstroBox 运行小米手环 10 Pro 的采集与展示流程。当前仓库已经建立
可移植 Rust 协议核心、Android 宿主和 NSH TSX 界面三层结构，并明确保证协议
逻辑不绑定 Android、NSH 或某个 UI。

## 分层

```text
未来客户端（Android / 桌面 / CLI / Web）
  ├─ 平台 UI
  ├─ 平台 BLE / 网络 / 文件等传输适配
  └─ kairo-core（纯 Rust、无平台依赖）
       ├─ CPC2 头与请求编码
       ├─ CanopusConnect 19/20/21 消息编码
       ├─ WearPacket 最小 Protobuf 编解码
       ├─ L1 帧、CRC16、流式重同步与 Cmd
       ├─ SAR V2 窗口、ACK/NAK、重传和会话重置
       ├─ L2 通道、AES-128-CTR 加解密
       ├─ 小米 AuthKey KDF、HMAC-SHA256、AES-128-CCM
       └─ 蓝牙认证与 Canopus 收发状态机

当前 Android 宿主
  ├─ MainActivity：权限、生命周期、NSH host bridge
  ├─ BleHub：扫描结果缓存与 BluetoothGatt 回调
  ├─ BleService：前台服务与通知
  ├─ kairo-jni：只负责 Java ↔ Rust 边界
  └─ NshView + nsh.aar
       └─ apps/kairo-node/nsh/App.tsx
```

### `crates/kairo-core`

- `#![forbid(unsafe_code)]`，不引用 Android、JNI 或 NSH。加密使用
  `aes`、`ctr`、`ccm`、`hmac`、`sha2` 这几个纯 Rust crate。
- `cpc2`：固定 36 字节小端头；REQUEST 的 `result` 固定为 0，RESPONSE 才解释
  1..8。
- `canopus_connect`：opcode 19 `CONNECT_SEND`、20 `CONNECT_LISTEN`、
  21 `CONNECT_MESSAGE`；模块 id 为 1..16 个 `[a-z0-9_]`，单条 data 最多
  480 字节，文本和二进制显式区分。
- `mpp1`：32 字节离线帧头与 CRC32 校验，payload 最多 448 字节。
- `waveform`：PPG 40 字节记录解析、8 秒环形缓冲、四阶
  0.5–8 Hz 带通滤波、峰值降采样和带通模式默认极性翻转。
- `offline`：MRT1 分块重组、MPR1 压缩分段解码、XOR/零游程解压、
  MPP1 帧重建与 CRC32 校验。
- `capture`：独立的采集状态机、uORB 节点选择、采样率配置、全节点
  探测、离线记录列表/回传/删除、CAP1/MPC 导出数据生成和 Dashboard 快照；
  实时 CAP1 追加落盘、离线 MPR1/MPC/CAP1 持久化与重启恢复。
- `storage`：应用私有目录下的实时与离线文件管理、安全路径校验、原子写入、
  文件列表与删除。
- `module_manager` / `canopus_package`：Canopus 设备/模块查询、启用/禁用/
  激活/删除/回滚、`.canopus` tar 解析、CMI2 回执校验、ELF/资源哈希校验、
  `STAGE_*` 分块上传、失败中止与安装状态机。
- `layer1` / `sar`：L1 帧解析、分片流重同步、BLE 窗口分档、ACK/NAK、
  超时重传和会话重启。
- `layer2`：L2 通道与 `Write` / `WriteEnc`。当前小米 V2 协议用 16 字节会话
  密钥同时作为 AES-128-CTR key 与 IV，和已验证的 AstroBox 行为一致。
- `proto` / `auth` / `client`：认证三阶段的 Protobuf 字段、KDF、签名、
  CCM 加密和 WearPacket L2 状态机。设备可能在最后一条
  `AuthDeviceConfirm` 就使用带密钥的 L2，因此会话密钥会在发出
  `AuthAppConfirm` 时提前安装。`client` 还为 Canopus 请求分配
  `request_id`，把 RESPONSE 匹配回 pending 请求并发出 10 秒超时事件。
- `session`：与传输无关的连接、认证和监听状态。

Android、桌面、CLI 或 Web 客户端都可以直接依赖该 crate。UI、BLE 栈、权限、
通知、文件系统和 OAuth/登录流程留在各自客户端，不进入协议核心。

### 当前 Android 宿主

`apps/kairo-node` 采用以下结构：

- Java Activity 挂载 `com.longbridge.nsh.NshView`，加载 APK 内的
  `assets/nsh/bundle.nshc`。
- NSH TSX 只负责界面和交互，通过 `host.call()` 调用 Android 宿主注册的
  `core.*`、`ble.*` 处理器；宿主通过 `nsh.send("ble.state", ...)` 推送状态。
- `BleHub` 使用系统 `BluetoothLeScanner` 扫描 BLE 设备，并在用户选择设备后
  建立 `BluetoothGatt` 连接、发现服务。
- 小米 BLE 特征值按 UUID 子串匹配：
  - 服务：`fe95`
  - 写入：`005f`
  - 通知：`005e`
  - 配对探测读取：`0050`
- GATT 发现后请求 MTU 517；实际单次写入上限取 `max(20, mtu - 3)`，并将
  L1 帧按该上限分片。通知启用后先用 `0050` 做一次尽力而为的读取，作为
  系统配对/加密完成的闸门，再启动独立协议会话。
- Android 把通知原始字节送进 Rust 状态机，并按顺序把 Rust 产出的写块用
  `WRITE_TYPE_NO_RESPONSE` 写回 `005f`。
- `BleService` 作为 `connectedDevice` 前台服务持有扫描/连接阶段的通知。
- `kairo-jni` 把少量公开能力暴露给 Java，不包含协议状态机。

## 多客户端约定

后期增加其他客户端时按以下边界扩展：

1. **协议能力只加到 `kairo-core`**：新的帧格式、认证步骤、分片/重组、
   响应匹配和状态迁移先写为核心类型与单元测试。
2. **传输实现放在客户端侧**：Android 用 `BluetoothGatt`；桌面可用
   `btleplug` 或平台原生 API；测试和回放可用文件/内存 transport。
3. **UI 不直接拼协议字节**：TSX、桌面 UI、CLI 只调用客户端适配层或核心 API。
4. **平台桥保持薄**：JNI、C ABI、WASM 导出只做数据转换和错误映射。
5. **共享测试向量**：CPC2、CanopusConnect、WearPacket L2 和 MPP1 的字节级
   用例留在核心，所有客户端复用。

如果未来需要 NSH 桌面端或纯 Rust UI，可以直接用 Rust 依赖 `kairo-core`
并挂载平台 `AppView`；当前 Android 第一版继续使用现成 `nsh.aar`，避免维护
自定义 Android NSH runner。

## 当前已实现

- CPC2 请求编码与解码、REQUEST 的 `result = 0` 校验。
- CanopusConnect LISTEN/SEND 请求编码和模块消息解码。
- MPP1 帧编解码及 CRC 校验。
- WearPacket 认证 Protobuf 最小字段编解码：
  `AuthAppVerify` / `AuthDeviceVerify` / `AuthAppConfirm` /
  `AuthDeviceConfirm` / 账户错误码。
- MiWear 认证：AuthKey 十六进制解析、KDF、设备 HMAC 校验、App 签名、
  AES-128-CCM 加密 `CompanionDevice`、确认结果处理。
- 自动校时：认证成功后通过 WearPacket `SYSTEM(2)` / `SET_SYSTEM_TIME(3)`
  下发 `SystemTime`（`Date` + `Time` + `Timezone` + 12/24 小时制），经
  `L2Packet::pb_write_enc` 加密写入 SAR 队列。Android 端每次收到核心
  `authenticated` 事件时按手机当前 `Instant`、系统时区、夏令时和系统
  12/24 小时设置构造并发送；时区 `offset` / `dst_saving` 按 15 分钟块
  计算（如 UTC+8 = 32，DST 为 0），并按 **ZigZag sint32** 编码（32 编码为
  raw varint 64；不能用普通 int32，否则手环会解成 16 block 造成 +4 小时偏移）。
  校时失败不会破坏认证状态。
- L1 V2：`0xA5A5` 帧、CRC16-ARC、StartReq/StartRsp、重复/乱序重同步、
  按 BLE 写入上限分档的窗口、累积 ACK/NAK、超时整窗重传和会话重启。
- L2：PB `1` 与 Canopus `0x43` 通道、明文 `Write` 和 AES-128-CTR
  `WriteEnc`，认证后可以发送加密的 Canopus 请求。
- CPC2 在线 RPC：请求 ID 分配、RESPONSE/EVENT 解码、pending 请求匹配、
  10 秒超时、`CONNECT_LISTEN` 发送与响应事件上报。
- Canopus 模块命令链路：认证后自动订阅 `kairo_probe`，按响应顺序串行发送
  `PING` / `LIST` / `RECORD_LIST` 及采集命令，避免并发覆盖控制消息。
- Android 运行时权限申请、BLE 扫描、设备列表、GATT 连接、服务发现、
  MTU 协商、通知订阅、原始字节收发和 500 ms 协议 tick。
- NSH TSX 状态面板、设备列表、扫描/连接控制、AuthKey 输入、协议状态、
  MTU/写块显示、CPC2 LISTEN 预览与已认证后的 LISTEN 发送按钮。
- 采集控制面板：开始/停止采样、刷新模块、全节点探测、uORB 节点筛选
  与选择、默认/全选/清空、节点采样率、P1/P2 高频开关、Q0 固定高频。
  其中 `algo_osahs_mem0`、`algo_stress0` 会以红色“禁止打开”标注并禁用开关，
  默认预设、全选和开始命令都会排除它们（打开前者会干扰官方压力 / HRV 输出，
  打开后者会影响官方压力测量）。
- 实时 PPG 波形：`ppgq0`–`ppgq3` 与 Ch0–Ch3 切换、原始 ADC /
  0.5–8 Hz 带通显示、采样率与窗口点数显示。
- 手环离线记录：时长（含无限）/容量配置、列表读取、回传、删除、
  CAP1 与 MPC 导出；Android 端通过 SAF 的 `ACTION_CREATE_DOCUMENT`
  让用户选择保存位置，并在后台线程写文件。
- 本地持久化：实时流写入 `<filesDir>/kairo/live/*.cap1`；离线回传
  写入 `<filesDir>/kairo/offline/<capture_id>/`，包含
  `segment_*.mpr`、`capture.mpc`、`capture.cap1`。应用重启后从磁盘恢复
  离线 capture 列表，可在本地文件区逐个通过 SAF 导出或删除。
- Canopus 模块管理：查询设备 target/安全模式/槽位与已安装模块，支持启用、
  禁用、激活、删除；通过 SAF 选择 `.canopus` 包安装，客户端校验 manifest、
  目标匹配、ELF/资源 SHA-256 与 CMI2 回执后按 508 字节分块上传。
- 开机自启（Canopus boot persistence）：刷新模块时通过 `QUERY_BOOT(23)` 读取
  框架是否支持开机自启以及当前是否已固定（flags bit0=supported、bit1=pinned），
  支持时可通过 `SET_BOOT(24)` 开关。切换成功后提示重启手环；重启后由 Canopus
  框架在开机阶段自动安装并恢复已固定模块（如 `kairo_probe`），不需要手机保持
  连接。不支持该能力的固件会在模块面板显示“不支持”。
- JNI 写队列会保留一次核心输出的全部 BLE 写包，避免认证尾包与后续
  Canopus 控制命令同批产出时只发送第一包。
- 设备控制层（`crates/kairo-core/src/device.rs`）：将语义动作编码为
  `kairo_probe` 的 `DEVICE_ACTION` 命令，维护能力集、单飞执行队列、
  12 秒回复超时和最近 24 条执行结果；支持振动（原生预设、指定时长、
  1–16 段自定义图案、停止振动）、Canopus 通知 v2（标题/正文/来源/图标、
  伴随振动或自定义节奏、`reminder` 提醒弹窗、`events` 事件监听及动作标签/
  ID，不镜像手机系统通知）、亮度（0–100）、点亮屏幕、屏幕常亮锁以及显示/
  系统/设备能力查询。手环上报的 `NOTIFY_EVENT`（`open` / `destroy` /
  `action` / `ui`）会进入快照的最近 24 条事件队列；Android 控制面板和未来
  其他客户端都只依赖这一层。自定义页面的动作按钮配置 `emit:<ID>` 后会由
  手环回传 `kind=ui id=<模板 ID> action=<ID>`，表示页面事件。
- Kairo 自定义页面（KUI，详见 [`docs/guides/canopus-kui.md`](canopus-kui.md)）：支持 `ui_store`
  （持久化/临时模板）、`ui_open`、`ui_delete` 以及 `ui_fill` 实时填充。模板中
  可用 `{{key}}` 占位符引用填充值；`ui_fill` 校验键名、单值 255 字节与整体
  512 字节上限后以二进制 `KUI` 分片下发，手环保留最近 8 组填充值并在当前
  页面打开时立即重绘。能力通过 `DEVICE_CAPS` 的 `ui_fill=1 ui_fill_max=512
  ui_state=1 ui_color=1` 宣告；`ui_state` 允许字符串/布尔/整数填充值以及开关、方块、
  进度条的状态绑定；`ui_color` 允许节点及列表/方块项设置 `foreground`/`background`/
  `border` 颜色（`#RRGGBB` 或 `{{key}}` 动态颜色）。通知动作 `ui` 字段绑定模板，点击后跳转；`emit:<ID>`
  按钮回传 `ui` 事件。
- 手机下行通道与自建中继（`services/relay/`）：中继新增持久化命令队列
  `POST /api/private/commands`、`GET /api/private/commands`、`GET /api/private/commands/{id}`、
  取消接口以及 WebSocket `/ws/client` 的 `commands` 广播；手机会话已认证
  时通过 `/ws/device` 发送 `command` 下发帧，领取后执行手环动作并回传
  `cmd_ack`，中继记录成功/失败/过期/取消与 RTT。Android 通过
  `observeDevice` 监听设备快照增量，并把新的通知事件以 `notify.event`
  写入中继事件流（`kind` / `notificationId` / `actionId` / `atMs` /
  `sequence`；`kind=ui` 时 `notificationId` 为页面模板 ID，`actionId` 为页面
  事件 ID）。离线命令入队并在重连后补发，重复 ack 幂等；命令默认
  60 秒过期（可配 5–3600 秒）。
- NSH 界面新增“控制”页，展示认证/忙碌/队列/能力状态，提供振动、通知 v2、
  自定义页面（含 `{{占位符}}` 模板编辑、实时填充 JSON、上传/填充刷新/打开/
  删除）、`emit:<ID>` 动作编辑、屏幕与系统查询操作，以及错误/成功提示、
  最近执行记录和最近通知事件列表；页面事件会显示在“通知事件”中。
- 通知事件后端现状：固件 `kairo_probe`、Rust 核心、Android、NSH 与中继
  已经打通 `NOTIFY_EVENT` / `notify.event` 链路。小米手环 10 Pro（3.101.043）
  的 V8 通知记录已接线事件后端并完成真机验证，`DEVICE_CAPS` 返回
  `notify_events=1`、`notify_actions=1`，支持 `open` / `action` / `destroy`
  以及自定义页面按钮上报的 `ui` 事件；其余目标平台仍返回 `notify_events=0`、`notify_actions=0`，`events=true`
  的请求会被设备拒绝。
- 提醒标记（`reminder` / `FLAG_REMINDER`）设计行为：开启后手环直接亮屏
  并展示通知/提醒，这条直达展示路径不会产生“已打开（`open`）”事件；
  只有用户随后从下滑通知中心点进该通知时，才会上报 `open`。动作按钮与
  销毁事件则取决于用户在该通知上的后续操作。现有固件通知记录中的
  `+0x48`/`+0x4c` 是自定义详情页创建/销毁回调（`(msg, parent, user_data)`，
  接管标准详情 UI），并非打开/关闭事件钩子，因此未接线，避免破坏通知
  详情页或误报事件；`+0x44`（列表行点击，上报 `open` 后委托原厂详情页）、
  `+0x40`（内容点击，去重后上报 `open`）、`+0x3c`（动作按钮，上报 `action`）
  与 `+0x38`（移除，上报 `destroy`）已接线。
- 小米账号登录与设备同步（`crates/kairo-account/`）：
  `account.xiaomi.com` 密码登录、`miothealth` service token/`passToken`
  保存、应用内 WebView 二次验证、Cookie 换票与同 UA 重试、
  用 `passToken` 刷新 service token、
  拉取账号信息、调用 `/app/v1/source/get_source_list` 同步设备列表。
  UI 可将设备的 `detail.encrypt_key` 直接设为 AuthKey；登录后在
  `SharedPreferences` 中保存 token（开发阶段明文）。
- Rust JNI 为 `arm64-v8a`、`armeabi-v7a`、`x86_64` 三套 ABI 构建。

## 尚未实现

- 手机端“控制”页暂不提供定时/计划任务，服务端命令仅在下发时立即进入
  队列并执行；未来可在 `crates/kairo-account` 或 Rust 核心扩展日程调度。
- 旧 AstroBox 插件已弃用；GNSS 定位面板与 GNSS 节点选择未在独立客户端
  迁移，节点目录发现时会主动过滤 `gnss*` / `gps_*`。
- 按当前产品边界，未迁移 HTTP 导出服务；离线记录通过 Android SAF
  直接保存到用户选择的位置。
- Canopus 管理器的原生 UI 页面联动；当前模块查询、`.canopus` 安装与
  启停/激活/删除通过独立客户端面板完成。
- 旧版 AstroBox 插件 `integrations/astrobox-kairo-probe/` 已弃用并停止
  维护；新的客户端功能统一在 Rust 核心与独立 Android 客户端中实现，未来
  其他客户端也应复用 Rust 层而不是扩展 AstroBox 插件。
- AuthKey 与账号 token 的 Keystore 硬件加密保存、用户切换与凭据迁移流程。
  当前二者都保存在私有 `SharedPreferences`，明文且仅适合开发阶段；修改
  AuthKey 后需要重新连接。
- 小米账号二次验证通过应用内 WebView 完成并自动捕获会话，不依赖复制回调
  URL；短信/邮件验证码的直接提交界面尚未实现。
- 断线自动重连、同一个物理 BLE 链路上被其他 App 抢占时的共享会话检测。

界面只会在核心报告 `authenticated` 后显示“已认证”，不会把普通 GATT
连接误报为可采集状态。当前还没有真机跑通认证后的完整数据流，不能把
单元测试通过当成设备端验证成功。

## 构建与验证

工具链位于仓库内：

- NSH CLI 与 Android embed AAR：`toolchains/nsh/`
- Gradle 9.4.1：`toolchains/gradle/gradle-9.4.1/`
- Canopus CLI/源码：`canopus/`

Kairo Node 的运行时版本统一定义在根 `Cargo.toml` 的
`[workspace.package].version`。`kairo-core`、`kairo-node`、`kairo-account`
和 `kairo-jni` 都继承这个版本，界面中的 `Kairo Core` 与“同步核心”分别从
`kairo-core` 和 `kairo-node` 读取，Android 的 `versionName` 也从同一个值
生成。`versionCode` 由 `major * 1_000_000 + minor * 1_000 + patch` 计算。

正式构建并递增所有 Kairo Node 版本时使用：

```bash
python3 .opencode/skills/build-kairo-app/scripts/build_app.py \
  --abis arm64-v8a \
  --install \
  --serial <adb-serial>
```

构建 Android debug APK：

```bash
cd apps/kairo-node
./gradlew --no-daemon assembleDebug
```

产物：`apps/kairo-node/app/build/outputs/apk/debug/app-debug.apk`。
Gradle 的 `preBuild` 会自动调用：

- `scripts/build-nsh.sh`：NSH TypeScript 检查并生成 `bundle.nshc`
- `scripts/build-rust-android.sh`：用 Android NDK 编译三套 JNI 动态库

本机已通过的检查：

- `cargo test -p kairo-core`：46 个测试通过。
- `cargo test -p kairo-jni`：1 个测试通过。
- `cargo test -p kairo-account`：5 个测试通过。
- `cargo check -p kairo-jni`：通过。
- `nsh check App.tsx`：无类型错误。
- `./gradlew --no-daemon :app:lintDebug assembleDebug`：Lint 0 error，
  APK 构建成功，包内含三套 ABI 的 `libkairo_jni.so`、`libnsh.so` 和
  `assets/nsh/`。

当前环境没有连接 Android 设备，因此 BLE 扫描、权限弹窗、前台服务、GATT
连接、MTU 协商、认证、Canopus 控制、实时波形、离线记录和 SAF 导出尚未
完成整链路真机验证；APK 构建成功不等价于设备端协议已跑通。

## 许可边界

仓库内自有代码采用 MIT，但整个组合仓库并非纯 MIT：

- `canopus/` 是上游 [AstralSightStudios/Canopus](https://github.com/AstralSightStudios/Canopus) 的修改副本，按 **AGPL-3.0-only** 分发，见 [`canopus/LICENSE`](../canopus/LICENSE) 与 [`canopus/MODIFICATIONS.md`](../canopus/MODIFICATIONS.md)。由其构建的 Supervisor、CLI、安装器表盘同样属于 AGPL-3.0-only 覆盖面；上游 README 的模块豁免仅适用于其中列出的模块用法。
- `crates/kairo-account/src/xiaomi.rs` 直接移植自
`AstroBox-NG-Module-Account`（AGPL-3.0 + 署名附加条款），因此整个作品若对外
分发，需要遵守 AGPL-3.0 及其附加署名要求，不能仅按 MIT 发布。内部开发阶段
按此临时使用。
- 小米云协议与记录解码部分改编自 `HUAYUE1024/mi-fitness-mcp-cn`（MIT），详见根目录 `NOTICE`。
