# 已编译成品

本目录集中放置可直接安装的编译产物；源码与构建说明见仓库根目录
[`README.md`](../README.md)。

| 文件 | 类型 | 版本 / 说明 |
|---|---|---|
| `kairo-node-0.1.3-debug.apk` | Android 应用 | `com.kairo.node`，versionName `0.1.3`，versionCode `1003`，debug 签名，arm64-v8a |
| `Canopus-Installer-Band10Pro-3.101.043-v131360.bin` | 安装器表盘（单文件） | 适配小米手环 10 Pro 国行 `3.101.043`，包版本 `131360`，界面显示 Canopus `v0.2.28` |
| `kairo_probe-0.9.51.canopus` | Canopus 设备模块 | 版本 `0.9.51`，version_code `73` |

## 安装顺序

1. **先安装表盘**：把 `Canopus-Installer-Band10Pro-3.101.043-v131360.bin` 作为完整表盘包安装到小米手环 10 Pro。不要只解包安装其中的 supervisor 载荷，否则会报 `invalid watchface id`。
2. **再安装模块**：在手环的 Canopus 管理器中安装 `kairo_probe-0.9.51.canopus`，按需启用 `kairo_probe`。
3. **安装手机应用**：在 Android 手机（arm64）上安装 `kairo-node-0.1.3-debug.apk`，也可通过 ADB 安装：

   ```bash
   adb install -r kairo-node-0.1.3-debug.apk
   ```

   首次启动请按系统提示授予蓝牙 / 附近设备权限。

## 校验值（SHA-256）

```text
67df260bbb55254d54e31b5fe29c6b5c774f18048bb454805614c2351cc99daf  Canopus-Installer-Band10Pro-3.101.043-v131360.bin
38f0f975c4d1056beb24cc0176e3b167083f7ca2db4a0d5d18b15aa6f868de45  kairo-node-0.1.3-debug.apk
4eaeb3cad45e1de12367fc62e4ab1a4ae691e3e756095ced3d310b58b7f0f508  kairo_probe-0.9.51.canopus
```

## 从源码重新构建

- Android 应用：参见 [`docs/guides/kairo-node.md`](../docs/guides/kairo-node.md)
- 安装器表盘与模块：参见 [`.opencode/skills/build-canopus-artifacts/SKILL.md`](../.opencode/skills/build-canopus-artifacts/SKILL.md)
- 设备端模块与抓包链路：参见 [`docs/guides/kairo-probe.md`](../docs/guides/kairo-probe.md)

## 许可说明

- `Canopus-Installer-Band10Pro-3.101.043-v131360.bin` 由根目录 `canopus/` 源码构建，受 **AGPL-3.0-only** 约束。再分发时请保留 `canopus/LICENSE`、`canopus/MODIFICATIONS.md` 并提供对应源码（上游基线 commit `4d294fa86241b6308eb64d2ab41857417218c36a`）。
- `kairo_probe-0.9.51.canopus` 是 Canopus 模块，按 `canopus/README.md` 中的 AGPL-3.0 第 7 节模块豁免分发；模块源码位于 `firmware/canopus-kairo-probe/`。
- `kairo-node-0.1.3-debug.apk` 涉及 `crates/kairo-account/src/xiaomi.rs` 的 AGPL-3.0 来源与署名要求，详见根目录 `NOTICE` 和 [`docs/guides/kairo-node.md`](../docs/guides/kairo-node.md)。
