# Kairo / MiFitness-sync

小米手环 10 Pro（国行 `3.101.043`）相关的工具与研究仓库。项目最早是 Python
编写的小米运动健康（Mi Fitness）云端同步工具，现已完整收敛到
[`cloud-sync/`](cloud-sync/README.md)；仓库其余部分是设备侧原始传感器采集、
独立客户端、中继服务和实验工具链。

## 仓库结构

| 路径 | 说明 |
|---|---|
| `cloud-sync/` | Python 小米云同步工具 `kairo-sync`：源码、测试、依赖、说明与背景文档 |
| `crates/` | 可移植 Rust 协议核心 `kairo-core`、小米账号与设备同步 `kairo-account`、JNI 适配层 `kairo-jni`、`kairo-node` |
| `apps/kairo-node/` | 脱离 AstroBox 的 Android 客户端与 NSH TSX 界面 |
| `services/relay/` | 手机与手环之外的自建 Go 中继服务 |
| `firmware/canopus-kairo-probe/` | 手环端 Canopus 原生模块，读取 `/dev/uorb` 原始传感器节点 |
| `canopus/` | 本地 Canopus 源码/工具链（含上游快照与本项目修改）、CLI 和构建环境脚本 |
| `toolchains/` | 外部构建依赖：`llvm/` 链接归档工具、`gradle/`、`nsh/`（见 [`toolchains/README.md`](toolchains/README.md)） |
| `tools/probe-py/` | Python 抓包解析、离线记录与 PPG 分析工具包 `kairo_probe_tools` |
| `integrations/astrobox-kairo-probe/` | 已弃用的 AstroBox 插件，仅作历史参考与抓包格式对照 |
| `integrations/opencode-kairo-notify/` | OpenCode 通知桥接集成 |
| `docs/` | 设备探针、独立客户端、KUI 与开发记录等文档（见 [`docs/README.md`](docs/README.md)） |
| `release/` | 已编译成品：Android 应用、Canopus 安装器表盘、`kairo_probe` 设备模块 |
| `data/` | 本地抓包和分析产物（不随仓库分发，已 gitignore） |

## 小米云同步（Python）

`cloud-sync/` 只保留小米云 adapter（登录、签名、RC4 解密、分页与原始记录
解码），数据保存逻辑、SQLite schema、同步引擎和 CLI 全部按本项目重写。
支持活动半小时桶、睡眠（含完整 HRV）、心率、血氧、压力、体重/体脂、运动
和异常心率事件。

```bash
cd cloud-sync
uv sync
uv run kairo-sync --help
```

完整安装、登录、同步、查询、重建、环境变量和注意事项见
[`cloud-sync/README.md`](cloud-sync/README.md)；云端数据口径与验证记录见
[`cloud-sync/docs/cloud-sync-notes.md`](cloud-sync/docs/cloud-sync-notes.md)。

## 原始传感器抓取（实验）

> **弃用说明**：AstroBox 插件 `integrations/astrobox-kairo-probe/` 已弃用并停止
> 维护，仅保留作为历史参考和抓包格式对照。新的客户端开发统一基于
> `crates/kairo-core`、可移植 Rust 协议核心与独立 Android 客户端
> `apps/kairo-node/`，未来其他客户端也应直接复用 Rust 层，不再扩展 AstroBox
> 插件。设备模块 `firmware/canopus-kairo-probe/` 仍可通过独立客户端使用。

云端同步之外，仓库还包含一套真机诊断工具：Canopus 模块枚举并并行读取国行
小米手环 10 Pro（`xiaomi-band-10-pro-3.101.043`）的全部 `/dev/uorb/sensor_*`
节点，经 CanopusConnect 持续发送给 AstroBox API Level 4 插件并落盘，再由
Python 工具解析。未知传感器会先按原始载荷保存，已确认布局的 PPG、加速度、
陀螺仪会解码为 CSV/JSON。

- 设备模块：`firmware/canopus-kairo-probe/`
- 本地 Canopus 工具链：`canopus/`
- AstroBox 插件：`integrations/astrobox-kairo-probe/`
- 抓包解析器：`tools/probe-py/`（`python -m kairo_probe_tools.ppg_capture`）
- 完整构建、安装与数据格式说明：[docs/guides/kairo-probe.md](docs/guides/kairo-probe.md)
- 采集节点与载荷结构参考：[docs/reference/uorb-node-catalog.md](docs/reference/uorb-node-catalog.md)
- 已编译成品与安装顺序：[release/README.md](release/README.md)

`0.1.3` 已在真机验证过原始 PPG、加速度和陀螺仪单次抓取；`0.2.1` 真机日志
确认并行抓取、gyro 攒包、开局历史积压清理、控制消息 FIFO 与后台 timer 息屏
抓取生效。`0.2.3` 确认 `/dev/uorb` 目录项不带 `sensor_` 前缀，`mag0`、
`light0`、`temp1` 可并行抓取。`0.2.4` 修正目录项过滤，恢复 `sensor_*` 自动
发现；`0.2.5` 接入 `battery_state0`、`board_temp0`、`screen_status0`、
`work_mode0`，并在 `CAPTURE_PROGRESS` 心跳中附带电量与充电状态。真机数据
确认 `battery_state0` 为 32 字节，包含电量、电池温度与电压字段，但原始
电流字段持续为 0；`0.2.6` 修正了该固件的电压单位与原始电流字段解读，
不再输出误导性的功率值。`0.3.0` 增加仅作用于
`ppgq0` 的显式采样间隔参数，配套插件 `0.2.2` 会请求 100 Hz；实际效果仍需
根据抓包时间戳做真机验证。`0.3.2` 固件把显式间隔扩展到 `ppgq0`–`ppgq3`
并支持 `topics=` 节点白名单；配套插件 `0.3.3` 增加 AstroBox 控制面板，可
开始/停止采样、选择节点、切换 P1/P2 高频并调整高低采样率，同时显示固件与
插件侧的实时帧数、背压和序号缺口等 Dashboard 数据。`0.4.0` 固件对
`battery_state0` 等状态话题做 500 ms 采样节流与载荷去重、把批量目标提高到
320 字节并修正非阻塞空读的误报；配套插件 `0.4.0` 增加 4 Hz 刷新的 PPG
实时波形、通道切换、原始/四阶 Butterworth 0.5–8 Hz 带通滤波和节点去重计数。
插件 0.4.0 已修复按节点名选择波形，并完成自动化测试与本机构建；固件 0.4.0
尚待真机采样验证。配套插件 `0.5.0` 将页面调整为极简黑白灰双栏布局，提高
控制与状态信息的密度；`0.5.1` 在带通显示模式下默认翻转波形极性。
`0.5.2` 修复峰值归一化钳位造成的平顶显示。
插件 `0.6.0` 默认同时采集 `gnss0` 与 `gnss_satellite0`，实时显示定位状态、
经纬度/海拔、速度/航向、DOP、解算/在视卫星数以及 GPS、GLONASS、北斗和
Galileo 的星座分布，适合带到户外检查搜星与首次定位。
`0.6.1` 修复手机窄屏下 GNSS 卡片和整体双栏布局横向溢出的问题，并在窄屏
自动改为单列。
固件 `0.5.0` 增加 `algo_blood_oxygen0`、`algo_blood_oxygen1` 和
`topic_data_spo20` 三个血氧算法节点的原始载荷抓取，供官方血氧检测期间做
时间对齐。
固件 `0.6.0` 与插件 `0.6.2` 增加“全节点离线探测”：重新枚举 `/dev/uorb`
的全部目录项，分批覆盖最多 128 个节点，默认抓取 120 秒；数据先写入手环
模块目录的 `probe_capture.bin`（24 MiB 上限），结束后再通过 CanopusConnect
异步回传到插件 CAP1 文件。这样可避免全部节点同时抢占 BLE 带宽，同时保留
每个节点的可打开性、读取量和原始载荷。`kairo_probe_tools.kairo_probe_report` 可汇总
探测结果；该版本尚未完成真机端到端验证。
固件 `0.7.0` 与插件 `0.7.0` 增加可选择节点的离线记录：数据按 `512 KiB`
分段写入手环模块私有目录，容量可选 `4/8/16 MiB`；每段使用 `MPR1` 压缩
封装，记录头从 `MPP1` 的 32 字节缩到 18 字节，并在同一节点连续帧之间做
XOR + 零游程压缩，帧级 CRC、分段头和尾均可校验。记录结束后插件可按
capture 导出，通过 `MRT1` 分块回传到 AstroBox，自动解压并同时保存
`offline_records/*.mpc`（压缩归档）和 `offline_records/*.bin`（可直接交给
`kairo_probe_tools.ppg_capture` 的 CAP1 文件）。写满、`NOSPACE` 或掉电尾部都在设计
中处理为截断保留，不覆盖旧记录；该版本已完成构建与自动化测试，尚待真机
端到端验证。
固件 `0.8.0` 与插件 `0.8.0` 增加“无限”离线记录时长（`duration_ms=0`），
此时只受容量上限约束；离线导出默认保存到 AstroBox 持久化的
`/data/offline_records/`，宿主不支持 `/data` 时自动退回插件安装目录，并在
首次加载时尝试迁移旧 `offline_records/`。插件新增按需开启的 HTTP 导出：
使用随机令牌路径在手机本机或局域网列出并下载 `.mpc` / `.bin`，停止导出或
重启插件后链接失效；无局域网权限时自动退回仅 `127.0.0.1`。该版本已完成
构建与自动化测试，尚待真机端到端验证。

### 官方血氧测量与采样率约束

真机对照表明，官方血氧算法很可能按默认约 25 Hz 的 `ppgq1`/`ppgq2`
采样率工作：

- 将 `ppgq1`、`ppgq2` 强制到约 100 Hz 后，官方血氧测量结果与默认采样率下
  存在差异。
- 关闭 P1/P2 高频开关、让 `ppgq1`/`ppgq2` 回到约 25 Hz 后，官方测量结果
  更接近默认状态；此时固定高频的 `ppgq0` 仍为约 99.7 Hz，不受影响。
- 因此验证官方血氧结果时应保持 P1、P2 关闭（`ppgq1`/`ppgq2` 默认约 25 Hz）；
  `ppgq0` 可以继续使用 100 Hz。修改采样率后需要重新开始采样。
- `algo_blood_oxygen` 载荷中的 `0.605` 候选值在不同官方结果下都曾出现，
  不能直接当作官方 R 或 SpO2 输出。
- 25 Hz 抓包按 `ppgq1 Ch2 / ppgq2 Ch0` 的归一化脉动比计算，官方 6–36 秒
  测量段的 R 值落在教学线性近似 `SpO₂ ≈ 110 - 25R` 的合理范围内。该换算
  依赖厂商校准曲线，不是官方算法复现。

当前证据支持采样率会改变官方算法结果，但严格确认因果仍需在相同姿势下
做 `25 Hz → 100 Hz → 25 Hz` 的 A/B/A 复测，以排除生理波动和偶发误差。

## 独立客户端

仓库内有脱离 AstroBox 的独立 Android 客户端：

- 可移植 Rust 协议核心：`crates/kairo-core/`
- 小米账号登录与设备同步模块：`crates/kairo-account/`
- Android JNI 适配层：`crates/kairo-jni/`
- Android 宿主与 NSH TSX 页面：`apps/kairo-node/`
- 架构、构建方式、已验证范围和后续客户端约定：
  [docs/guides/kairo-node.md](docs/guides/kairo-node.md)

当前版本已接通 BLE 扫描、GATT 连接/服务发现、MTU 协商、通知订阅、
L1/SAR 分包重传、小米 AuthKey 认证、AES-CTR 加密 L2、Canopus CPC2
请求和 `kairo_probe` 模块控制，并打包 `arm64-v8a`、`armeabi-v7a`、
`x86_64` 三套 ABI。界面支持小米账号登录/二次验证/设备同步，也支持手动
AuthKey；采集面板包含 uORB 节点选择、采样率与 P1/P2 高频开关、实时 PPG
波形、0.5–8 Hz 带通显示、全节点探测、手环离线记录列表/回传/删除，以及
CAP1/MPC 的 Android SAF 导出。实时流会自动追加到应用私有目录的 CAP1
文件；离线回传的 MPR1 分段、合并 MPC 与 CAP1 也会本地持久化，重启后可
继续列出并通过 SAF 导出。控制面板支持通过 `kairo_probe` 触发手环振动
（预设、时长、图案、停止）、发送本地通知卡片（标题/正文/来源/图标/伴随
振动、提醒弹窗与通知事件，并显示最近收到的打开/销毁事件）、调节亮度、
点亮屏幕、控制屏幕常亮以及查询显示/系统/设备能力。手机客户端还可与自建
中继 `services/relay/` 建立下行通道：服务端通过 HTTP 创建命令，手机轮询领取并交给
手环执行，再回传 `cmd_ack` 与执行结果；手环上报的通知事件会以 `notify.event`
事件写入中继历史记录。该能力为未来其他客户端复用 `kairo-core` 的 Rust 层
而设计。通知事件监听（`events`/`NOTIFY_EVENT`）链路已贯通固件、客户端与
中继；小米手环 10 Pro（3.101.043）已提供 V8 通知事件后端，设备能力返回
`notify_events=1`、`notify_actions=1`，支持 `open` / `action` / `destroy`
事件，其余目标尚未提供事件后端，开启 `events` 会得到不支持错误。设计备注：
开启“提醒标记”（`reminder`）时手环会直接亮屏并展示通知，该直达展示路径
不会产生 `open` 事件，用户必须从下滑通知中心点入通知才会上报 `open`。
模块面板支持查询设备/模块信息、启用/禁用/
激活/删除模块，以及通过 SAF 选择 `.canopus` 包上传、校验和安装（含 CMI2
回执与资源哈希校验、需要时提示重启手环）。支持 Canopus 开机自启（boot
persistence）：开启并重启手环后，框架会在开机时自动安装并恢复已固定的
`kairo_probe` 等模块，无需保持手机连接。

这一版按当前需求没有迁移 GNSS 和 HTTP 导出；所有导出通过 SAF 选择保存
位置。以上已完成 Rust 单元测试、NSH 类型检查与 APK 构建，但尚未完成
认证后采集、持久化和模块管理的真机端到端验证。协议逻辑集中在无平台依赖的
`kairo-core`，后续桌面端、CLI 或其他 UI 可以直接复用它。

## 许可

本仓库包含不同许可证的组件，**不能把整个仓库都当作 MIT 许可**：

- 项目自有代码（除非文件另有说明）：MIT License，见根目录 [`LICENSE`](LICENSE)。
- [`canopus/`](canopus/)：上游 [AstralSightStudios/Canopus](https://github.com/AstralSightStudios/Canopus)（commit `4d294fa86241b6308eb64d2ab41857417218c36a`）的本地修改副本，按 **AGPL-3.0-only** 分发，详见 [`canopus/LICENSE`](canopus/LICENSE)、[`canopus/MODIFICATIONS.md`](canopus/MODIFICATIONS.md) 与 [`canopus/README.md`](canopus/README.md) 中的模块豁免。分发该目录、由其构建的 CLI/Supervisor/安装器表盘时，需要遵守 AGPL-3.0-only 并提供对应源码。
- `crates/kairo-account/src/xiaomi.rs` 直接移植自 `AstroBox-NG-Module-Account`（AGPL-3.0 + 附加署名条款），因此如果对外分发包含该部分的整体作品，需要按 [`docs/guides/kairo-node.md`](docs/guides/kairo-node.md) 的“许可边界”遵守 AGPL-3.0 及其附加署名要求，不能仅按 MIT 发布。
- 小米云协议与记录解码部分改编自 [HUAYUE1024/mi-fitness-mcp-cn](https://github.com/HUAYUE1024/mi-fitness-mcp-cn)（MIT），详见 [`NOTICE`](NOTICE)。
