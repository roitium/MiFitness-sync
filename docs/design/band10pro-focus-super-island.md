# Band 10 Pro 3.101.043：focus / 超级岛固件调研

Evidence level: **STATIC_RECOVERED**。本文记录对 Xiaomi Band 10 Pro
`xiaomi-band-10-pro-3.101.043` AP 镜像的只读静态分析结果，以及 Canopus
现有代码的接入现状。没有执行真机验证；所有地址都是该镜像的虚拟地址。

## 结论摘要

- 固件 **完整实现了“超级岛/焦点通知”机制**（内部名 `focus`，分 `focus_v1`
  与 `focus_v2`），包含通知卡片、详情页、顶部胶囊/toast、常驻 systray 岛、
  低功耗恢复、提醒和设置开关。
- 当前 **Canopus 没有把该能力暴露/注入出来**：Canopus 管理器只发普通本地通知，
  通知消息的 `flags[1]`（`+0x52`，`is_focus`）保持 0，`+0x54` 的
  `callback_data/user_data` 保持 NULL，SDK 的 `ctx->notify` 也没有 focus API。
- 因而现状是：**固件支持，Canopus 框架层尚未支持**，但可以在 Canopus 目标层
  扩展本地通知结构并构造 focus/user_data 上下文来实现。

## 固件身份与分析约定

| 项目 | 值 |
|---|---|
| Target | `xiaomi-band-10-pro-3.101.043` |
| 镜像 | `data/firmware/3.101.043/vela_ap.bin` |
| SHA-256 | `519307675665e4866d722a8119a98589c397b614ac3294cb87bfc86de45756ec` |
| 文件映射基址 | `0x0c0c0000` |
| 指令集 | Thumb-2，2 字节对齐 |

分析时发现的关键约定：

- 固件里很多字符串/数据指针使用 **alias 地址**：
  `alias = 0x20000000 | VA`。例如字符串 VA `0x0cb9c695` 在字面量池中的值是
  `0x2cb9c695`，搜索引用时必须同时检查原文地址和 alias。
- 函数体后面经常紧跟字面量池；从函数入口线性反汇编到 `pop pc` 之后的内容
  可能是数据。需要用 Ghidra 建立函数边界或按调用图反编译。
- 镜像里有一张函数名字符串表（约 `0x0cd21000` 附近）；`FuncNames` 脚本可把
  这些名字与代码中的 alias 字面量对应回函数入口。下文同时给出恢复出的内部
  名字和实际地址。

## 数据模型

### 1. 通知消息回调和 is_focus 标记

Band 10 Pro 3.101.043 的本地通知消息结构为 88 字节。与超级岛相关的字段：

| 偏移 | 含义 |
|---:|---|
| `+0x50` | `start_reminder` |
| `+0x51` | `flags[0]` |
| `+0x52` | `flags[1]`，焦点通知标记 `is_focus` |
| `+0x54` | `callback_data` / `user_data`，指向 16 字节 phone/focus 上下文 |

参考 Canopus 现有定义：
`canopus/manager/target/lvgl_v8/canopus_manager_target_lvgl_v8.c:3241`
以及
`canopus/targets/xiaomi-band-10-pro-3.101.043/generated/canopus_veneer.h:101`
（生成头里 `+0x52` 名为 `flags_82`，`+0x54` 名为 `callback_data`）。

### 2. 16 字节 user_data 上下文

固件在多个路径里把通知的 `user_data` 解释为 16 字节上下文：

| 偏移 | 含义 |
|---:|---|
| `+0x00` | `phone_data` |
| `+0x04` | `focus_v1` 对象指针 |
| `+0x08` | `focus_v2` 对象指针 |
| `+0x0c` | `phone_active` |
| `+0x0d` | `focus_version`：0 普通通知，1 v1，2 v2 |

清理函数 `0xc521dc0`（对应名字 `notifications_free_focus_data`）会按
`focus_version` 分支：

- `==2` 且 `focus_v2 != NULL` 时，先释放 v2 内多个字符串指针
  （`+4/+8/+0x18/+0x28/+0x38/+0x48`；若 `+0x5c != 0`，再释放
  `+0x60/+0x70/+0x80/+0x90/+0xa0`），释放 v2 对象本身并把 `+8` 置 0；
- `==1` 且 `focus_v1 != NULL` 时，按 v1 结构释放内部字符串和对象，把 `+4`
  置 0。

**生命周期注意事项**：通知列表的复制/提醒路径会借用这个 `user_data` 指针，
不会替本地通知自动分配它；Band 11 的崩溃修复记录也验证了提醒路径会无条件
读取 `user_data+0x0d`。因此本地通知如果走焦点/提醒路径，必须准备一个可写的
常驻上下文；同时应确认 v2 内指针在通知删除时由谁释放（优先复用固件的
`notifications_set_focus_v2_data`，见下文）。

### 3. focus_v2 对象（0xc4 = 196 字节）

设置函数 `FUN_0c5239fc`（名字表 `notifications_set_focus_v2_data`）接收
`(user_data_context, raw_focus_v2)`：

1. 记录 `focus_v2` 日志并检查参数；
2. 分配 `0xc4` 字节并对 `raw_focus_v2` 做 `memcpy`；
3. 对字符串字段逐个 `strlen` + `malloc` + `memcpy` 深拷贝；
4. 把新对象指针写入 `context+8`，成功返回 `1`，失败返回 `0`。

已从该函数、清理函数和 UI 反编译确认的字段：

| 偏移 | 类型 | 含义/日志名 |
|---:|---|---|
| `+0x00` | `uint8` | `scene`；UI 据此选择场景绘制 |
| `+0x04` | `char*` | `ticker`，顶部胶囊优先显示的滚动/短文本 |
| `+0x08` | `char*` | `basic_info.title.chars` |
| `+0x18` | `char*` | `basic_info.sub_title.chars` |
| `+0x28` | `char*` | `basic_info.content.chars` |
| `+0x38` | `char*` | `sub_content`（日志 `focus v2 sub_content chars`） |
| `+0x48` | `char*` | `basic_info.special_title.chars`（胶囊标签） |
| `+0x5c` | `uint8/bool` | 是否带 `hint_info` 区块 |
| `+0x60` | `char*` | `hint_info.title.chars` |
| `+0x70` | `char*` | `hint_info.sub_title.chars` |
| `+0x80` | `char*` | `hint_info.content.chars` |
| `+0x90` | `char*` | `hint_info.sub_content.chars` |
| `+0xa0` | `char*` | `hint_info.special_title.chars` |
| `+0xb4` | `uint8` | 导航/进度相关值（UI 进度环读取，和 `+0xb6` 配合；具体语义未完全确认） |
| `+0xb6` | `uint8` | `progress`，日志 `focus v2 progress` |
| `+0xbc` | `uint8` | `has_updatable` |
| `+0xbd` | `uint8` | `updatable` |
| `+0xbe` | `uint8` | `has_sequence` |
| `+0xc0` | `uint32` | `sequence` |

日志字符串（字符串表地址）：

```text
0x0cb9cc30  focus v2 scene =%d
0x0cb9cc50  focus v2 sequence =%lu
0x0cb9cc74  focus v2 has sequence =%d
0x0cb9cc9c  focus v2 updatable =%d
0x0cb9ccc0  focus v2 has updatable =%d
0x0cb9cce8  focus v2 progress =%d
0x0cb9cd20  focus v2 ticker =%s
0x0cb9cd40  focus v2 basic_info.title.chars =%s
0x0cb9cd70  focus v2 basic_info.sub_title.chars =%s
0x0cb9cda4  focus v2 basic_info.content.chars =%s
0x0cb9cdd8  focus v2 sub_content chars =%s
0x0cb9ce04  focus v2 basic_info.special_title.chars =%s
0x0cb9ce3c  focus v2 hint_info.title.chars =%s
0x0cb9ce6c  focus v2 hint_info.sub_title.chars =%s
0x0cb9cea0  focus v2 hint_info.content.chars =%s
0x0cb9ced0  focus v2 hint_info.sub_content.chars =%s
0x0cb9cf04  focus v2 hint_info.special_title.chars =%s
```

说明：`+0x00..+0xc3` 中还有场景专属的标量/颜色/时间字段尚未逐个命名；上表是
静态分析中能从设置、清理或 UI 路径直接对应出来的部分。后续做最小 PoC 时应
先用零初始化对象，只填必要字符串和 `scene`，再按场景补字段。

### 4. focus_v1 / 兼容路径

- 设置函数：`FUN_0c52364c`（名字表 `notifications_set_focus_v1_data` @
  `0x0c52364c`），对象约 `0x20` 字节；日志包含 `focus_v1 data style =%d`、
  `sequence`、`updatable`、`progress`、`title/content/desc chars` 等。
- 旧版 UI 按 `style` 分支：`style` 1/2 走普通基础卡片；`style` 3 走导航/出行
  （car 资源、蓝色进度环）；其他 style 走外卖/配送（eat/people 资源、黄色
  进度环）。`v1` 样式中 `style 3/4` 进入常驻 systray 逻辑（由 UI 分支归纳）。
- 新功能应优先做 `focus_v2`；`v1` 可作为兼容参考。

## 通知接收与分发入口

固件里负责解析手机通知协议的大函数入口是 `0xc5245b0`（Ghidra 新建函数后
大小约 2236 字节，内部包含原名 `handle_focus_msg_separately`、
`analyze_phone_send_message`、`parsing_protobuf` 等的日志锚点）：

- 事件消息 `type == 7`（偏移 `+0x18` 的第 0 字节）时：
  - subtype 0：单条/批量通知插入，读取焦点字段并构造通知的 user_data；
  - subtype 1：移除/忽略通知列表；
  - subtype 6/7/15：振动、快捷回复、图标等辅助操作。
- 通知插入辅助函数 `FUN_0c523fb8` 日志：
  `has_focus = %d, style = %u; has_focus_v2 = %d, scene = %u`
  （字符串 `0x0cb9d014`），之后按 `has_focus` / `has_focus_v2` 调用
  `notifications_set_focus_v1_data` 或 `notifications_set_focus_v2_data`。
- 其他入口/回调名字锚点：
  - `update_focus_resident`、`handle_push_focus_resident` → `0xc522698`
  - `push_focus_resident` → `0xc522410`
  - `pop_focus_resident` → `0xc522350`
  - `focus_msg_dot` → `0xc522524`
  - `is_focus_message_update` → `0xc5258e0`
  - `notifications_mark_has_unread_msg` → `0xc52560c`
  - `notifications_free_focus_data` → `0xc521dc0`
  - `notifications_set_focus_v2_data` → `0xc5239fc`
  - `notifications_set_focus_v1_data` → `0xc52364c`

日志字符串到代码字面量池的映射（调试/下断点用）：

```text
0xc5245a8  handle focus data null error
0xc52459c  update message focus v2 earlier need ignore
0xc5245ac  update message focus v1 earlier need ignore
0xc5245a4  update message focus v2: %s
0xc5245a0  update message focus v1: %s
0xc524f74  handle focus message separately
0xc524c7c  handle list focus message separately
0xc525330  pop systray focus uid %llu
0xc52533c  systray pop: ignore cb
0xc5256b0  systray push: normal case
0xc5256ac  systray pop: low power or dont show
0xc5256a8  systray pop: no message
0xc5227a0  update systray focus uid %llu
0xc5227ac  push systray focus uid %llu
0xc5227c0  systray push: focus message
0xc5228e8  enter lowerpower pop focus resident
0xc5228c8  systray pop: lowpower end
0xc5228d4  exit lowerpower recover focus resident
0xc5228e0  systray push: lowpower end
```

## UI 行为与场景映射

### 顶部胶囊 / toast（超级岛外观）

- `FUN_0c52a4f8` 包含 `create_focus_toast_ui`、`create_notification_toast_ui`
  和 `ntf_toast_event_cb` 的日志锚点；它处理通知 toast 事件。
- 普通通知走圆角卡片 + 多消息计数文案（`%d_unread_message(s).notify`、
  `notify.notify`、`default_small.bin`）。
- 焦点通知走深色胶囊分支（颜色约 `0x333333`/`0x444444`、圆角 `0x7fff`），
  并调用 `draw_focus_toast_ui`（`0xc52fbdc`）。该函数：
  - 从 `user_data` 检查 `focus_version`，读取 `focus_data`/`focus_data_v2`；
  - v2 优先显示 `ticker`（若有效），否则显示 `basic_info.title`；v1 使用
    `focus_data->title/content` 字符串；
  - 图标来自通知的图标字段（消息 `+0x20` 经 `0xc522f94` 处理），并把胶囊
    容器放到屏幕顶部。
- 相关字符串锚点：`0xcb9f300 user_data->focus_data_v2`、
  `0xcb9f318 focus version err!`（出现在 `0xc52a4e4` / `0xc52fd70`）、
  `0xcb9ed6c enter focus message notification!`。

### 消息列表卡片

`draw_notifications_message_item`（`0xc52c2b0`）内联了 v1/v2 卡片绘制：

| focus_v2 `scene` | 绘制分支 | 典型内容/资源 |
|---:|---|---|
| `0`（其他默认） | `draw_focusv2_calendar_message_page`（日志锚点 `0xc52cf48`） | 日历/通用日程：title、content、hint |
| `1` | `draw_focusv2_navigation_message_page`（`0xc52d308`） | 导航/出行：`car.bin`、进度环（`+0xb4/+0xb6` 读取值） |
| `2` | `draw_focusv2_ticket_message_page`（`0xc52db40`） | 票务/行程：标题、时间/内容、sub_content、hint；不用 car/eat 资源 |
| `3` | `draw_focusv2_express_message_page`（`0xc52d7b4`） | 外卖/配送：`eat.bin`、people 图标、进度/时间 |

v1 风格映射：`style 1/2` 基础布局；`style 3` 导航/出行（car、蓝进度环）；
其他 style 外卖/配送（eat/people、黄进度环）。v2 卡片读取的字符串位置与
`focus_v2` 结构一致（如 title `+0x08`、content `+0x28`、sub_content `+0x38`、
hint 区块 `+0x60..+0xa0`；不同场景会取不同子集）。

### 详情页

- 入口 `draw_focus_message_detail`（`0xc52e258`），v1/v2 按版本分派。
- v2 `scene == 2` 调 `0xc52bdc4`（ticket detail，日志锚点 `0xc52c148`），
  显示 `special_title` 胶囊标签、标题、内容、hint 等。
- v2 `scene == 1` 走 navigation detail（日志锚点 `0xc52e974/0xc52e97c`）：
  `track.bin` 地图资源、进度环、progress 类型字段。
- v2 `scene == 3` 走 express detail（`special_title +0x48` 胶囊标签等）。
- 其他 scene 走 calendar/generic detail。
- v1 详情显示时间、标题、内容、进度条；进度条 `type == 2` 与 `type == 1`
  使用两套样式。

### 常驻 systray 岛 / 低功耗

- `push_focus_resident`（`0xc522410`）负责把焦点消息推入常驻 systray 岛；
  `pop_focus_resident`（`0xc522350`）负责移除；`update_focus_resident`
  与 `handle_push_focus_resident`（`0xc522698`）负责更新/恢复。
- 另有 `focus_msg_dot`（`0xc522524`）处理焦点红点/提示状态。
- 低功耗切换路径有明确日志：进入低功耗时
  `enter lowerpower pop focus resident`，退出后
  `exit lowerpower recover focus resident`；相应字符串在
  `0x0cb9c6b4` / `0x0cb9c708`。
- 不是所有焦点通知都会常驻：静态 UI 分支显示常驻路径主要覆盖 v1 的
  `style 3/4` 类以及 v2 的高优先级出行/导航场景（至少包括 `scene 1/2` 分支；
  具体真机行为还需验证）。
- 另外还有 `0xc659e64`、`0xc65b274` 附近的 push/pop systray 调用点（日志
  `push/pop systray focus uid %llu`），可能对应其它系统事件/页面生命周期入口。

### 提醒与腕上显示

- `start_new_reminder focus` 日志字符串在 `0x0cb9ec30`（代码字面量
  `0xc52b8cc`），说明焦点消息有独立的提醒启动路径。
- 提醒/toast 路径会读 `user_data+0x0d` 并进一步访问 focus 数据；如果本地通知
  的 `user_data` 为空或结构不完整，存在空指针/野指针崩溃风险。Canopus 的
  Band 11 修复记录已经针对过同类问题，Band 10 Pro 实现时应沿用常驻可写
  user_data 的原则，并先用 `start_reminder = 0` 验证展示链路。

## 设置开关

设置初始化函数 `0xc54cabc` 读取全局设置结构体（`*DAT_0c54cb7c`，7 个状态字节）
并持久化：

| 设置结构偏移 | 持久化 key | 默认值 |
|---:|---|---:|
| `+0` | `persist.red_dot.switch`（`0x0c54cb98`） | 1 |
| `+1` | `persist.notifications_auto_screen`（`0x0c54cb8c`） | 0 |
| `+2` | `persist.hang_wrist_notify_status`（`0x0c54cb94`） | 1 |
| `+3` | `persist.notifications_only_lock`（`0x0c54cb90`） | 0 |
| `+4` | `persist.sync_phone_distrub_state`（`0x0c54cb9c`） | 1 |
| `+5` | `FUN_0ca99de4()` 读取的值 | — |
| `+6` | `persist.focus_notify`（`0x0c54cba0`） | 1 |

设置函数 `FUN_0c54cc10(case, bool)`（`0xc54cc10`）映射：

- case 1 → byte `+3`（`0x0c54cd04`）
- case 2 → byte `+2`（`0x0c54cd08`）
- case 3 → byte `+1`（`0x0c54cd0c`）
- case 4 → byte `+4`（`0x0c54cd10`）
- case 5 → byte `+6`，即 `persist.focus_notify`（`0x0c54cd14`）
- case 0 → byte `+0`（`0x0c54cd18`）
- case 7 → byte `+5`，调用 `FUN_0ca99dc8`

焦点通知开关本身：

- 设置项文案：`show_focus_notify.settings`（`0x0cbad964`）与提示文案
  `focus_notify_tips.settings`（`0x0cbad980`）；设置项读取
  `persist.focus_notify`。
- 设置页面构建/文案渲染函数 `0xc568418`（字符串字面量池在
  `0xc5685f0..0xc56861c`，其中回调指针 `0xc56860c = 0xc5683d9`，即 Thumb
  入口 `0xc5683d8`）。
- 切换回调 `0xc5683d8` 调用 `FUN_0c54cc10(5, state)` 更新并持久化。
- 页面初始化回调 `0xc5688e6` 把状态置 1，调用 `FUN_0ca72494(2)`、
  `FUN_0c54cc10(5, *state)` 并刷新 UI；页面入口包装 `0xc568620` 调用
  `0xc568418`。

**实现时注意**：静态检查时发现 `0xc568418` 在读取 `persist.focus_notify` 时
使用的默认值参数为 0，而 `0xc54cabc` 初始化时为 1；二者可能是不同调用场景
（例如读取“用户显式值” vs 全局初始化），接入前建议用真机确认开关状态与
是否门控本地/手机焦点通知的展示。

## Canopus 当前代码现状

1. **本地通知封装**：
   - Band 10 Pro 的生成头 `canopus_veneer.h` 把消息 `+0x52` 命名为
     `flags_82`，`+0x54` 命名为 `callback_data`。
   - `manager/target/lvgl_v8/canopus_manager_target_lvgl_v8.c` 的
     `struct firmware_notification_message`（约 3241 行）包含 `flags[3]`
     和 `user_data`，但 `target_notify()` 只设置 `uid/source/title/body/icon/
     button_text/start_reminder`，其余全部先清零；因此 `is_focus = 0` 且
     `user_data = NULL`。
   - 该文件顶部已经记录了 Band 11 上提醒路径无条件读
     `user_data->focus_version` 的崩溃修复：Band 11 使用
     `struct band11_notification_context`（16 字节，`focus_v1/focus_v2`
     全为 NULL）来保证普通本地通知安全；这是实现 focus_v2 时可以沿用的
     常驻上下文思路，但 Band 10 Pro 目标还需要单独定义/挂载自己的结构。
2. **SDK/服务层**：
   - `sdk/c/canopus_services.h` 的 `ctx->notify` 只有普通通知/弹窗能力，
     文档和代码中没有 `focus_v1/focus_v2`/超级岛字段或 API。
   - 仓库中与 `focus_v2` 相关的现有引用只出现在 Band 11 的通知上下文注释和
     `canopus_manager_target.c` 的 `struct band11_notification_context` 定义，
     没有可调用的焦点通知实现。
3. **固件侧可复用入口**：
   - 如果绕过手机协议、从 Canopus 本地通知直接注入，需要设置通知消息的
     `flags[1]=1`、`user_data=&context`，并准备 `focus_version=2` 的
     `focus_v2` 对象；或调用固件的 `notifications_set_focus_v2_data`
     （`0x0c5239fc`）让固件按标准方式分配/深拷贝 v2 对象。
   - 由于 `notifications_free_focus_data` 会释放 v2 内部字符串及对象，必须先
     确认为本地注入分配的所有权边界：优先让固件 setter 分配，不要把指向
     临时/静态字符串的 v2 直接交给会被固件释放的字段。

## 建议的后续接入步骤

1. **最小 PoC（先不常驻、不提醒）**：
   - 在 Band 10 Pro 本地通知路径中保留静态 16 字节 context；
   - 通过 `notifications_set_focus_v2_data`（地址 `0x0c5239fc`，若符号导出/
     可调用性确认）填充 `focus_v2`，先试 `scene=0`（日历）最小字段；
   - 插入通知时设 `flags[1]=1`、`user_data=&context`、回调保持 NULL，
     `start_reminder=0`；
   - 观察通知列表、顶部 toast、详情页是否正常，结束后验证删除通知不会
     重复释放/崩溃。
2. **扩展场景**：依次验证 `scene=3`（express/eat）、`scene=1`
   （navigation/car + progress）、`scene=2`（ticket），补齐资源与
   `progress/+0xb4/+0xb6/special_title` 等字段。
3. **启用提醒/常驻**：再测试 `start_reminder=1`、常驻 systray push/pop、
   低功耗恢复、以及 `persist.focus_notify` 开关门控。
4. **接入 Canopus API**：在管理器/服务层扩展通知请求结构（scene/style、
   focus_version、字符串/进度/更新状态等），并给模块暴露受控 API；注意
   通知消息 88 字节结构在 Band 10 Pro 与 Band 11 的偏移差异。

## 尚未确认/真机待验证

- `focus_v2` 中 `+0x00..+0xc3` 的剩余场景专属字段（时间区间、颜色、
  车辆/配送进度类型、图标/应用类别等）尚未逐个命名。
- 本地注入时 `focus_v2` 对象和字符串的 free/ownership 路径：必须确认
  通知删除、列表克隆、提醒结束分别由谁释放，避免 double-free/leak。
- `persist.focus_notify` 对本地注入焦点通知的实际门控条件，以及默认值在
  不同设置路径中的差异。
- 常驻岛除了 v1 style/ v2 scene 外，是否还依赖 `phone_active`、
  通知 uid 来源、系统低功耗状态或应用类别。
- 以上全部为静态分析结果，尚无真机截图/稳定性验证。

## 快速索引

| 功能 | 地址/字符串 |
|---|---|
| 通知消息 is_focus / user_data | 消息 `+0x52` / `+0x54` |
| 16 字节上下文布局 | `+0x00 phone_data, +0x04 focus_v1, +0x08 focus_v2, +0x0c phone_active, +0x0d focus_version` |
| user_data/focus 清理 | `0x0c521dc0` |
| focus_v2 设置/深拷贝 | `0x0c5239fc` |
| focus_v1 设置 | `0x0c52364c` |
| 手机消息分发大函数 | `0x0c5245b0` |
| 通知插入焦点分支 | `0x0c523fb8` |
| systray resident push/pop/update | `0x0c522410` / `0x0c522350` / `0x0c522698` |
| toast/dispatcher | `0x0c52a4f8`；胶囊绘制 `0x0c52fbdc` |
| 列表卡片 | `0x0c52c2b0` |
| 详情页 | `0x0c52e258`；ticket `0x0c52bdc4` |
| 设置初始化/开关 setter | `0x0c54cabc` / `0x0c54cc10` |
| 设置页面/切换回调 | `0x0c568418` / `0x0c5683d8` / `0x0c5688e6` |
| 持久化设置 key | `persist.focus_notify`（默认 1） |
| Canopus 本地通知封装 | `canopus/manager/target/lvgl_v8/canopus_manager_target_lvgl_v8.c:3241` |
| Canopus Band10 消息结构 | `canopus/targets/xiaomi-band-10-pro-3.101.043/generated/canopus_veneer.h:101` |
