# kairo-sync

小米运动健康（Mi Fitness）云端数据同步工具，是仓库最早的 Python 实现。代码、
测试、依赖配置和相关说明已统一收敛在 `cloud-sync/` 目录。

只保留小米云 adapter
（登录、签名、RC4 解密、分页与原始记录解码），数据保存逻辑、SQLite schema、
同步引擎和 CLI 全部按本项目重新实现。

不包含上游项目的 Web 面板、MCP、REST API、分析报表、API Key 等周边功能。

> 以下命令均在本目录（`cloud-sync/`）内执行。设计背景、数据口径与验证记录见
> [docs/cloud-sync-notes.md](docs/cloud-sync-notes.md)。

## 能同步什么

| 类型 | 云端 key | 本地表 |
|---|---|---|
| 活动（半小时桶） | `steps` + `calories` | `activity_buckets`（同时保留 `raw_records`） |
| 睡眠（含完整 HRV） | `sleep` | `sleep_sessions` |
| 心率 | `heart_rate` + `resting_heart_rate` | `heart_rate_samples` |
| 血氧 | `spo2` | `spo2_samples` |
| 压力 | `stress` | `stress_samples` |
| 体重/体脂 | `weight` | `body_measurements` |
| 运动 | `get_sport_records_by_time` | `workouts` |
| 异常心率事件 | `abnormal_heart_beat` | `abnormal_heart_beat_events` |

### 睡眠 HRV 字段

睡眠归一化表保留小米云原始返回的全部 HRV 字段：

`avg_hrv`、`hrv_median`、`min_hrv`、`max_hrv`、`hrv_std`、
`hrv_lower_quantile`、`hrv_upper_quantile`、`hrv_base_min`、
`hrv_base_max`、`hrv_analysis_ts`，以及夜间 `avg_breath`、
`avg_hr/min_hr/max_hr`、`avg_spo2/min_spo2/max_spo2`、
`sleep_efficiency`、`awake_count` 等恢复字段。

### 半小时活动桶

原始 `steps` / `calories` 记录按本地时区 30 分钟对齐，写入
`activity_buckets`：

- 同一桶内按 `sid`（设备/数据来源）分别累计；
- 步数来源取 `(steps, distance, calories)` 最大的一个，避免手环和手机重复相加；
- 活动热量优先使用 `calories` 流，并同样按 `sid` 去重；没有 `calories`
  记录时回退到步数记录里的热量；
- `steps` 为 `NULL` 表示该桶没有步数记录（缺失），`0` 表示明确记录为 0；
- 桶按本地日期从 `raw_records` 重建，云端修订或迟到上传会覆盖旧桶；
- `daily_activity` 可直接由桶聚合查询，不再单独存一份可能不一致的日汇总。

## 安装

```bash
cd cloud-sync
uv sync
uv run kairo-sync --help
# 或者
python -m venv .venv && . .venv/bin/activate && pip install -e .
```

下面示例中的 `kairo-sync` 在未激活虚拟环境时可写成 `uv run kairo-sync`。

默认数据目录：`~/.local/share/kairo-sync`（可用 `--data-dir` 或
`KAIRO_DATA_DIR` 覆盖）。

## 使用

### 1. 登录

扫码登录（保存二维码到 `<data-dir>/qr-login.png`，用小米运动健康/小米账号 App 扫）：

```bash
kairo-sync login --open
```

也可以用已有的 `userId` / `passToken`：

```bash
kairo-sync login --user-id <userId> --pass-token <passToken>
```

或环境变量 `KAIRO_USER_ID` / `KAIRO_PASS_TOKEN`（此时不落盘，也不会覆盖本地凭据文件）。

凭据默认用 AES-256-GCM 加密保存在 `<data-dir>/credentials.enc`。密钥优先取
`KAIRO_SECRET_KEY` / `KAIRO_SECRET_KEY_FILE`；未设置时自动生成
`<data-dir>/credentials.key`（权限 0600）。密码不会保存，也不会上日志。

### 2. 同步

```bash
# 首次同步最近 7 天，之后自动按增量游标（含 2 天回看重叠）同步
kairo-sync sync

# 指定时间范围
kairo-sync sync --start 2026-12-01 --end 2026-12-20

# 最近 30 天
kairo-sync sync --days 30

# 只同步部分类型
kairo-sync sync --types activity,sleep,heart_rate

# 忽略增量游标
kairo-sync sync --full --days 30
```

支持的 `--types`：`activity`、`sleep`、`heart_rate`、`spo2`、`stress`、
`body`、`workouts`、`abnormal_heart_beat`。

同步按 7 天分块，每块一个 SQLite 事务；某一块失败会回滚该块并保留已有游标。
活动同步会多取前一天和后两天，以覆盖跨午夜和延迟上传。

### 3. 查看与查询

```bash
kairo-sync status

# 每日活动汇总
kairo-sync query --type daily_activity --start 2026-12-13 --end 2026-12-20

# 半小时桶
kairo-sync query --type activity_buckets --start 2026-12-20 --format csv

# 睡眠（包含 HRV 与夜间恢复字段）
kairo-sync query --type sleep --start 2026-12-13 --end 2026-12-20

# 其他表
kairo-sync query --type heart_rate --start 2026-12-20 --limit 100
kairo-sync query --type raw --data-key sleep --limit 5
```

### 4. 从原始归档重建

`raw_records` 无损保存所有已拉取的云记录。修改解析逻辑后，可从原始归档重建全部
归一化表与半小时桶，无需重新请求小米云：

```bash
kairo-sync rebuild
```

## 测试

```bash
uv run pytest
```

## 目录结构

```text
cloud-sync/
├── pyproject.toml
├── uv.lock
├── README.md
├── docs/
│   └── cloud-sync-notes.md
├── src/kairo_sync/
│   ├── cloud.py         # 小米云协议 adapter
│   ├── qr_login.py      # 扫码登录
│   ├── credentials.py   # 凭据加密存储
│   ├── db.py            # SQLite schema 与 upsert
│   ├── normalize.py     # 云记录归一化、睡眠 HRV 字段
│   ├── sync.py          # 分页同步、增量游标、半小时桶、重建
│   ├── config.py        # 配置与环境变量
│   └── cli.py           # CLI：login/sync/status/query/rebuild
└── tests/
```

## 环境变量

| 变量 | 说明 |
|---|---|
| `KAIRO_DATA_DIR` | 数据目录 |
| `KAIRO_REGION` | 小米账号区域，默认 `cn` |
| `KAIRO_USER_ID` / `KAIRO_PASS_TOKEN` | 非交互凭据（优先于本地文件） |
| `KAIRO_SECRET_KEY` / `KAIRO_SECRET_KEY_FILE` | 凭据加密主密钥 |
| `KAIRO_LOOKBACK_DAYS` | 首次同步默认天数（默认 7） |
| `KAIRO_CHUNK_DAYS` | 每次请求的天数（默认 7） |
| `KAIRO_OVERLAP_DAYS` | 增量同步回看重叠天数（默认 2） |
| `KAIRO_SYNC_CONCURRENCY` | 小米云并发请求上限（默认 2） |
| `KAIRO_HTTP_TIMEOUT` | 单次请求超时秒数（默认 20） |
| `KAIRO_MAX_RETRIES` / `KAIRO_MAX_PAGES` | 重试次数与分页上限 |

## 注意事项

- 这是非官方私有接口，依赖小米云返回的 `userId` / `passToken`；Token 失效时重新
  `login`。
- 云端返回的是聚合数据，不含 ECG、原始波形、RR 间期或 GPS 轨迹。
- 睡眠 HRV 是整晚汇总值（`avg_hrv` / `hrv_median` 等），不是逐分钟序列；小米未
  公开算法，数值原样保留。
- 上述云端限制不影响仓库内设备侧原始传感器探针；探针走独立的 Canopus/蓝牙链路，
  见 [docs/guides/kairo-probe.md](../docs/guides/kairo-probe.md)。
- 建议同步频率不低于 30 分钟一次，避免触发小米云限流。

## 许可

本项目采用 MIT License。小米云协议与记录解码部分改编自
[HUAYUE1024/mi-fitness-mcp-cn](https://github.com/HUAYUE1024/mi-fitness-mcp-cn)
（MIT），详见仓库根目录的 `NOTICE` 与 `LICENSE`。
