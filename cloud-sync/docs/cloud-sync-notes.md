# 小米云同步：范围、数据口径与验证记录

> 整理自本项目小米云同步初期的范围定义、数据口径与验证记录；
> 随 Python 实现一起收敛到 `cloud-sync/`。当前代码与用法见
> [README.md](../README.md)。

## 只保留小米云 adapter

项目最早从 `HUAYUE1024/mi-fitness-mcp-cn` 的能力出发，但只保留小米云
adapter 层：

- 登录：二维码登录、`userId` / `passToken`、区域 `cn`；
- 协议：请求签名、RC4 加解密、分页、限流、重试；
- 凭据：AES-256-GCM 本地加密，密钥/凭据文件权限 `0600`，数据目录 `0700`；
- 不保留：上游的 Web 面板、MCP server、REST API、API Key、分析报表。

数据保存逻辑完全按本项目重写：

```text
云端原始记录
  → raw_records（无损归档）
  → normalize.py（按数据类型解码）
  → SQLite 归一化表
  → activity_buckets（半小时活动桶）
  → CLI 查询 / CSV / JSON
```

`raw_records` 的目标是“云端返回什么就保留什么”；归一化表可以随时通过
`kairo-sync rebuild` 从原始归档重建，不依赖重新请求云端。

## 云端能同步的数据

| 数据 | 云端 key | 本地实现 |
|---|---|---|
| 活动（半小时桶） | `steps` + `calories` | `activity_buckets`，同时保留原始记录 |
| 睡眠 | `sleep` | `sleep_sessions`，保留阶段序列、HRV 和夜间恢复字段 |
| 心率 | `heart_rate` + `resting_heart_rate` | `heart_rate_samples` |
| 血氧 | `spo2` | `spo2_samples` |
| 压力 | `stress` | `stress_samples` |
| 体重/体脂 | `weight` | `body_measurements` |
| 运动 | `get_sport_records_by_time` | `workouts` |
| 异常心率事件 | `abnormal_heart_beat` | `abnormal_heart_beat_events` |

活动桶的关键口径：

- 按本地时区 30 分钟对齐；
- 同一桶按 `sid`（设备/数据来源）分别累计；
- 步数来源取 `(steps, distance, calories)` 最大的一个，避免手环和手机重复相加；
- 活动热量优先取 `calories` 流，没有时回退到步数记录里的热量；
- `steps = NULL` 表示缺失，`0` 表示明确记录为 0；
- 云端修订或迟到上传会按天重建桶。

## 睡眠 HRV 的字段和边界

睡眠归一化表保留小米云返回的整晚汇总字段：

```text
avg_hrv, hrv_median, min_hrv, max_hrv, hrv_std,
hrv_lower_quantile, hrv_upper_quantile,
hrv_base_min, hrv_base_max, hrv_analysis_ts
```

同时保留夜间恢复字段，例如 `avg_breath`、`avg_hr/min_hr/max_hr`、
`avg_spo2/min_spo2/max_spo2`、`sleep_efficiency`、`awake_count` 等。

云端明确没有的东西：

- 原始 PPG 波形；
- 逐拍 RR 间期；
- 逐分钟 HRV 序列；
- 秒级连续心率（云侧主要是分钟级 + 主动测量 + 静息心率）；
- ECG；
- GPS 轨迹。

## 本地数据库验证状态

同步完成后，可以用 `kairo-sync status` 查看本地数据库各表的记录数量。
行数取决于账号中的数据范围与设备同步情况，不应写成“每个人都会有的固定数量”；
仓库不包含任何个人同步数据或数据库文件。

## 复现步骤

在 `cloud-sync/` 目录执行：

```bash
cd cloud-sync
uv sync
uv run kairo-sync login --open
uv run kairo-sync sync --days 30
uv run kairo-sync status
uv run kairo-sync query --type sleep --start 2026-12-01 --end 2026-12-21
uv run kairo-sync query --type stress --start 2026-12-01 --end 2026-12-21
uv run kairo-sync rebuild
```

指定数据目录：

```bash
uv run kairo-sync --data-dir /path/to/data sync --days 30
```

测试：

```bash
uv run pytest
```
