---
name: build-canopus-artifacts
description: 构建并打包 Kairo / Canopus 的 Xiaomi Band 10 Pro (3.101.043) 安装器表盘（单文件 .bin）和 kairo_probe 模块（.canopus），每次构建自动递增界面显示的 Canopus 版本号（Cargo workspace version，如 v0.2.2 → v0.2.3）、表盘包版本和模块 version/version_code。Use whenever the user asks to build, rebuild, package, bump versions, or release the installer watchface or kairo_probe/Canopus module, mentions 表盘打包、模块版本号、invalid watchface id、canopus_supervisor、Canopus installer, or needs installable .bin + .canopus artifacts after firmware/supervisor/manager changes.
---

# 构建 Canopus 表盘和 kairo_probe 模块

这个流程用于生成可安装到 Xiaomi Band 10 Pro `3.101.043` 的两个产物：

1. **安装器表盘**：单文件 `.bin`（`Canopus-Installer-Band10Pro-3.101.043-v<版本>.bin`）
2. **模块**：`.canopus`（`kairo_probe-<版本>.canopus`）

## 一键构建

在仓库根目录执行：

```sh
python3 .opencode/skills/build-canopus-artifacts/scripts/build_artifacts.py \
  --publish-dir "$HOME/Downloads"
```

脚本会依次：

- 自动把界面显示的 Canopus 版本号 +1：修改 `canopus/Cargo.toml` 的 `[workspace.package].version`（patch +1），同步更新 `[workspace.dependencies]` 中 `canopus-core` / `canopus-elf` / `canopus-package` / `canopus-re` 的版本 pin，并离线运行 `cargo metadata` 更新 `Cargo.lock`；
- 自动把 `firmware/canopus-kairo-probe/Canopus.toml` 的 `version` patch +1、`version_code` +1；
- source `canopus/env.sh`，用 `CANOPUS_TARGET=xiaomi-band-10-pro-3.101.043` 构建并校验 supervisor，更新 `canopus/watchfaces/canopus-installer-prod/xiaomi-band-10-pro/` 里的 staged 资源；
- 构建 `kairo_probe` 模块并校验；
- 重新运行 `scripts/build_band10_pro_installer.py` 生成 `main.lua`，并校验其中的 `CANOPUS_VERSION` 等于新的 workspace version（即使跳过 supervisor 构建也会刷新界面版本号）；
- 把当前 staged 资源 + 表盘 preview/trailer 打成完整的单文件表盘 `.bin`，包名固定 `canopusmgr01`，表盘版本（文件头 offset `0x04` 的 u32）自动 +1；
- 校验表盘内每个 entry、trailer、package id 和版本；
- 把两个产物复制到 `--publish-dir`（可选）并写入 `dist/canopus-build/build-state.json`。

完成后终端会输出 `SUMMARY`（包含 `CANOPUS_VERSION`、`WATCHFACE_VERSION`、`MODULE_VERSION` 和两个路径），把界面显示的 Canopus 版本号以及两个产物路径发给用户。**两个产物都要给**，并说明先安装表盘、再通过 Canopus 管理器安装模块。

## 必须遵守的规则

### 1. 每次可安装构建都要升三个版本

- **界面显示的 Canopus 版本**：`canopus/Cargo.toml` 的 `[workspace.package].version`（例如 `0.2.2` → `0.2.3`）。
  - 这是 `scripts/generate_installer_ui_assets.py:canopus_version()` 的唯一来源，会写入生成的 `main.lua` 的 `local CANOPUS_VERSION`，安装器界面显示 `v0.2.3`。
  - 同时更新 `[workspace.dependencies]` 中 `canopus-core`、`canopus-elf`、`canopus-package`、`canopus-re` 的 `version` pin，并更新 `Cargo.lock`。
  - 只递增表盘文件头版本或模块版本、不改这里，表盘界面会一直显示旧版本号（例如一直是 `v0.2.1`），无法肉眼判断是否装了新包。
- **模块**：`firmware/canopus-kairo-probe/Canopus.toml` 的 `[module]` 中同时修改：
  - `version`：例如 `0.9.5` → `0.9.6`
  - `version_code`：例如 `27` → `28`
  - 只改版本号不改 `version_code`（或反过来）都可能导致管理器认为没有新版本而无法安装。
- **表盘**：单文件表盘文件头：
  - package id（offset `0x28..0x33`，12 字节 ASCII）必须是 `canopusmgr01`，不要再用老的 `000000000000`，否则手机会把它当成旧表盘/重复表盘；
  - 版本（offset `0x04` 的 little-endian u32）每次必须递增（如 `131331` → `131332`），否则手机会认为版本相同而不出现新表盘条目；
  - 文件名带版本号，避免拿到缓存/旧文件。

脚本默认 `--no-bump` 关闭时已自动完成上述三步。`--no-bump` 只用于本地验证打包结果，**不要**把 `--no-bump` 的产物当作可安装发布包发给用户。

### 2. 不要把裸 supervisor 当表盘发

`canopus_supervisor-xiaomi-band-10-pro-3.101.043.bin` 只是表盘里的一个资源/模块载荷，不是可安装表盘。单独安装它会报：

```text
invalid watchface id
```

可安装表盘必须是由 `pack_watchface` 生成的单文件 `.bin`（魔数 `5aa53412`，包含 `main.lua`、boot、supervisor、i18n、icon、preview 和 status 资源以及 trailer）。不要手工只复制 supervisor。

### 3. 构建顺序不能反

表盘打包读取的是这些 staged 文件，必须先跑 supervisor 构建刷新它们：

```sh
# 脚本内部等价命令；手工执行时先 source env.sh 才能找到 ld.lld
. canopus/env.sh
cd canopus
CANOPUS_TARGET=xiaomi-band-10-pro-3.101.043 sh scripts/build_canopus_supervisor.sh

cd ../../firmware/canopus-kairo-probe
./build.sh
```

`build_canopus_supervisor.sh` 会编译 supervisor、做 Canopus ELF verifier，并调用 `scripts/build_band10_pro_installer.py` 重新生成 `main.lua` 及资源到 `watchfaces/canopus-installer-prod/xiaomi-band-10-pro/`。一键脚本在打包前还会再跑一次 `python3 scripts/build_band10_pro_installer.py --output-dir watchfaces/canopus-installer-prod/xiaomi-band-10-pro` 并校验 `main.lua` 中的 `CANOPUS_VERSION`，避免跳过 supervisor 构建时界面版本号不刷新。手工只运行 `canopus package --build` 不会刷新表盘里的 supervisor，只有模块会被重新打包。

如果只改了模块而表盘资源没变，也要用脚本把两个版本都递增后重新发布，保证两个安装包都能升级。

### 4. 出问题时的排查信号

- `ld.lld: command not found`：没有 source `canopus/env.sh`；用一键脚本会自动处理。
- 表盘安装报 `invalid watchface id`：交的是裸 supervisor/损坏包，重新跑一键脚本交完整单文件表盘。
- 表盘能安装但没有新条目：package id 仍是 `000000000000` 或版本号没有递增。
- 模块无法安装：`Canopus.toml` 的 `version` / `version_code` 没有一起递增。
- 表盘界面还是旧版本号（如 `v0.2.1`）：`Cargo.toml` 的 `[workspace.package].version` 没递增，或 `main.lua` 没有通过 `scripts/build_band10_pro_installer.py` 重新生成。用一键脚本重新构建，并确认 `SUMMARY` 中的 `CANOPUS_VERSION` 已更新。

## 相关路径

- 一键脚本：`.opencode/skills/build-canopus-artifacts/scripts/build_artifacts.py`
- 表盘打包固定资源：`.opencode/skills/build-canopus-artifacts/assets/`（`watchface-header.bin`、`preview.png`、`watchface-trailer.bin`；不要随意修改）
- 表盘 staged 源目录：`canopus/watchfaces/canopus-installer-prod/xiaomi-band-10-pro/`
- 模块配置与源码：`firmware/canopus-kairo-probe/Canopus.toml`、`firmware/canopus-kairo-probe/build.sh`
- 模块输出：`firmware/canopus-kairo-probe/dist/kairo_probe-<version>.canopus`
- 默认本地产物目录：`dist/canopus-build/`
