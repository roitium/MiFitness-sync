---
name: build-kairo-app
description: Build or install the Kairo Node Android app and keep all Kairo runtime versions aligned. Use whenever the user asks to build, rebuild, install, or release the Kairo app, asks about Kairo Core or 同步核心 versions, or changes code that should reach the phone as a new app build.
---

# 构建 Kairo Node Android 应用

Kairo Node 使用一个统一的运行时版本，定义在仓库根目录的
`Cargo.toml` `[workspace.package].version`。

- `kairo-core`、`kairo-node`、`kairo-account` 和 `kairo-jni` 都用
  `version.workspace = true` 继承同一个版本。
- 应用“关于”里的 `Kairo Core` 来自 `kairo-core` 的 `CORE_VERSION`。
- 云端同步页里的“同步核心”来自 `kairo-node` 的 `SYNC_CORE_VERSION`，
  由 JNI 暴露给界面。
- Android Gradle 直接读取根 `Cargo.toml` 的版本作为 `versionName`，
  并计算单调递增的 `versionCode`。

不要手工单独修改某个 crate、`versionName`、`versionCode` 或 `nsh.json`
的版本，否则它们会再次分叉。

## 一键构建

在仓库根目录执行：

```sh
python3 .opencode/skills/build-kairo-app/scripts/build_app.py \
  --abis arm64-v8a \
  --install \
  --serial <adb-serial>
```

脚本会依次完成：

1. 将根 `Cargo.toml` 的统一版本 patch +1。
2. 将 `apps/kairo-node/nsh/nsh.json` 的 `version` 同步为新版本并递增
   `build`。
3. 离线运行 `cargo metadata` 刷新 `Cargo.lock`。
4. 用稳定 Rust 工具链和指定 ABI 构建 debug APK。
5. 传入 `--install` 时通过 `adb install -r` 覆盖安装。

最终输出 `SUMMARY`，包含 `KAIRO_VERSION`、`ANDROID_VERSION_CODE`、
`ABIS` 和 APK 路径。

## 构建选项

- 构建全 ABI 时省略 `--abis`，脚本默认使用
  `arm64-v8a,armeabi-v7a,x86_64`。
- 只验证当前版本时使用 `--no-bump`，不要把这种产物当作新的正式安装包。
- 给已连接的实体手机安装时建议显式传 `--serial`，避免多设备时选错目标。

## 版本规则

- 每次准备安装到手机的新应用构建都要递增统一版本，默认 patch +1。
- `Kairo Core` 和“同步核心”会随根 `Cargo.toml` 一起变化，APK 的
  `versionName` 也会同步变化。
- `versionCode` 由 `major * 1_000_000 + minor * 1_000 + patch` 计算，
  不单独手改。
