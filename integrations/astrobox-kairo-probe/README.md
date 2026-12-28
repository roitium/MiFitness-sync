# AstroBox kairo-probe 插件（已弃用）

本目录中的 AstroBox API Level 4 插件**已弃用并停止维护**，不再接受新功能
开发，仅保留作为历史参考与抓包格式对照。

弃用原因：项目客户端已统一到可移植 Rust 协议核心 `crates/kairo-core/` 与
独立 Android 客户端 `apps/kairo-node/`；后续能力（包括振动、通知、屏幕控制
以及手机到手表的下行链路）全部在 Rust 层和独立客户端实现，以便未来复用
到其他客户端，而不再依赖 AstroBox 插件宿主。

- 新一代客户端文档：`docs/guides/kairo-node.md`
- 可移植协议核心：`crates/kairo-core/`
- 手环设备模块：`firmware/canopus-kairo-probe/`
- 历史抓包与协议说明：`docs/guides/kairo-probe.md`
