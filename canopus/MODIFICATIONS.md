# 本地修改说明 / Local Modifications

本目录是 [AstralSightStudios/Canopus](https://github.com/AstralSightStudios/Canopus) 的修改副本。

- 上游基线：`4d294fa86241b6308eb64d2ab41857417218c36a`（快照时间 2026-12-20，记录于 `.canopus-commit`）
- 本地修改日期：2026-12-22 至 2026-12-23
- 许可证：GNU Affero General Public License v3.0 only（`AGPL-3.0-only`），完整文本见 [`LICENSE`](LICENSE)
- 模块豁免：上游 `README.md` 中的 AGPL-3.0 第 7 节模块豁免继续适用于其中列出的文件与模块

本地修改同样按 `AGPL-3.0-only` 提供，主要包括：

- 通知 v2 与通用文件上传：`manager/protocol/canopus_protocol.h` 新增 `CANOPUS_CMD_FILE_BEGIN/WRITE/FINISH/ABORT`（31–34）；`manager/service/` 中的 Supervisor、boot、platform、upload、services 实现与对应测试同步调整；`sdk/c/canopus_services.h` 与 `sdk/rust/canopus-abi/src/lib.rs` 更新通知/文件系统接口与文档。
- 目标配置：`tools/canopus-core/src/target_config.rs`、Band 10 Pro `3.101.043` 的生成配置与部分 evidence JSON 更新，用于 Notify v2 事件与目标绑定。
- 安装器表盘：`watchfaces/canopus-installer-prod/` 的多机型 Lua 脚本与 `watchfaces/canopus-installer/assets/kairo-icon.png` 增加 Kairo 图标及文件投递适配。
- 构建与开发环境：新增 `env.sh`、`.canopus-commit`，调整 `Cargo.toml`/`Cargo.lock` 版本（`0.2.1` → `0.2.28`）、`scripts/` 中与构建/资源生成/测试相关的脚本，并更新部分文档、ADR、测试与证据记录（其中部分本地路径信息已脱敏）。
- `manager/target/` 下若干目标实现文件也在上游基线之上做了本地适配。
- `bin/canopus` 是由本目录源码构建的本地 CLI 产物，不是上游基线中的文件。

完整逐文件差异可通过将本目录与上游上述 commit 比较得到。

以上为文件层面的许可合规记录，不构成法律意见。
