# Kairo Probe Python 工具

`tools/probe-py/` 是设备抓包与 PPG 分析工具的独立 Python 项目，包名为
`kairo_probe_tools`。项目只依赖 Python 标准库（>= 3.11），开发依赖为 pytest、ruff。

## 安装与测试

```bash
cd tools/probe-py
uv sync
uv run pytest
uv run ruff check .
```

也可以从仓库根目录直接运行模块：

```bash
uv run --project tools/probe-py python -m kairo_probe_tools.ppg_capture --help
```

## 模块

| 模块 | 用途 |
|---|---|
| `kairo_probe_tools.ppg_capture` | CAP1/MPP1 抓包解析、`inspect`、`export`、`extract` |
| `kairo_probe_tools.offline_records` | MPR1/MPC 离线分段检查、解包与重组 |
| `kairo_probe_tools.probe_decoders` | 已确认 uORB 节点载荷解码 |
| `kairo_probe_tools.kairo_probe_report` | 全节点离线探测结果汇总（文本 / JSON / CSV） |
| `kairo_probe_tools.export_probe_fusion` | 将抓包与探测结果导出为融合文本（默认输出到仓库 `data/`） |
| `kairo_probe_tools.analyze_ppg_nodes` | PPG 节点关系分析 |
| `kairo_probe_tools.analyze_ppg_session` | 单次 PPG 会话分析 |
| `kairo_probe_tools.plot_ppg_rest` | 静息抓包分析绘图 |
| `kairo_probe_tools.ppg_charts` | PPG 图表绘制公共代码 |

## 常用命令

```bash
# 查看抓包
uv run --project tools/probe-py python -m kairo_probe_tools.ppg_capture inspect data/ppg_capture_xxx.bin

# 导出 CSV/JSON
uv run --project tools/probe-py python -m kairo_probe_tools.ppg_capture export \
  data/ppg_capture_xxx.bin --output-dir data/ppg_capture_xxx_export

# 汇总全节点探测
uv run --project tools/probe-py python -m kairo_probe_tools.kairo_probe_report \
  data/probe_capture.bin --csv data/probe_nodes.csv

# 检查离线归档
uv run --project tools/probe-py python -m kairo_probe_tools.offline_records inspect capture.mpc
```

测试位于 `tools/probe-py/tests/`。脚本内部的仓库路径按源码位置解析，输出目录默认落在仓库根 `data/`（已 gitignore）。
