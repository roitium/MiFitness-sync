---
name: update-kairo-icon
description: 修改 Kairo 的默认图标：应用列表图标、安装器/表盘资源里的 kairo_icon.bin，以及 OpenCode 通知插件默认发送的图标。Use whenever the user asks to change/replace/update the Kairo icon, kairo_icon, 插件默认图标, 通知图标, or launcher icon, or when an icon update does not show up on the watch / notification does not use the new icon. Also use when verifying that kairo_icon.bin is generated, staged, and packaged into the installer watchface.
---

# 修改 Kairo 默认图标

Kairo 的图标由一条链路生成，**换图时通常只需要替换源 PNG 并重新生成资源**，不需要改 C 固件或插件代码：

```text
源图
  canopus/watchfaces/canopus-installer/assets/kairo-icon.png
        │  scripts/generate_installer_ui_assets.py
        ▼
  kairo_icon.bin（按目标编码的 LVGL v9 / v8-argb8888 二进制）
        │  写入 canopus/watchfaces/canopus-installer-prod/*/
        ▼
  安装器 src/main.lua 的 stage_kairo_icon()
        │  安装时复制到手表
        ▼
  /data/canopus/kairo_icon.bin
        ├── 固件 ppg_notify_page.c：应用列表 entry.icon
        └── 插件 index.js：buildNotifyBody() 的 action.icon
```

## 1. 替换源图

默认源图路径固定为：

`canopus/watchfaces/canopus-installer/assets/kairo-icon.png`

`generate_installer_ui_assets.py` 只接受 **非隔行、8-bit RGBA PNG**。如果用户给的是 JPG/截图/普通 PNG，先用 ImageMagick 转好（仓库机器上 `magick` 位于 `/opt/homebrew/bin/magick`）：

```sh
magick /path/to/new-icon.png \
  -background none -alpha on -strip -interlace none \
  PNG32:canopus/watchfaces/canopus-installer/assets/kairo-icon.png

file canopus/watchfaces/canopus-installer/assets/kairo-icon.png
# 应包含：PNG image data, W x H, 8-bit/color RGBA, non-interlaced
```

建议使用正方形且边长至少 `117px`；生成器会自己缩放到 `117x117`，所以不必手工改尺寸。

## 2. 确认生成器已包含资源

`canopus/scripts/generate_installer_ui_assets.py` 中定义了：

- `KAIRO_ICON_SOURCE = "kairo-icon.png"`
- `KAIRO_ICON_NAME = "kairo_icon.bin"`
- `KAIRO_ICON_SIZE = (117, 117)`
- `ASSET_NAMES` 必须包含 `KAIRO_ICON_NAME`，`write_assets()` 才会把它写到目标目录。

该脚本用纯 Python 标准库解析 PNG，并调用目标对应的 encoder 生成 `kairo_icon.bin`。如果新增了目标家族，确保它的 build script 也通过 `write_assets()` 写入资源，并在打包源列表里包含 `kairo_icon.bin`（type `0x10`）。

相关打包位置：

- `canopus/scripts/emu/ui_pages.py` 的安装器资源列表
- `.opencode/skills/build-canopus-artifacts/scripts/build_artifacts.py` 的 `collect_watchface_sources()`（期望 `kairo_icon.bin`，type `0x10`）

## 3. 安装器 Lua 的 stage 逻辑

四个现代安装器家族都已在 `src/main.lua` 中实现，通常无需修改：

- `canopus/watchfaces/canopus-installer-prod/redmi-watch/src/main.lua`
- `canopus/watchfaces/canopus-installer-prod/xiaomi-band-10-pro/src/main.lua`
- `canopus/watchfaces/canopus-installer-prod/xiaomi-band-11/src/main.lua`
- `canopus/watchfaces/canopus-installer-prod/xiaomi-band-9-pro/src/main.lua`

逻辑要点：

- `KAIRO_ICON_RESOURCE = SCRIPT_PATH .. "kairo_icon.bin"`
- `KAIRO_ICON_PATH = "/data/canopus/kairo_icon.bin"`
- `stage_icon(resource, path, label)` 会校验 LVGL 头（v9 magic `0x19`；v8 家族校验 `byte[1] % 32 == 5`），写入文件并回读校验
- `stage_kairo_icon()` 调用 `stage_icon(...)`
- `stage_icons()` 先 stage `manager_icon.bin`，再 stage `kairo_icon.bin`；安装流程 `click_install()` 会调用 `check(stage_icons())`

注意：不要只手工修改生成的 `main.lua`。先改对应的 `src/main.lua`，再通过 build script 重新 render：

```sh
python3 canopus/scripts/build_band10_pro_installer.py --output-dir canopus/watchfaces/canopus-installer-prod/xiaomi-band-10-pro
python3 canopus/scripts/build_redmi_watch_installer.py --output-dir canopus/watchfaces/canopus-installer-prod/redmi-watch
python3 canopus/scripts/build_band9_pro_installer.py --output-dir canopus/watchfaces/canopus-installer-prod/xiaomi-band-9-pro
python3 canopus/scripts/build_band11_installer.py
```

另外，为让 `test_v8_installer_flow.py` 的版本一致性检查通过，旧的 `xiaomi-band-10` 生成文件可通过 `python3 canopus/scripts/build_o66_installer.py --render` 同步刷新。只替换图片时，各家族的 build script / 安装器构建流程会重新生成并放入新的 `kairo_icon.bin`。

## 4. 固件与插件中的图标路径

这两个位置已固定指向 `/data/canopus/kairo_icon.bin`，一般不用改；只有排查问题或新增模块入口时才检查：

- `firmware/canopus-kairo-probe/src/ppg_notify_page.c`
  - `static const char s_kairo_icon[] = "/data/canopus/kairo_icon.bin";`
  - 模块入口 `entry.icon = s_kairo_icon;`
- `integrations/opencode-kairo-notify/index.js`
  - `export const DEFAULT_NOTIFICATION_ICON = "/data/canopus/kairo_icon.bin";`
  - `buildNotifyBody()` 的 `action.icon` 使用该常量
  - 测试 `integrations/opencode-kairo-notify/index.test.mjs` 会验证这个字段

注意区分：`manager_icon.bin` 是 Canopus 管理器自己的图标，由 `canopus/scripts/convert_manager_icon.py` 处理；Kairo 应用/通知图标是这里的 `kairo-icon.png` → `kairo_icon.bin` 链路。

## 5. 验证与构建发布

1. 跑相关测试：

```sh
cd integrations/opencode-kairo-notify && node --test index.test.mjs
cd canopus
python3 -m unittest scripts.tests.test_ui_backend scripts.tests.test_ui_input scripts.tests.test_v8_installer_flow
```

2. 检查各生产目录中都已生成新的 `kairo_icon.bin`，且文件头正确（v9 目标首字节 `0x19`，非空）。

3. 用发布脚本重新打包（会递增 Canopus、表盘和模块版本，不要把 `--no-bump` 的包发给用户）：

```sh
PATH="$PWD/toolchains/llvm/bin:$PWD/canopus/bin:$PATH" \
  python3 .opencode/skills/build-canopus-artifacts/scripts/build_artifacts.py \
  --publish-dir "$HOME/Downloads"
```

如果出现 `ld.lld: command not found`，就是 PATH 没有包含 `toolchains/llvm/bin`；上面的 PATH 前缀可规避。

4. 确认输出摘要和表盘包内包含 `kairo_icon.bin`（type `0x10`）。手机端需要重新安装新的表盘包，安装器才会把新的 `/data/canopus/kairo_icon.bin` 写到手表；通知插件如果改过 JS 代码，需要重载 OpenCode 插件/会话。

## 常见问题

- **图标没变**：检查是不是只改了 PNG 没重新生成/打包；手表上的 `/data/canopus/kairo_icon.bin` 由表盘安装流程 stage，重新安装表盘后才会更新。
- **PNG 解析失败**：源图不是 8-bit RGBA、隔行 PNG 或格式不对；用第 1 步的 ImageMagick 命令转成 `PNG32:`。
- **通知仍显示管理器图标**：确认插件发送的 `action.icon` 是 `DEFAULT_NOTIFICATION_ICON`，以及手表上存在 `/data/canopus/kairo_icon.bin`。
- **应用列表仍显示旧图标**：确认固件 `ppg_notify_page_module_entry` 的 `entry.icon` 指向 `s_kairo_icon`，并确认打包的是包含 `kairo_icon.bin` 的新表盘/模块版本。
