# 小米手环 10 Pro 原始传感器探针

> **弃用说明**：本文档描述的 AstroBox 插件
> `integrations/astrobox-kairo-probe/` 已弃用并停止维护。手机侧能力已迁移到
> 不依赖 AstroBox 的 `apps/kairo-node/` 与可移植 Rust 核心
> `crates/kairo-core/`，未来其他客户端也应复用 Rust 层。以下内容仅保留为
> 历史参考、固件协议与抓包格式说明。

> **禁止打开 `algo_osahs_mem0`、`algo_stress0`**：在小米手环 10 Pro 实测中，
> 打开睡眠呼吸暂停内存节点 `algo_osahs_mem0` 会干扰官方压力 / HRV 输出（整晚
> 无压力数据、睡眠 HRV 显示暂无数据）；打开压力算法过程节点 `algo_stress0`
> 会影响官方压力测量。这两个节点在客户端中会显示但**禁止开关**，默认预设、
> 全选和手动选择都不会启用它们；不要在真机上手动打开。

这套工具用于验证：能否在设备侧直接读取原始 uORB 传感器节点，并把原始
载荷经 CanopusConnect 送到电脑端落盘。

它不做 RR interval 提取，也不依赖小米云接口。当前只绑定了国行小米手环
10 Pro 的精确固件 `xiaomi-band-10-pro-3.101.043`，不假设全球版或其他
固件可通刷。

> 当前状态：`0.1.3` 已在国行小米手环 10 Pro `3.101.043` 真机完成端到端验证，
> 从 `/dev/uorb/sensor_ppgq0`、`sensor_accel0`、`sensor_gyro0` 抓到原始数据，
> 无 CRC 错误、无丢失或重复序号。`0.2.0` 增加了 `/dev/uorb` 自动发现、多节点
> 并行抓取和持续流式发送；`0.2.1` 增加了 gyro 攒包、开局清空历史积压、
> 控制消息 FIFO 与结构化节点摘要，并默认尝试后台 timer 息屏抓取。
> `0.2.1` 真机日志确认后台 timer 息屏抓取和 gyro 攒包生效，但 FS 目录枚举
> 退回了固定节点列表。`0.2.2` 增加 `UORB_DISCOVERY` 诊断，并在退回时直接
> 探测候选节点。`0.2.2` 真机日志确认 `/dev/uorb` 枚举实际成功（112 项），
> 但目录项不带 `sensor_` 前缀，且直接探测确认 `mag0`、`light0`、`temp1`
> 存在；该版在启动阶段停住，没有进入采集。`0.2.3` 补充完整目录清单与
> 启动/首读定位日志，确认 `mag0`、`light0`、`temp1` 可持续并行抓取。
> `0.2.4` 去掉错误的目录项过滤，恢复 `sensor_*` 节点的 FS 自动发现。
> `0.2.5` 接入 `battery_state0`、`board_temp0`、`screen_status0`、
> `work_mode0`，并在心跳里附加电量与充电状态。真机抓包确认
> `battery_state0` 的 `curr` 持续为 0，`voltage` 使用微伏单位。
> `0.2.6` 修正电压与原始电流字段的心跳输出。
> `0.3.0` 增加仅作用于 `ppgq0` 的显式采样间隔参数；配套插件 `0.2.2`
> 默认请求 100 Hz。该高频模式尚未完成真机验证，不改变未传参数时约
> 25 Hz 的默认行为。
> `0.3.2` 固件增加 `topics=` 节点白名单，`ppgq0` 到 `ppgq3` 都可以接收
> 独立的采样间隔参数。配套插件 `0.3.3` 增加 AstroBox 控制面板、节点选择、
> P1/P2 高频开关、可调高频/低频和实时 Dashboard，并改为手动开始/停止；
> `0.3.1`/`0.3.2` 修复定时刷新导致控件元素被重建、输入被中断的问题，
> `0.3.3` 修复固件返回 `ERROR` 后界面仍显示采样中的问题。
> `0.4.0` 固件对状态话题做 500 ms 轮询与载荷去重，批量目标提高到 320 字节，
> 并修正 `EAGAIN`/`ENODATA`/空读被误计为错误的问题；节点摘要和心跳增加
> `dup=<N>`。配套插件 `0.4.0` 增加 4 Hz 刷新的 PPG 实时波形，可切换
> `ppgq0`–`ppgq3`、4 个 ADC 通道和原始/0.5–8 Hz 四阶 Butterworth 带通视图。
> 插件 0.4.0 已完成自动化测试与本机构建，固件 0.4.0 尚未做真机采样验证。
> `0.5.0` 将 AstroBox 插件页面改为中性黑白灰的紧凑双栏布局，波形与节点
> 放在左侧，设备控制、实时状态和采样率放在右侧。
> `0.5.1` 在“带通 0.5–8 Hz”显示模式下默认将显示极性乘以 `-1`，并同步
> 翻转原始叠影以保持对照一致。
> `0.5.2` 改用窗口内最大绝对幅度归一化，不再把高幅峰值钳到图表上下边界。
> 插件 `0.6.0` 默认采集 `gnss0` 与 `gnss_satellite0`，增加实时 GNSS 面板，
> 显示 fix 状态、经纬度/海拔、速度/航向、DOP、解算/在视卫星数以及各星座
> 在视数量；无 fix 时仍可看到正在搜索的星座。
> `0.6.1` 修复手机窄屏横向溢出：主工作区、顶部栏、波形控制和节点列表会
> 随宽度自动重排，GNSS 指标与星座统计改为更适合窄屏的双列结构。
> 固件 `0.5.0` 将 `algo_blood_oxygen0`、`algo_blood_oxygen1` 和
> `topic_data_spo20` 加入辅助节点白名单，用来在官方血氧检测期间同步抓取
> 原始 uORB 载荷；结构体尚未解析。
> 固件 `0.6.0` 增加“全节点离线探测”：重新枚举 `/dev/uorb` 的全部目录项，
> 每批并行打开 8 个节点并轮转覆盖最多 128 个节点，默认持续 120 秒；
> 帧先写入模块工作目录的 `probe_capture.bin`（上限 24 MiB），抓取结束后
> 再经 CanopusConnect 异步回放。配套插件 `0.6.2` 增加“全节点探测”按钮，
> 显示探测与回传进度，并把回放的 `MPP1` 帧继续写入原有 CAP1 抓包文件。
> 该版本已完成构建和静态检查，尚待真机端到端验证。
> 固件与插件 `0.7.0` 增加可选择节点的离线记录：最多按 `4/8/16 MiB`
> 容量和 `5/15/30/60 min` 时长记录，固件以 `512 KiB` 为上限循环分段，
> 每段用 `MPR1` 做帧级压缩与 CRC32 校验，空分段自动删除且不覆盖旧记录。
> 插件通过 `MRT1` 分块取回数据，在插件目录的 `offline_records/` 同时写出
> 可再次解析的压缩分段串接文件 `.mpc` 和解压后的标准 `CAP1` 文件 `.bin`。
> 该版本已完成构建与自动化测试，尚待真机端到端验证。
> 固件与插件 `0.8.0` 增加离线记录“无限”时长：时长选择 `0` 时只保留容量
> 上限，不因时间自动停止。插件启用 `storage_dirs` 后将离线导出迁到
> `/data/offline_records/`，不支持 `/data` 的宿主自动退回插件安装目录，
> 并尝试迁移旧目录文件。插件还新增按需开启的 HTTP 导出：随机令牌路径只
> 列出和下载 `.mpc` / `.bin`，支持手机本机与局域网浏览器下载，停止或重载
> 插件后链接失效。该版本已完成构建与自动化测试，尚待真机端到端验证。
> 固件 `0.9.8` 将非 `sensor_` 状态节点的轮询间隔从 `500 ms` 降为 `50 ms`，
> 以降低心率、压力、血氧、活力等实时节点的上报延迟；节点级去重逻辑不变，
> 载荷不变时不会增加 BLE 发包。

## 数据链路

```text
手环 uORB 传感器节点
  -> 实时抓取：Canopus 模块 kairo_probe
  -> CanopusConnect
  -> AstroBox API Level 4 插件 kairo-probe
  -> 插件目录中的 CAP1 抓包文件
  -> kairo_probe_tools.ppg_capture 解析/导出

手环 /dev/uorb 全部目录项
  -> Canopus 模块 kairo_probe 全节点探测
  -> 手环模块目录 probe_capture.bin（MPP1，24 MiB 上限）
  -> CanopusConnect 异步回放
  -> AstroBox 插件写入同一个 CAP1 抓包流水

手环 uORB 可配置节点
  -> Canopus 模块 kairo_probe 离线记录
  -> 手环模块目录 rec_<capture_id>_<segment>.mpr（MPR1，XOR + 零游程）
  -> CanopusConnect 按 capture 回放（MRT1 分块）
  -> AstroBox 插件校验并解压
  -> /data/offline_records/ppg_offline_<capture_id>_<unix_ms>.mpc（压缩串接）
     和同名 .bin（标准 CAP1，交给 kairo_probe_tools.ppg_capture）
  -> 按需 HTTP 导出（随机令牌 URL，浏览器下载到手机或电脑）
```

相关文件：

- 设备模块：`firmware/canopus-kairo-probe/`
- 接收插件：`integrations/astrobox-kairo-probe/`
- 抓包解析器：`tools/probe-py/`（模块 `kairo_probe_tools.ppg_capture`）
- 解析器测试：`tools/probe-py/tests/test_ppg_capture.py`
- 全节点探测汇总：`kairo_probe_tools.kairo_probe_report`
- 探测汇总测试：`tools/probe-py/tests/test_kairo_probe_report.py`
- 离线分段解码/解包：`kairo_probe_tools.offline_records`
- 离线格式测试：`tools/probe-py/tests/test_offline_records.py`

`offline_records` 当前只兼容 MPR1 的 codec 与虚拟 `flags` 字节并重建 MPP1，
尚未实现睡眠虚拟节点的业务解析。完整实时时间线和最终快照解析位于
`crates/kairo-core/src/sleep.rs`，协议见
[canopus-sleep-topics.md](../reference/canopus-sleep-topics.md)。

## 当前抓取范围

`0.2.3` 在开始抓取时通过 Canopus FS 服务枚举 `/dev/uorb`，对目录项做
`sensor_` 前缀归一化，并把匹配传感器前缀的裸名字映射为
`/dev/uorb/sensor_<name>`，然后**并行**打开；旧版 `0.1.3` 才是按顺序逐个抓取。
已知节点保留固定 `topic_id`：

| topic | 节点 | topic_id |
|---|---|---:|
| `ppgd0` | `/dev/uorb/sensor_ppgd0` | 1 |
| `ppgd` | `/dev/uorb/sensor_ppgd` | 2 |
| `ppgq0` | `/dev/uorb/sensor_ppgq0` | 3（存在，4 通道原始 PPG） |
| `ppgq` | `/dev/uorb/sensor_ppgq` | 4 |
| `accel0` | `/dev/uorb/sensor_accel0` | 7（存在） |
| `gyro0` | `/dev/uorb/sensor_gyro0` | 8（存在） |

除固定节点外，`/dev/uorb` 下的 `sensor_*` 与不带 `sensor_` 前缀的算法 /
状态节点都会被加入采集列表；动态节点从 `16` 起依次分配 `topic_id`（上限
`112` 个物理节点，避免与全节点探测的 `128+` 编号冲突）。模块通过
`UORB_NODES count=<N> entries=<id>:<name>,...` 文本消息告诉手机端完整列表；
内容过长时会拆成多条，旧版 `UORB_NODE id=<id> name=<name> path=<path>` 仍可
被解析器兼容读取。随后发送 `UORB_LIST source=fs count=<N>`。

物理节点发现完成后，固件追加两个 Canopus 睡眠虚拟节点，总列表上限为 114 项：

| 虚拟节点名 | `topic_id` | MPP1 `flags` | 语义 |
|---|---:|---:|---|
| `canopus_sleep_stage0` | `0xF0` | `0x80` | 暂定实时 30 秒阶段观察，可被后续记录修订 |
| `canopus_sleep_summary0` | `0xF1` | `0x80` | 固件最终分期快照，完整提交后生效 |

虚拟节点不出现在 `/dev/uorb`，但同样出现在 `UORB_NODES` / `UORB_LIST` 中，可被
`select_mask` 或 `topics=` 选择，并共用订阅、批处理、发送、离线录制和回放链路。
MPP1 的 `flags` 区分两套编号空间，原生节点使用 0，虚拟节点使用 `0x80`。
手机端「日常」预设默认包含这两个虚拟节点；只有安装并启用包含该实现的
`kairo_probe 0.9.51+` 模块后，它们才会出现在设备的节点发现结果中。

`0.6.1` 起普通采集也会列出全部 uORB 节点，因此面板可直接选择心率、压力、
血氧、活力三环、计步、佩戴检测等算法节点；用途尚未确认的节点只显示名称。
常用辅助节点包括：

| topic | 节点路径 |
|---|---|
| `battery_state0` | `/dev/uorb/battery_state0` |
| `board_temp0` | `/dev/uorb/board_temp0` |
| `screen_status0` | `/dev/uorb/screen_status0` |
| `work_mode0` | `/dev/uorb/work_mode0` |
| `algo_blood_oxygen0` | `/dev/uorb/algo_blood_oxygen0` |
| `algo_blood_oxygen1` | `/dev/uorb/algo_blood_oxygen1` |
| `topic_data_spo20` | `/dev/uorb/topic_data_spo20` |
| `algo_heartrate0..6` | `/dev/uorb/algo_heartrate0..6` |
| `topic_data_hr0` | `/dev/uorb/topic_data_hr0` |
| `topic_data_stress0` | `/dev/uorb/topic_data_stress0` |
| `topic_data_vigor0` | `/dev/uorb/topic_data_vigor0` |
| `algo_pedometer0` | `/dev/uorb/algo_pedometer0` |
| `algo_wrist_tilt0` | `/dev/uorb/algo_wrist_tilt0` |
| `algo_off_body0` | `/dev/uorb/algo_off_body0` |

手机端开始采集时通过 `select_mask=<64 位十六进制>` 传递节点位图，避免全选
时 `topics=<name,...>` 超过 CanopusConnect 单条消息长度；旧版 `topics=` 仍
兼容。

> **注意**：`algo_osahs_mem0`、`algo_stress0` 虽会出现在枚举列表中，但属于
> 禁用节点，普通采集和客户端预设均不会打开它们（原因见文首警告）。全节点探测
> 属于显式调试操作，会按固件逻辑尝试打开全部枚举节点，请勿在需要正常压力 /
> HRV 记录的日常使用。

这些节点仍按原始载荷传输。`battery_state0` 为 32 字节，字段依次为
`timestamp/state/online/level/temp/curr/voltage`。国行 `3.101.043` 真机样本
中 `curr` 持续为 0，`voltage=3861200` 对应 `3861.2 mV`，因此当前无法从该
节点获得可靠的整机电流或功耗；解析器输出 `current_raw` 与 `voltage_uv`，
不做单位猜测。`board_temp0`、`screen_status0`、`work_mode0` 在已测会话中
可以打开但没有产出帧。三个血氧算法节点在历史目录枚举中出现过，但此前因
不是 `sensor_*` 前缀而未被打开；`0.5.0` 只负责采集其原始载荷和实际到达
帧数，不预设字段含义。`ppgq0.current` 是 PPG LED 电流，不能用它代表整机
放电电流。

如果无法完整枚举 `/dev/uorb`，模块会退回到 6 个固定已知节点并发送
`UORB_LIST source=fallback count=<N>`。这时不能根据“没有看到某节点”断定
传感器不存在。若节点已在列表中但 `open()` 失败，会记录 `CAPTURE_ERROR` 并
继续其他节点。

`0.2.3` 会通过分片的 `UORB_DIR names=<name>,...` 发送 `/dev/uorb` 的完整
目录项，随后以 `UORB_DIR_DONE count=<N>` 结束。解析器会把目录项合并到
`uorb_discovery.directory_entries`，便于核对是否有传感器名字没有匹配到
固定前缀。

`0.2.2` 起会在枚举前发送一条诊断摘要：

```text
UORB_DISCOVERY fs_v=<N> fs=<0|1> ops=<0|1> uorb_open=<0|1> entries=<N> sensor=<N> rrc=<N> dev_open=<0|1> dev_entries=<N> first=<name> probed=<N> found=<N> fallback=<0|1>
```

`fs_v`、`fs`、`ops` 可区分 FS 服务缺失、版本过旧和目录接口空缺；
`uorb_open`、`entries`、`sensor`、`rrc` 描述 `/dev/uorb` 的枚举结果，
`dev_open`、`dev_entries` 用于判断 `/dev` 的目录读取是否正常。退回
`fallback` 时，模块会直接尝试打开磁力计、环境光、距离、佩戴、霍尔和温度
候选节点；能打开的节点会出现在 `UORB_NODES` 中，`probed` / `found` 记录
探测次数与成功数。

启动阶段会按顺序发送定位标记：`CAPTURE_TIMER`、`CAPTURE_OPENING`、
`CAPTURE_OPENED`，每个节点第一次读取前还会发送 `CAPTURE_READ topic=...`。
这些标记用于区分是 timer 启动、节点打开还是首个传感器读取卡住了；控制消息
会在关键阶段主动刷新队列，避免 `UORB_LIST` 等文本滞留在发送队列里。

### 候选传感器确认

解析器会根据实际枚举结果生成 `uorb_discovery.candidates`，重点归类以下候选：

| 类别 | 候选节点 | `parsed.json` 键 |
|---|---|---|
| 磁力计 | `sensor_mag0`、`sensor_mag` | `magnetometer` |
| 环境光 | `sensor_light0`、`sensor_als0` | `ambient_light` |
| 距离 | `sensor_prox0` | `proximity` |
| 佩戴检测 | `sensor_offbody` | `offbody` |
| 霍尔 | `sensor_hall` | `hall` |
| 温度 | `sensor_temp*` | `temperature` |

状态含义：

- `present`：在本次节点列表中实际发现；
- `not_listed`：`/dev/uorb` 完整枚举成功且解析条数匹配，但没有该节点；
- `unknown`：枚举来源是 `fallback`、旧日志没有枚举来源，或消息分片不完整。

`not_listed` 只表示本次驱动没有注册对应 uORB 节点，不能单独证明芯片没有焊接。
所有发现的未知节点仍会保存原始载荷，不会凭空猜测结构体或温度缩放倍率。

### 全节点离线探测

实时抓取受 BLE 带宽限制，不适合一次把全部节点的高频数据同时送回手机。
`0.6.0` 因而增加一条“先本地落盘、后回放”的探测路径，适合快速确认固件还
注册了哪些可读节点：

1. 插件发送 `PROBE_ALL duration_ms=120000 capture_id=<capture_id> wake=0`。
   固件默认探测 `120000 ms`，可传 `10000`–`300000 ms`。
2. 固件重新枚举 `/dev/uorb`，不按 `sensor_` 前缀过滤，最多记录 128 个目录项。
   每批并行打开 8 个节点，按批次轮转；约 119 项时共 15 批，默认每节点约
   8 秒。每批打开后会先排空节点已有数据，再继续读取实时数据。
3. 所有读到的帧都按 `MPP1` 格式顺序写入模块工作目录的
   `probe_capture.bin`，文件上限 24 MiB。写满时固件停止继续抓取，保留已有
   内容并进入回放。
4. 抓取结束或收到 `STOP` 后，固件依次发送 `PROBE_CAPTURE_DONE`、
   `PROBE_NODES`（topic_id `128+` 到目录项名的映射）和每个节点的
   `PROBE_RESULT`（`open_rc`、`reads`、`bytes`、`stale`、`errors`），随后
   异步读取本地文件，把保存的 `MPP1` 帧逐帧交回插件。
5. 插件把回放帧写入与实时抓取相同的 CAP1 文件；回放完成后可继续用
   `kairo_probe_tools.ppg_capture` 检查，或用 `kairo_probe_tools.kairo_probe_report` 只看节点
   探测结果。

`PROBE_RESULT` 中 `open_rc >= 0` 表示 `open()` 成功，`reads > 0` 且
`bytes > 0` 表示读过实时数据，`stale` 表示打开后首次排空的历史积压字节数。
`data` 汇总同时计入实时和积压数据。如果节点能打开但 `reads=0`，应先检查
`errors` 与后续实际帧，不要把“可打开”误认为“有有效采样”。

探测期间保持手环与 AstroBox 连接，可正常走动和活动。`wake=0` 会优先使用
后台 timer；若日志显示 `bg<0`、`wake=1`，说明宿主回退到屏幕唤醒锁，此时
需要保持亮屏。`STOP` 会提前结束探测并回放已有部分；回放阶段收到 `STOP`
则终止回放。

探测结果汇总：

```bash
uv run --project tools/probe-py python -m kairo_probe_tools.kairo_probe_report \
  /path/to/ppg_capture_<unix_ms>.bin \
  --csv /path/to/probe_nodes.csv
```

该脚本输出每个节点的 `readable`、`live`、`data`、读取次数、实时/积压字节数
和错误数，也可加 `--json`。

### 离线记录与压缩导出

离线记录先把手环端选中的节点写入模块私有目录，不占用蓝牙链路，适合持续
采集和带宽不足时使用。插件中的“离线记录”卡片提供：

- 时长选项：`无限 / 5 / 15 / 30 / 60 min`；
- 容量选项：`4/8/16 MiB`；
- “开始离线记录”“刷新列表”；
- 按 `capture_id` 汇总的手环内记录，最近显示 8 条，可逐条“导出”或“删除”。

开始记录时插件发送：

```text
RECORD_START duration_ms=<毫秒> max_bytes=<字节> segment_bytes=524288 capture_id=<id> wake=0
```

固件按当前节点选择和 PPG 采样率配置建立一次新的 capture；默认时长为
`30 min`，有限时长接受 `10 s`–`24 h`，`duration_ms=0` 表示无限时长，此时
只在容量上限、`STOP` 或存储错误时停止。容量接受 `64 KiB`–`16 MiB`，分段
上限接受 `64 KiB`–`1 MiB`。每个分段独立包含 32 字节 `MPR1` 头、若干变长记录和
16 字节 `MPE1` 尾；同 topic 的上一帧仅作为 XOR 参考，连续同长度载荷做
XOR 后使用零游程编码，只有压缩后更短才采用压缩编码。写入采用 1440 字节
缓冲，周期性 flush/fsync；分段完成后写尾并 fsync，空分段自动删除。

容量统计包含写缓冲中尚未落盘的数据。达到容量、遇到 `NOSPACE` 或 IO 错误时
固件停止并保留完整前缀，不覆盖已有 `rec_*` 文件。掉电或尾部截断没有有效
`MPE1` 尾时，插件与 Python 工具都按记录 CRC 保留可验证的完整帧。

查询、回传与清理：

```text
RECORD_LIST
RECORD_REPLAY capture_id=<id>
RECORD_REPLAY file=rec_<capture_id>_<segment>.mpr
RECORD_DELETE capture_id=<id>
RECORD_DELETE file=rec_<capture_id>_<segment>.mpr
```

`RECORD_LIST` 会逐条返回 `RECORD_ITEM capture_id=<id> segment=<n> bytes=<n>
records=<n> complete=<0|1> file=...`。`RECORD_REPLAY` 先发送
`RECORD_REPLAY_START`，再按 `MRT1` 分块发送每段（32 字节传输头 + 最多
448 字节数据）；插件逐块核对 CRC、按 offset 拼回完整 `MPR1` 分段，再把
该段追加到同一 capture 的 `.mpc` 与 `.bin`。导出始终在手机上生成新文件；
删除只作用于手环内的 `rec_*` 分段。

导出完成后，两个文件位于持久化目录：

```text
/data/offline_records/ppg_offline_<capture_id>_<unix_ms>.mpc
/data/offline_records/ppg_offline_<capture_id>_<unix_ms>.bin
```

插件 manifest 启用 `storage_dirs: true`。支持该能力的 AstroBox 会挂载
`/data` 与 `/cache`；不支持 `/data` 的宿主会自动使用原来的
`./offline_records/`，避免离线导出直接失效。加载插件时若 `/data` 可用，会
把旧目录中有效的 `.mpc` / `.bin` 复制到 `/data/offline_records/`，复制成功后
再删除旧文件。

`.mpc` 是一个 capture 的多个 `MPR1` 分段顺序串接，保留压缩数据、帧时间差
和 CRC，便于归档；`.bin` 是解压重组的 `MPP1` 帧再包成 `CAP1` 日志，并在
开头补写 `UORB_NODES` / `UORB_LIST` 目录记录，可直接交给
`kairo_probe_tools.ppg_capture`。可独立检查或解包：

```bash
uv run --project tools/probe-py python -m kairo_probe_tools.offline_records inspect <capture.mpc>
uv run --project tools/probe-py python -m kairo_probe_tools.offline_records extract <capture.mpc> --output <out.bin>
```

### HTTP 下载导出

插件中的“HTTP 导出”卡片默认关闭，点击“开启 HTTP 导出”后才会启动服务器：

- 使用随机 128 位令牌作为 URL 前缀，错误令牌和未列出的文件都返回 `404`；
- 首页只列出当前离线目录中的 `ppg_offline_*.mpc` 和 `ppg_offline_*.bin`；
- 文件以 `application/octet-stream` 和 `Content-Disposition: attachment`
  返回，单文件上限 `128 MiB`；
- 优先申请 `http-server.lan` 权限并绑定所有网卡；权限不足或绑定失败时自动
  退回 `127.0.0.1`，只允许手机本机浏览器访问；
- 页面显示手机本机 URL；局域网 URL 使用宿主返回的地址，若宿主要求通配地址
  则显示 `<手机局域网IP>` 占位，使用时替换为手机当前 Wi-Fi IP；
- 停止 HTTP 导出、插件热重载或卸载后会释放端口，旧链接立即失效。

接口路径只有：

```text
GET  /<token>/
GET  /<token>/files/<name>
HEAD /<token>/
HEAD /<token>/files/<name>
```

浏览器打开令牌首页后点击文件即可下载。该路径不提供任意文件浏览，也不会
把文件写入手机公开存储；如果要直接保存到手机 Downloads，使用手机浏览器
打开本机 URL 并按浏览器正常下载流程保存，或把局域网 URL 复制到电脑浏览器。

### 攒包、开局清空与流控

- 打开节点并完成历史积压清理后，才发送 `CAPTURE_STARTED` 和正式数据。
- 清理阶段对每个节点最多执行 `64` 次非阻塞读，丢弃旧帧并把丢弃字节数写入
  `stale=`；为避免未知候选节点阻塞启动，`0.2.3` 只清理固定已知节点，
  动态发现的候选节点从实时数据开始读取。
- `ppgq0` 和 `accel0` 保持单帧发送；其他节点按目标 `320` 字节或 `300 ms`
  超时攒包。`gyro0` 每条 24 字节，约 9 个样本一帧。
- 控制文本使用 24 槽 FIFO 发送队列，`BUSY` 时保留并在后续轮询重发；
  节点列表先汇总为结构化 `UORB_NODES` / `UORB_LIST`，减少开局文本消息丢失。
- 所有非 `sensor_` 状态节点（如 `battery_state0`、`board_temp0`、
  `screen_status0`、`work_mode0`，以及心率、压力、血氧、活力、计步等算法/
  数据节点）改为每 `50 ms` 读取一次，并对完全相同（长度和双哈希一致）的
  载荷去重，只发送第一次和内容变化后的帧；`CAPTURE_PROGRESS` /
  `CAPTURE_PLAN_DONE` / 节点摘要中的 `dup=<N>` 记录被去重的读取次数。
  状态节点在 `10 ms` 主定时器下每 `50 ms` 多执行几次非阻塞读取即可，载荷
  不变时不会占用 BLE 发包配额。
- `canopus_fw_read` 返回 `-1` 的空读现在与 `EAGAIN(-11)`、`ENODATA(-61)` 一样
  只计入 `empty`，不再污染 `errors`，并保留 `last_rc=-1` 便于诊断。

模块以 `10 ms` 间隔轮询所有已打开节点，每次最多读取 448 字节原始载荷，并用
一个挂起帧处理 CanopusConnect 的 `BUSY` 背压。`10 ms` 是轮询间隔，不等于
传感器实际输出频率。未显式传入 `ppgq0_interval_us` 时，模块不调用
`SNIOC_SET_INTERVAL`，依赖节点默认配置（实测约 25 Hz）。

### 采样间隔与节点选择

`START_STREAM` 可以带 `ppgq0_interval_us`、`ppgq1_interval_us`、
`ppgq2_interval_us`、`ppgq3_interval_us`。模块打开节点后，对显式传入的
参数调用一次 `SNIOC_SET_INTERVAL`（`0x0A81`）。当前版本使用国行
`3.101.043` 的精确 ioctl 入口；该固件的 NuttX 接口以整数微秒传参，不是
指针。

`START_STREAM` 还支持 `topics=ppgq0,ppgq1,...` 节点白名单。模块仍会在开始
前完整枚举 `/dev/uorb`，但只打开白名单中实际存在的节点。不传 `topics=` 时
保持旧行为，打开全部已发现节点。`START_ALL` 和单节点 `START topic=...`
也保持兼容。

间隔允许范围为 `1000` 到 `1000000` 微秒。`10000` 对应请求 100 Hz；
超过范围返回 `ERROR code=bad_interval`。模块会在抓取日志中写入：

```text
PPG_INTERVAL topic=ppgq0 requested_us=10000 rc=0
```

`rc=0` 只表示 ioctl 接受请求，不等于实际已经达到目标采样率。必须根据
对应节点样本的 `timestamp` 间隔核对；若中位间隔约为 `10 ms`，才说明该次
会话实际达到约 100 Hz。`rc=not_open` 表示本轮没有打开对应 PPG 节点，负值
表示 ioctl 调用失败。高频模式可能改变 AFE 工作模式、功耗和连接稳定性，
建议先做短时抓取。

`START_STREAM` 默认使用 `wake=0`：模块请求 `TIME v2` 后台 timer，使采集在
熄屏后继续运行，不主动申请 `CANOPUS_WAKELOCK_SCREEN`。如果宿主或目标设备
不支持后台 timer，模块会自动回退到屏幕唤醒锁，并在日志中给出 `bg<0`、
`wake=1`。若想恢复默认采样间隔，去掉 `ppgq0_interval_us=...` 即可。
收到 `STOP`、监听断开或模块卸载时会释放唤醒锁。
Canopus 模块不会开机持久化，设备每次重启后都需要重新激活 Canopus 管理器。

### 抓取命令

插件 `0.4.0` 不再在连接后自动开始抓取。设备连接后只发送 `PING` 和 `LIST`
获取状态与节点列表；用户在插件页点击“开始采样”后才发送：

```text
START_STREAM duration_ms=10000 capture_id=<capture_id> wake=0 topics=ppgq0,ppgq1,accel0 ppgq0_interval_us=10000 ppgq1_interval_us=40000
```

模块会持续并行抓取直到 `STOP` 或连接断开，并每隔 `duration_ms` 发送
`CAPTURE_PROGRESS` 心跳。`0.2.6` 的心跳额外包含 `battery=<0..100|unknown>`
和 `charging=<0|1|负错误码>`。收到有效的 `battery_state0` 样本后还会附带
`battery_current_raw`、`battery_voltage_mv`、`battery_temp_c_x10` 与
`battery_age_ms`；没有样本时输出 `battery_current_raw=unknown`。
`battery_current_raw=0` 表示固件上报的 `curr` 字段没有有效电流值。
旧命令默认仍可工作；显式传 `wake=1` 会强制持有屏幕唤醒锁。需要兼容旧行为
时仍可发送：

```text
START_ALL duration_ms=10000 capture_id=<capture_id>
START_ALL duration_ms=10000 continuous=1 capture_id=<capture_id>
START topic=ppgq0 duration_ms=10000 capture_id=<capture_id>
LIST
PING
STOP
```

`PING` 现在额外返回 `selected=<N>`，表示当前固件保留的节点选择数量。
`STOP` 会释放节点、timer 和唤醒锁；固件停止完成后发送
`CAPTURE_PLAN_DONE reason=stopped`。

### `sensor_ppgq` 原始记录布局

`/dev/uorb/sensor_ppgq0` 每次返回 9 或 10 条 `struct sensor_ppgq`，因此帧载荷
长度分别为 360 或 400 字节。结构体字段总计 36 字节，因 `uint64_t` 的 8 字节
对齐，实际记录占 40 字节：

| 偏移 | 大小 | 字段 | 说明 |
|---:|---:|---|---|
| 0 | 8 | `timestamp` | 设备单调时间，微秒 |
| 8 | 16 | `ppg[4]` | 4 个通道的原始 ADC counts |
| 24 | 4 | `current` | LED 电流，单位 µA |
| 28 | 8 | `gain[4]` | 4 个通道的增益原始值 |
| 36 | 4 | padding | 8 字节对齐填充，实测为 0 |

真机样例中 `current=31372`，`gain=[100, 75, 75, 100]`，四通道 PPG 的
ADC 值约为 `1.34e7` 到 `1.48e7`。这批数据约为 25 Hz，219 条连续样本覆盖约
8.4 秒；解析时应按 40 字节步长读取，不能按结构体字段和 36 字节步长读取。

## 构建

### 1. 构建 `.canopus` 模块

仓库已在 `canopus/` 内置 Canopus SDK、target 包、CLI 源码、release 版
`canopus` 与环境脚本；`ld.lld`/`llvm-ar` 位于 `toolchains/llvm/bin/`；C 编译器使用系统 Xcode
Command Line Tools 的 `/usr/bin/clang`。

```bash
. canopus/env.sh
canopus doctor

# 或直接执行项目内的构建脚本
firmware/canopus-kairo-probe/build.sh
```

预期产物：

```text
firmware/canopus-kairo-probe/dist/kairo_probe-0.8.1.canopus
```

当前目标矩阵只允许 `xiaomi-band-10-pro-3.101.043`。不要在固件版本不匹配的
设备上强行安装。

### 2. 构建 AstroBox `.abp` 插件

需要 Rust 的 `wasm32-wasip2` target：

```bash
rustup target add wasm32-wasip2
cd integrations/astrobox-kairo-probe
./build.sh
```

预期产物：

```text
integrations/astrobox-kairo-probe/dist/plugin.wasm
integrations/astrobox-kairo-probe/dist/manifest.json
integrations/astrobox-kairo-probe/dist/kairo-probe-0.8.0.abp
```

插件声明 `api_level: 4`、`wasi_version: 3`，最低需要 AstroBox `2.2.0`；
`http-server` 在 AstroBox `2.2.6` 已可用；`storage_dirs` 的 `/data` 挂载需
要包含后续持久化存储支持的宿主，旧宿主会自动退回安装目录。组件使用
`wasm32-wasip2` 构建，由 Level 4 宿主同时提供 WASI p2 兼容接口。

## 安装与激活

### 1. 安装 Canopus 管理器

在 AstroBox 的资源页搜索并安装“Canopus模块管理器”。安装完成后手环上会
多一个激活表盘，打开该表盘点击 `Run`，确认管理器已激活。

### 2. 安装并启用 `kairo_probe` 模块

1. 保持手环与 AstroBox 连接。
2. 在 AstroBox 设备页进入“模块”资源页，点右上角 `+`，选择
   `kairo_probe-0.8.1.canopus`。
3. 打开手环上的 Canopus 管理器，进入“模块”页，点 `kairo_probe`。
4. 点击“启用”并确认。
5. 重启手环，重新切到 Canopus 激活表盘并点击 `Run`，让已启用模块随
   管理器一起加载。

管理器每次重启后都要重新 `Run`；仅启用模块而不重新激活管理器不会加载模块。

### 3. 安装并启用 AstroBox 插件

1. 打开 AstroBox 的插件页，点右上角 `+`，选择
   `kairo-probe-0.8.0.abp`。
2. 按提示重启 AstroBox。
3. 允许以下权限：
   - `device`
   - `canopusconnect.send`
   - `canopusconnect.listen`
   - `http-server`
   - `http-server.lan`
4. 在插件列表中启用 `kairo-probe`。

### 4. 使用插件控制面板

打开 `kairo-probe` 后，页面使用明确的深色背景和高对比文字，提供：

- 开始 / 停止采样；
- 全节点离线探测与回传进度；
- 离线记录：配置时长（含“无限”）与容量、开始记录、刷新手环列表、按 capture
  导出或删除；
- HTTP 导出：按需开启/停止临时下载服务，显示手机本机和局域网下载 URL；
- 按 `/dev/uorb` 实际发现结果选择采集节点；
- P1（`ppgq1`）和 P2（`ppgq2`）的高频采样开关；
- 可编辑的高频、低频采样率；
- 运行中修改设置后的“应用设置并重启”；
- PPG 实时波形（最多 8 秒窗口），可在 `ppgq0`–`ppgq3` 与 Ch0–Ch3 之间切换，
  并选择“原始 ADC”或“带通 0.5–8 Hz”；
- GNSS 实时面板：默认选中 `gnss0` 与 `gnss_satellite0`，显示 2D/3D fix、
  经纬度、海拔、速度/航向、DOP、解算/在视卫星数，以及 GPS、GLONASS、北斗、
  Galileo 各自在视数量；
- 设备、capture ID、固件帧数/载荷量、插件实时收帧/收包、背压、丢帧、
  固件去重次数、序号缺口、电量、最近节点和日志文件等 Dashboard 状态。

Q0 固定使用高频；P1/P2 根据开关在高频和低频之间切换；Q3 保留节点驱动
默认低频。插件每次开始采样都会生成新的 `capture_id`，固件从白名单中打开
节点并应用对应间隔。

## 抓取

抓取条件：

- 手环已经与 AstroBox 连接；
- Canopus 管理器已经通过激活表盘 `Run`，且 `kairo_probe` 已加载；
- 尽量关闭小米运动健康，避免另一个蓝牙连接抢占设备；
- 启动抓取需要唤醒手环；开始后默认允许熄屏，抓取期间不要断开连接。

插件加载或设备重新连接后，会自动完成以下动作：

1. 监听 Canopus 模块 `kairo_probe`；
2. 发送 `PING` 和 `LIST`，获取当前采样状态与节点清单；
3. 把手环发回的所有文本和二进制消息继续写入抓包文件；
4. 每 250 ms 刷新 Dashboard 与波形状态，但不会自动启动采样。

在插件页点击“开始采样”后发送一次 `START_STREAM`，之后由模块持续发送数据
直到点击“停止采样”、断开、禁用插件或手环结束抓取。运行中修改节点、采样率
或 P1/P2 开关时，点击“应用设置并重启”即可停止旧 capture 并用新配置重新开始。
模块本身无需重新安装；设备重启后要先重新 `Run` Canopus 管理器。

日志文件达到 `64 MiB` 时插件会自动轮转，并更新 `latest_capture.txt` 指向新文件。
连续抓取期间请连接充电器并留意手环温度。

### 批量探测全部节点

1. 确认 Canopus 管理器已 `Run`，设备连接正常；
2. 在插件页点击“全节点探测”；
3. 页面显示“全节点探测中”时，可正常走动、活动手环，持续约 2 分钟；
4. 抓取结束后状态变为“回传探测数据”，保持连接直到回到“空闲”；
5. 回放内容已写入本次 CAP1 文件，可用 `kairo_probe_tools.kairo_probe_report` 查看；
6. 若中途点击“停止探测”，固件会提前结束探测并回传已经保存的部分。

### 熄屏验证

1. 启动抓取后查看 `CAPTURE_PLAN`，确认 `wake=0` 且 `bg=0`；
2. 等待手环自动熄屏或手动熄屏，至少保持 60 秒；
3. 用解析器 `inspect` 最新抓包，确认 `CAPTURE_PROGRESS` 的 `bytes` / `frames`
   在熄屏后继续增长，且没有 `CAPTURE_PLAN_DONE reason=disconnected`。

若 `bg` 为负值且 `wake=1`，说明当前宿主不支持后台 timer，模块已自动回退到
屏幕唤醒锁；此时仍可抓取，但会阻止熄屏并增加耗电。

## 输出文件

实时抓包和状态文件仍写入 WASI 当前目录 `.`，即 AstroBox 插件安装目录下
名为 `kairo-probe` 的文件夹。离线导出从 `0.8.0` 起优先使用持久化
目录 `/data/offline_records/`；宿主不支持 `/data` 时退回安装目录下的
`offline_records/`。通常包含：

| 文件 | 说明 |
|---|---|
| `latest_capture.txt` | 本次加载使用的抓包文件名 |
| `last_status.txt` | 最近一条模块文本消息或插件错误状态 |
| `ppg_capture_<unix_ms>.bin` | `CAP1` 抓包流，超过 64 MiB 后轮转 |
| `/data/offline_records/ppg_offline_<capture_id>_<unix_ms>.mpc` | 按 capture 串接的 `MPR1` 压缩分段，保留原始压缩与校验信息 |
| `/data/offline_records/ppg_offline_<capture_id>_<unix_ms>.bin` | 解压并重建的 `CAP1` 抓包，可直接解析 |

AstroBox 2.2.6 不会额外挂载 `/data`，在该版本上仍会退回安装目录；更新或
移除插件会替换/删除安装目录。支持 `storage_dirs` 的新版 AstroBox 在插件
更新时保留 `/data`，卸载时选择“保留持久化数据”也会保留。HTTP 导出只提供
临时下载，不会把文件直接写入手机 Downloads。

`last_status.txt` 可能出现的状态包括：

- `PLUGIN_LOADED ...`：插件加载完成；
- `PLUGIN_COMMAND_SENT ...`：已把控制命令发给模块；
- `PLUGIN_ERROR stage=listen ...`：尚未成功监听模块；
- `PLUGIN_ERROR stage=send ...`：监听成功但命令发送失败；
- `READY module=kairo_probe ...`：模块被激活；
- `UORB_DISCOVERY ...`：FS 目录枚举与候选节点探测诊断；
- `UORB_DIR names=...` / `UORB_DIR_DONE count=...`：`/dev/uorb` 目录项清单；
- `UORB_NODES count=... entries=id:name,...`：完整节点列表，可能分多条发送；
- `UORB_LIST source=fs|fallback count=...`：目录枚举是否完整；
- `PROBE_STARTED ...`：开始全节点本地探测及其批次/时长；
- `PROBE_PROGRESS ...`：本轮已完成节点数、可打开数、有数据节点数和本地字节数；
- `PROBE_CAPTURE_DONE ...`：本地抓取结束，准备发送节点结果并回传文件；
- `PROBE_NODES count=... entries=id:name,...`：探测 topic_id 到目录项名的映射；
- `PROBE_RESULT ...`：单个节点的打开结果、读取量、积压字节和错误数；
- `PROBE_REPLAY_START` / `PROBE_REPLAY_PROGRESS` / `PROBE_REPLAY_DONE`：
  本地文件的异步回传状态；
- `RECORD_STARTED` / `RECORD_PROGRESS` / `RECORD_DONE`：离线记录状态、帧数、
  原始与存储字节数、分段数及停止原因；
- `RECORD_LIST_START` / `RECORD_ITEM` / `RECORD_LIST_DONE`：手环内离线分段
  清单，包括 capture、segment、大小、记录数、完整标记与文件名；
- `RECORD_REPLAY_START` / `RECORD_REPLAY_PROGRESS` / `RECORD_REPLAY_DONE`：
  离线数据回传状态；
- `CAPTURE_TIMER ...`：timer 启动与后台模式结果；
- `CAPTURE_OPENING ...` / `CAPTURE_OPENED ...`：节点打开阶段状态；
- `PPG_INTERVAL ...`：对应 PPG 节点的采样间隔请求与 ioctl 返回码；
- `CAPTURE_READ ...`：某个节点首次开始读取前的位置标记；
- `CAPTURE_PLAN ... stale=... wake=... bg=...`：历史积压清理与息屏策略结果；
- `CAPTURE_STARTED ... stale=... wake=...`：某个节点正式开始抓取；
- `CAPTURE_ERROR ... open_rc=...`：某个节点打开失败；
- `CAPTURE_PROGRESS ...`：连续抓取心跳；
- `CAPTURE_SUMMARY ...`：某个节点抓取结束；
- `CAPTURE_PLAN_DONE ... wake=... bg=...`：整轮抓取结束。

## Kairo 自定义页面（KUI）

`kairo_probe` 0.9.16+ 通过 CanopusConnect 二进制通道提供 KUI 协议：持久化/
临时 UI 模板、打开/删除模板、通知动作绑定跳转、页面按钮回传 `emit:<ID>`
事件，以及 0.9.20+ 的实时填充值（`DEVICE_CAPS` 中 `ui_fill=1 ui_fill_max=512`）。
当前固件还宣告 `ui_state=1` 与 `ui_color=1`，支持类型化填充值（字符串/布尔/整数）、
开关/方块/进度条的状态绑定和本地乐观切换，以及节点和列表/方块项的
`foreground`/`background`/`border` 颜色字段（`#RRGGBB` 或 `{{key}}` 动态颜色）。模板支持
`{{key}}` 占位符，`ui_fill` 可更新填充与动态颜色并在页面打开时重绘；完整包格式、错误码与手机端语义动作见
[`docs/guides/canopus-kui.md`](canopus-kui.md)。

## 解析与导出

抓包日志可以先做完整性检查，再导出成 CSV、JSON 和 README：

```bash
uv run --project tools/probe-py python -m kairo_probe_tools.ppg_capture inspect /path/to/ppg_capture_<unix_ms>.bin
uv run --project tools/probe-py python -m kairo_probe_tools.ppg_capture export \
  /path/to/ppg_capture_<unix_ms>.bin \
  --output-dir data/ppg_capture_<unix_ms> \
  --firmware 3.101.043 \
  --device-model "Xiaomi Smart Band 10 Pro (CN)"
```

导出目录包含：

- `parsed.json`：元数据、schema、统计信息和全部解析样本，可直接交给其他工具或 AI；
- `ppgq0.csv`、`accel0.csv`、`gyro0.csv`：已确认结构体布局的 topic 按样本展开；
- `raw_<topic>.bin`：尚未实现解码器的新传感器原始载荷，`parsed.json` 保留帧索引与偏移；
- `README.md`：字段单位、时间基准、采样概览和已知限制。

`data/` 已被 `.gitignore` 忽略。导出的 PPG 和运动数据属于敏感生理数据，不要提交到仓库。

## 文件格式

### `CAP1` 日志记录

每个记录由 16 字节头和变长数据组成：

| 偏移 | 大小 | 字段 |
|---:|---:|---|
| 0 | 4 | magic `CAP1` |
| 4 | 1 | kind：`1` 文本，`2` 二进制 |
| 5 | 1 | 设备地址长度 |
| 6 | 2 | payload 长度，小端 `u16` |
| 8 | 8 | 收到消息时的 Unix 毫秒，小端 `u64` |
| 16 | `device_len` | 设备地址 UTF-8 |
| 16+`device_len` | `payload_len` | 文本或二进制载荷 |

### `MPP1` 传感器帧

二进制载荷是 `MPP1` 帧：32 字节头 + 最多 448 字节原始传感器载荷。

| 偏移 | 大小 | 字段 |
|---:|---:|---|
| 0 | 4 | magic `MPP1` |
| 4 | 1 | version，当前为 `1` |
| 5 | 1 | topic_id |
| 6 | 1 | flags，原生节点为 `0`，Canopus 虚拟节点为 `0x80` |
| 7 | 1 | header_size，当前为 `32` |
| 8 | 4 | capture_id，小端 `u32` |
| 12 | 4 | seq，小端 `u32` |
| 16 | 8 | 设备单调时钟毫秒，小端 `u64` |
| 24 | 2 | payload 长度，小端 `u16` |
| 26 | 2 | reserved，当前为 `0` |
| 28 | 4 | CRC32，小端 `u32` |
| 32 | `payload_len` | 未解析的 uORB 原始载荷 |

CRC32 使用标准 `zlib.crc32` 多项式，覆盖帧头前 28 字节加 payload。
`flags` 的 bit 7 表示 Canopus 虚拟命名空间，其余位保留为零，解码器遇到保留位会拒绝。
虚拟节点的 40 B 记录布局和修订语义见
[canopus-sleep-topics.md](../reference/canopus-sleep-topics.md)。

### `MPR1` 离线压缩分段

每个手环端分段文件是 `MPR1` 头、若干记录和可选 `MPE1` 尾：

| 偏移 | 大小 | 字段 |
|---:|---:|---|
| 0 | 4 | magic `MPR1` |
| 4 | 1 | version，当前为 `1` |
| 5 | 1 | flags，当前为 `0` |
| 6 | 2 | header_size，当前为 `32` |
| 8 | 4 | capture_id，小端 `u32` |
| 12 | 2 | segment，小端 `u16` |
| 14 | 2 | reserved |
| 16 | 8 | 本段起始设备单调毫秒，小端 `u64` |
| 24 | 4 | 本段大小上限，小端 `u32` |
| 28 | 4 | 头前 28 字节的 CRC32 |

记录头固定 18 字节：`topic_id`、`codec`、`raw_len`、`stored_len`、原始
`seq`、相对于本段首帧或上一帧的 `delta_ms`，最后是前 14 字节记录头加存储
载荷的 CRC32。`codec=0` 直接存原始载荷，`codec=1` 为同 topic 连续帧 XOR
后零游程编码。分段尾 `MPE1` 包含记录数、原始字节数和尾前 12 字节的 CRC32。

记录头第 2 字节的低 7 位保存 `codec`，bit 7 保存原 MPP1 的虚拟 `flags`。允许值为
`0x00`、`0x01`、`0x80`、`0x81`，其余位会被拒绝。XOR 历史同时按 `flags` 与
`topic_id` 匹配，重组 MPP1 时把 bit 7 写回 `flags`，因此离线录制和 `.mpc` 解压
不会丢失虚拟节点身份。

每个 MPR1 分段都独立初始化 XOR 历史，新分段首条记录必须使用 RAW（保留虚拟 flags）。
分段内后续记录可在匹配历史槽后使用 XOR_RLE。切段后重新计算 RAW 记录长度，并将新段头、
记录及段尾计入总容量检查。

一次整夜离线录制样本复现了固件端切段前选择 XOR 编码、切段时清空历史、
切段后仍写入已编码差分的故障：第二段首帧引用了上一段末帧的载荷作为 XOR
基准，导致按段独立解压时报错「缺少 XOR 历史载荷」。样本的所有 CRC 与段尾
计数均通过；以相邻末帧为基准恢复首帧后，整段帧序列完整重建，手机端 CAP1
分析器在主机上复验 CRC、序号和睡眠解析均无错误。

固件 `ppg_record_store_frame` 已在新段打开前强制首条记录回退 RAW，重新检查总容量，
现有手机解码器仍要求每段独立解码。主机回归使用真实 C 录制器分别写入普通节点和虚拟节点
各 8000 帧、各跨 3 段，并逐段解码、比对全部载荷及时间戳；容量边界测试和目标模块静态构建通过。
修复后的手环实机跨段录制待验证。旧样本的手动恢复属于一次性数据修复，
不随仓库分发。

### `MRT1` 回传分块

每个蓝牙分块是 32 字节头和最多 448 字节分段数据（总长不超过 480 字节）：
字段依次为 `magic MRT1`、版本、flags、头长、`capture_id`、`segment`、
`offset`、`total_bytes`、`chunk_len` 和 payload CRC32。插件必须按 offset
顺序拼出完整分段；缺块、重叠或长度不符会拒绝该段，避免把损坏压缩数据
继续解压。

## 分析抓包

解析器只依赖 Python 标准库：

```bash
uv run --project tools/probe-py python -m kairo_probe_tools.ppg_capture inspect /path/to/ppg_capture_xxx.bin
uv run --project tools/probe-py python -m kairo_probe_tools.ppg_capture inspect /path/to/ppg_capture_xxx.bin --json

uv run --project tools/probe-py python -m kairo_probe_tools.ppg_capture extract \
  /path/to/ppg_capture_xxx.bin \
  --capture-id 123456789 \
  --topic ppgd0 \
  --output ppgd0.raw
```

`inspect` 会显示：

- `/dev/uorb` 枚举来源、是否完整，以及磁力计/环境光/距离/佩戴/霍尔/温度候选状态；
- 每个 `capture_id` 的帧数、原始字节数和 CRC 错误数；
- 丢失/重复序号；
- 每个 topic 的帧数、字节数、单帧大小范围和 `device_ms` 时间跨度；
- 最后 40 条文本状态消息。

`extract` 会按序号排序、跳过 CRC 错误帧，把指定 topic 的原始载荷拼接写入
输出文件。`capture_id` 和 topic 的可用值来自 `inspect` 的输出。

### 解析注意事项

日常预设 20 节点的固件核验、字段偏移、状态码、函数地址和待确认字段见
[daily-uorb-abi.md](../reference/daily-uorb-abi.md)。其余节点见
[uorb-node-catalog.md](../reference/uorb-node-catalog.md)。

1. **时间锚点使用非缓存帧。** 汇总节点可能带旧时间；用两条时间差已知的记录
   校验 dev_ms 差，再据非缓存帧的载荷时间反推抓包起点。
2. **心率汇总和静息心率。** `topic_data_hr0.u8@12/13/14` 是最新/最大/最小
   心率；`u16@24` 是热身区间计数。静息读 `daily_report0.u8@11`。
   实时心率按 `algo_heartrate*` 载荷 Unix 微秒时间、跨实例去重。
3. **体动。** `algo_actigraphy0` 为 u64@0 Unix 纳秒、u16@8 光照、
   u16@10 体动、u8@12 有效标志；0xffff 表示无效，13–15 是栈残留。
4. **压力。** `algo_stress1` 状态 0、分数 1..100 为有效结果。
   `topic_data_stress0` 的等级 0/1/2/3 分别为重度/中度/轻度/放松；
   无数据组合为 ts=0、score=0、level=3。等级 3 配合正时间戳及 1..25 分
   是有效结果。offset 6/8/10/12 是各等级的 u16 计数。
   当前 Rust 实时解析器与 Python 诊断解码器均已按该规则对齐。
   压力、血氧和心率上报的 source_ts 使用载荷时间（毫秒），新时间的同值更新
   也应上报，倒序旧结果不能覆盖现值。algo_stress0 保持禁用。
5. **睡眠、AF、HRV 和 OSAHS。** sleep 按 64 B 切分，0 为入睡标记，
   1 为扩展报告、2 停止、3/4/5 分别为 SLEEPING/AWAKE/SLEEPING_REAL。
   常规状态时间在 @8；事件 1 有独立布局。HRV1 为 56 B，
   @0=10 时 @2 是有效 RMSSD（ms 强候选），100 是无结果；
   @16 与 @48 分别为夜间汇总及基线状态。
   AF 类型 0 含 Unix 微秒起止时间，类型 1/2 对应进入/退出监测。
   OSAHS 0 为初始化、2 为完成、4 为 App 推送完成；各事件使用独立字段表。
   当前 Rust 实时解析器已接入 sleep 0/2/3/4/5/6、HRV 周期/夜间/基线、
   AF 0/1/2 和 OSAHS 0/2/4；事件 6 单独标记智能唤醒浅睡，不伪造时间。
   Python 诊断解码器已同步同一组 layout，并对 sleep/wrist tilt 输出逐记录结果。
6. **活力、计步、佩戴。** 活力主分 `algo_vitality0.f32@20` 是 7 日分，
   `u16@28` 与 `daily_report0.u8@57` 是建议活动分钟数，@30 为建议目标阶段；
   `topic_data_vigor0.u16@22` 是达标站立小时桶数。
   pedometer 的 @16/@18 为双计数增量，@20 为步频；现有活动状态
   0=idle、1..100=walking、>100=active 为启发式，静止 5 秒回落为 idle。
   off_body 按完整 byte8 解析 0/1，9–15 忽略；board_temp 的 f32@16 是设备壳体温度。

## 常见问题

### 一直停在 `PLUGIN_ERROR stage=listen`

先确认：

- 手环已连接 AstroBox；
- 权限中已允许 `canopusconnect.listen`；
- 设备重启后已重新切到 Canopus 激活表盘并点击 `Run`；
- 固件确实是国行 `3.101.043`。

插件会约每 1 秒重试监听，不需要重新安装。

### 出现 `CAPTURE_ERROR ... open_rc=...`

说明模块已加载，但这个 uORB 节点打不开。记录下 topic 和 `open_rc`，并继续
看后续节点是否可用；不同节点名可能对应不同的传感器实现。

### `CAPTURE_SUMMARY` 里 `frames=0`

节点已打开，但没有读到数据。常见 `last_rc`：

- `-11`：`EAGAIN`，非阻塞读取暂时没有数据；
- `-61`：`ENODATA`，没有新数据。
- `-1`：该固件 NuttX 接口的非阻塞空读返回值，同样属于空读而不是错误。

这通常意味着传感器尚未进入工作状态，或触发事件的节奏低于当前配置。
`ppgq0` 可以用 `ppgq0_interval_us=10000` 请求 100 Hz；若 `PPG_INTERVAL`
返回 `rc=0` 但仍无帧，则需要继续区分驱动配置、传感器供电和 AFE 工作模式。

### `last_status.txt` 只有 `PLUGIN_LOADED`

说明插件已加载，但还没有设备事件或启动命令。确认手环已连接且权限完整；
重新连接设备或重启 AstroBox 后再看。

## 已知限制

- 仅支持国行小米手环 10 Pro `3.101.043`，不保证全球版可通刷或节点布局一致。
- 抓到的是 uORB 原始报告字节，尚未按具体传感器结构体解码。
- 当前不提取 RR interval、ECG 或 PPG 峰值。
- 默认不设置传感器采样间隔；只有显式传入 `ppgq0_interval_us` 才调整
  `ppgq0`，并且 `rc=0` 仍需用样本时间戳验证实际输出频率。
- `source=fallback` 会探测固定已知节点与候选节点，但 `open()` 失败仍可能
  来自权限或接口问题，不能单独证明传感器不存在。
- uORB 节点存在只说明固件驱动注册了该节点，不代表字段单位、缩放倍率或物理含义已确认。
- 全节点离线探测固件 `0.6.0` / 插件 `0.6.2` 尚未完成真机端到端验证；
  编译成功不等价于所有节点都能打开或输出数据。
- 离线记录固件 `0.8.0` / 插件 `0.8.0` 尚未完成真机端到端验证；当前没有
  手机端自动管理存储配额的 UI，清理手环记录仍需用户在列表中手动删除。
- 离线导出会同时保存 `.mpc` 和解压 `.bin`，占用明显高于单独一份压缩文件；
  支持 `/data` 的宿主会持久化，旧宿主仍可能随插件更新丢失安装目录数据。
- HTTP 下载明文传输，链接令牌在停止导出或重启插件后失效；只应在可信局域网
  或手机本机使用，单文件响应上限为 `128 MiB`。

抓包包含设备地址和原始生理传感器数据，属于敏感数据。不要提交到仓库或上传到
公共位置。
