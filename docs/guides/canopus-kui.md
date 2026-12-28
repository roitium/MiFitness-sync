# Kairo 自定义页面协议（KUI）

`kairo_probe` 通过 CanopusConnect 的二进制数据通道承载 KUI 协议，手机端由
`crates/kairo-core/src/custom_ui.rs` 构建，手表端由
`firmware/canopus-kairo-probe/src/ppg_ui_doc.c` / `ppg_notify_page.c` 处理。
模板为 JSON 文档（上限 2048 字节），手环最多保存 8 个持久化模板（模块私有
文件系统）和 4 个临时模板（内存）。

## 能力声明

`DEVICE_CAPS` 包含 `ui`、`ui_max`、`ui_templates`、`ui_volatile`，并新增：

- `ui_fill=1`：支持实时填充值 (type 5)。
- `ui_fill_max=512`：一次填充 JSON 的最大字节数。
- `ui_state=1`：支持类型化填充值（字符串 / 布尔 / 非负整数）以及
  `progress.value`、`switch.checked`、`tile.active` / `tiles.items[].active`
  的 `{{key}}` 状态绑定。旧固件未声明该能力时，手机端只允许字符串填充值与固定状态值。
- `ui_color=1`：支持节点及 `list` / `tiles` 项的 `foreground`、`background`、
  `border` 颜色字段。颜色值必须是 `#RRGGBB` 或完整的 `{{key}}` 占位符（对应字符串填充值，
  可在运行时通过 `ui_fill` 改成新的 `#RRGGBB`）；旧固件未声明该能力时，手机端会拒绝含颜色字段的模板。

## 数据包

所有 KUI 数据包共享 16 字节小端头部，后跟最多 480 字节数据（随
CanopusConnect 单包上限变化）：

| 偏移 | 大小 | 字段 |
| --- | --- | --- |
| 0 | 3 | ASCII `"KUI"` |
| 3 | 1 | 包类型 |
| 4 | 1 | 序列号 `seq`（回复原样带回） |
| 5 | 1 | 模板 ID（1–255） |
| 6 | 2 | 本片数据长度 `chunk_len` |
| 8 | 2 | 整包数据总长 `total_len` |
| 10 | 2 | 本片在整包中的偏移 `offset` |
| 12 | 4 | 整包 FNV-1a 32 位校验和 |

包类型：

| 值 | 名称 | 数据内容 |
| --- | --- | --- |
| 1 | `STORE` | 完整 UI JSON；可分多片传输，CRC 通过并校验后保存 |
| 2 | `DELETE` | 删除模板及其填充值 |
| 3 | `OPEN` | 打开/跳转到模板页面 |
| 4 | `REPLY` | 手环回复（见下） |
| 5 | `FILL` | 填充值 JSON 对象，值为字符串、布尔值或 0–1000000 整数；可分多片传输 |

`REPLY` 头部：`id` 为模板 ID，`offset` 为错误码，`hash` 为模板或 FILL 数据
的校验和。错误码 `0` 成功，`1` magic、`2` type、`3` packet、`4` id、`5` size、
`6` offset、`7` full、`8` hash、`9` json、`10` notfound、`11` nomem、`12` fs、
`13` unsupported。

## 模板与占位符

模板 JSON：`version:1`、`id`、`persist`、`title`、`pages:[{title,nodes}]`
（或顶层 `nodes`）。最多 4 页；总计最多 **28 个展开后的原生节点**（复合组件会按
实际渲染的行/文本/条数计数，例如 `list` 计 `1 + items 数`，`tiles` 计
`行容器数 + items 数`，带 `label`/`detail` 的 `progress` 最多计 3 个节点）。
`action` 可取值：`back`、`close`、`vibrate`、`emit:<1..4294967295>`、
`page:<1..4>`。未知字段一律拒绝。

基础节点：

- `text`：`{type,text(≤256B),style?}`，style 为 `body`/`title`/`description`/`warning`。
- `status`：`{type,label(≤64B),value(≤64B)}`。
- `action`：`{type,label(≤64B),detail?(≤128B),action,vibrate?}`，`action` 必填且不能为空。
- `progress`：`{type,label?(≤64B),detail?(≤128B),value,min?,max?}`；数值为非负整数
  （≤1,000,000），默认 `min=0,max=100`，要求 `min < max` 且 `min <= value <= max`。
- `switch`：`{type,label(≤64B),detail?(≤128B),checked?,action,vibrate?}`；`action`
  必填且不能为空。点击切换时向手机发送 `VALUE_CHANGED` 事件，手环先执行本地状态翻转，
  再执行配置的 `action`（`vibrate`/`emit`/页面动作等）。
- `list`：`{type,title?(≤64B),items:[1..12]}`。每项为状态项
  `{label,value}`（`label`≤64B、`value`≤64B），或动作项
  `{label,detail?,action,vibrate?}`（`label`≤64B、`detail`≤128B，`action` 必填且不能为空）。
- `tile`：`{type,label(≤64B),detail?(≤128B),action,vibrate?,active?,enabled?,size?}`；
  单个 Stream Deck 方块，`size` 为 48..120，默认 104，`action` 必填且不能为空。
- `tiles`：`{type,columns?(1..4，默认 3),size?(48..120，默认 104),items:[1..12]}`；
  每项 `{label,detail?,action,vibrate?,active?,enabled?}`，`action` 必填且不能为空，
  按行渲染成方形按钮网格。

除纯展示组件（`text`、`status`、`progress`）和 `list` 的状态项外，所有可交互组件
（`action`、`switch`、`tile`、`tiles.items[]`、带 `action` 的 `list` 动作项）都必须显式填写
非空 `action`，不再有默认 `back`。Rust 核心、手环固件与 NSH 都会拒绝缺少或为空的 `action`。

所有字符串文本（包括 `progress`/`switch`/`list`/`tile`/`tiles` 里对应的
`text`、`label`、`detail`、`value`、`title`）以及页面标题支持 `{{key}}` 占位符；
所有节点及 `list` / `tiles` 的每一项都可选填 `foreground`、`background`、`border`
颜色字段，值为 `#RRGGBB` 或完整的 `{{key}}` 占位符（绑定的字符串值须为 `#RRGGBB`；
`border` 会同时启用 2px 边框），颜色占位符可随 `ui_fill` 实时刷新；
状态字段还可直接绑定布尔/整数填充值：

- `key`：1–24 字节，仅 `A-Z a-z 0-9 _ - .`。
- 值：字符串（UTF-8，最长 255 字节，不能含 NUL）、布尔值，或 0–1,000,000 的整数。
  文本占位符会把布尔/整数转成文本（`true`/`false`/十进制数字）。
- 状态绑定仅接受完整的 `{{key}}` 字符串：`progress.value`、`switch.checked`、
  `tile.active`、`tiles.items[].active`。`enabled`、`min`、`max` 不支持绑定。
- 状态绑定的回退：`switch.checked` / `tile.active` 未提供或类型不符时为 `false`；
  `progress.value` 未提供或类型不符时为 `min`，数值超出 `[min,max]` 时钳制到边界。
- 整个填充 JSON 最长 512 字节（或 `ui_fill_max`）；重复 key 以最后一个为准。
- 手环最多保留 8 组填充值（按最近使用淘汰），重启清空；`DELETE` 同步清除。
- 填充值在每次整页渲染时展开，所以 `page:N` 切页和重新打开页面都会使用最新值。
- 若 `FILL` 对应的模板正在显示，手环会在下一帧重新渲染（保持当前页），实现实时刷新，
  并清除该模板的本地乐观开关/方块状态。
- 颜色字段示例：`{"type":"tile","label":"麦克风","action":"emit:1","background":"{{mic_color}}","border":"#00FF7F"}`，
  配合 `ui_fill {"mic_color":"#FF8800"}` 可动态换色；颜色占位符未提供或不是合法 `#RRGGBB` 时保留默认样式。
- 状态绑定的开关（`switch.checked`）和方块（`active`）点击后会先在本地翻转
  `checked`/`active` 并立即重绘，再执行配置的必填 `action`。
  本地翻转按模板最多缓存 32 个 key（按最近使用淘汰）；该状态不会上报给手机，
  下一次 `FILL` 会以手机端值为准。
- Kairo 页面实现 `on_pause` / `on_resume`：息屏或切到后台只暂停页面并释放 UI 上下文，
  亮屏或返回时用新的 UI 上下文重绘当前模板、当前子页与返回栈，本地交互状态也会保留，
  不会再回到默认的欢迎页；模板被删除后再恢复会显示“页面不存在或已删除”。
  从应用列表重新进入或页面真正关闭后再次打开，则从默认欢迎页开始（展示进度条、
  开关、列表和 Stream Deck 方块组件），可通过欢迎页进入组件 Gallery。

示例：

```json
{
  "title": "{{title}}",
  "pages": [{
    "title": "Kairo",
    "nodes": [
      {"type": "status", "label": "状态", "value": "{{status}}"},
      {"type": "text", "style": "body", "text": "{{message}}"},
      {"type": "action", "label": "振动一下", "action": "vibrate"}
    ]
  }]
}
```

对应的填充值：

```json
{"title":"Kairo 控制台","status":"直播中","message":"B 站直播已开始"}
```

组件示例（进度 + 开关 + 列表 + 2×2 方块网格）：

```json
{
  "title": "Stream Deck",
  "pages": [{
    "title": "控制面板",
    "nodes": [
      {"type": "progress", "label": "电量", "value": 72},
      {"type": "switch", "label": "触感反馈", "detail": "切换时振动", "checked": true, "action": "vibrate"},
      {"type": "list", "title": "状态", "items": [
        {"label": "连接", "value": "{{status}}"},
        {"label": "打开设置", "action": "page:2"}
      ]},
      {"type": "tiles", "columns": 2, "size": 96, "items": [
        {"label": "麦克风", "detail": "开", "action": "emit:1", "active": true},
        {"label": "摄像头", "detail": "关", "action": "emit:2", "enabled": false}
      ]}
    ]
  }]
}
```

状态绑定示例（进度条 + 本地可切换开关 + 高亮方块）：

```json
{
  "title": "{{title}}",
  "pages": [{
    "title": "直播控制",
    "nodes": [
      {"type": "progress", "label": "音量", "value": "{{volume}}"},
      {"type": "switch", "label": "触感反馈", "detail": "点击本地切换", "checked": "{{dnd}}", "action": "vibrate"},
      {"type": "tiles", "columns": 3, "items": [
        {"label": "麦克风", "action": "emit:1", "active": "{{mic}}"},
        {"label": "摄像头", "action": "emit:2", "active": "{{cam}}"}
      ]}
    ]
  }]
}
```

对应填充：

```json
{"title":"直播控制","volume":72,"dnd":true,"mic":true,"cam":false}
```

NSH 的“高级组件（可选）”输入框可直接粘贴 `nodes` 数组；留空则仍使用上面的
正文/状态行/按钮表单，此时按钮动作新增支持 `page:1`–`page:4`。
“实时填充值”支持上述字符串/布尔/整数；若手环未声明 `ui_state`，NSH 与
`kairo-core` 都会拒绝类型化值与状态绑定，并保留旧固件的纯字符串用法。颜色字段要求
`ui_color`，缺失时 NSH 与 `kairo-core` 都会拒绝含颜色字段的模板。

## 手机端语义动作（`crates/kairo-core/src/device.rs`）

- `ui_store`：`{type:"ui_store",id,persist,document}` → 二进制 `STORE` 分片；含颜色字段要求能力 `ui_color`。
- `ui_open`：`{type:"ui_open",id}` → `OPEN`。
- `ui_delete`：`{type:"ui_delete",id}` → `DELETE`。
- `ui_fill`（别名 `ui_fill_put`）：`{type:"ui_fill",id,values:{...}}` →
  二进制 `FILL` 分片；要求能力 `ui_fill`，空对象 `{}` 可用于清空当前填充；
  布尔/整数（0–1,000,000）值要求能力 `ui_state`。含状态绑定的模板上传同样要求
  `ui_state`。
- 通知绑定：`notify` 动作的 `ui` 字段为模板 ID，点击通知动作后跳到该模板。
- 页面事件：模板按钮 `emit:<ID>` 触发 `NOTIFY_EVENT kind=ui id=<模板ID> action=<ID>`，
  经 `DeviceRuntime` 事件队列、Android `RelayManager` 的 `notify.event` 上报。
- 模板 `persist=false` 时仅当前开机有效；`persist=true` 写入模块存储，重启保留。
