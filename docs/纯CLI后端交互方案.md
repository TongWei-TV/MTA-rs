# mta-rs 纯 CLI 后端交互方案（单仓多前端架构）

> 状态：设计基线（2026-12-18）；CLI 已按本文件的 Event/Command 契约实现，实际行为以当前 `mta-rs-cli` 代码为准。
> 目标：项目整体改名 `mta-rs`（目录 `mta-rs/`、crate `mta-rs-*`、单二进制 `mta-rs`、配置/D-Bus/systemd 标识符全部统一）；**一个仓库、一个分支，同时提供多个前端**：CLI（默认）与 GTK（可选）。
> **架构决策变更（2026-12-18）**：放弃原"切 `mta-rs-gtk` 分支"方案，改为**单仓多前端**——后端只有一份，CLI 与 GTK 是同一组 `Event`/`Command` API 的两个消费者；任何第三方也能按同一契约实现新 GUI 前端（Qt/egui/Web/TUI），无需改后端、无需分支同步。
> 原则：**后端逻辑（协议/状态机/传输）零改动**；改名是机械替换，前端只是把 Event/Command 通道接到各自的 UI 上。

## 0. 为什么不用分支（原方案的问题）

原方案把 GUI 切到 `mta-rs-gtk` 分支，master 只留 CLI。实测分析后发现：

- 后端 crate 早已零 GUI 依赖（core/io/receiver/sender/两个 helper 的 Cargo.toml 无任何 gtk/gio/glib/adwaita）；
- 后端对外只暴露纯 `Event`/`Command` 通道（`events.rs` 注释明确写了 CLI 与 GTK 双消费者设计）；
- 因此**根本不需要分支**——同一份代码就能编译出 CLI 和 GUI 两个成果；
- 分支方案反而要维护两份后端代码、每次后端改动都手动 merge/cherry-pick 到 GUI 分支，既繁琐又有"同步遗漏导致 GUI 用旧后端"的隐蔽风险。

单仓多前端的收益：
1. **后端一份**：修 bug 只改一次，所有前端立即受益；
2. **换 GUI 框架方便**：任何人按 §4 的"前端接入契约"写新前端 crate 即可，不动后端；
3. **按需编译**：`cargo build -p mta-rs-cli` 得纯 CLI，`cargo build -p mta-rs-gtk` 得 GUI，互不强制。

## 1. 现状与可行性

### 1.1 后端已经与界面解耦

| 证据 | 说明 |
|---|---|
| `core/io/receiver/sender` 四个 crate 的 `Cargo.toml` 无 gtk/gio/glib/adwaita 依赖 | 后端完全不依赖 GUI |
| `receiver-lib / sender-lib` 均 `pub use service::{Command, Config, Event}` / `{Event, SendJob}` | 对外只暴露 Event/Command 通道 |
| `mta-rs-io/src/events.rs` 注释明确：`async_channel` 让 GTK 侧 `recv().await`、CLI 侧 `recv_blocking()` 都能用 | 通道本身就是双前端设计 |
| 已有 `receive` / `capture` / `send_capture` 三个 CLI bin 直接驱动 service | 纯 CLI 后端已跑通 |

### 1.2 现有 CLI 的不足

- `receive`：广播/GATT/下载全通，但 `Config.auto_accept = true` 写死，**没有 y/n 交互**；
- `send_capture`：采集专用——文件路径写死（`CAPTURE_FILE`）、目标靠扫第一个 "meizu" 设备、提示写死，**不是通用发送工具**；
- `install-user.sh` 装的是 GUI 二进制 `mta-rs`，无 GUI 后需改装 CLI。

## 2. 纯终端操作方式（目标形态）

### 2.1 命令（单二进制 + 子命令）

**一个二进制 `mta-rs`，带子命令；不带子命令 = 接收模式（与已安装版本的"启动即待机接收"行为一致）**：

```bash
mta-rs [--dir <目录>] [--name <设备名>] [--auto-accept] [--encrypt]   # 无子命令 = receive（默认）
mta-rs receive [同上参数]                                            # 显式别名，等价
mta-rs send <文件...> [--device <名字或地址>] [--ap-emulation]
mta-rs config <list|get|set|autostart> [键 [值]]
mta-rs reset-bluetooth
mta-rs --help / --version
```

- 各模式互斥（每次进程只做一件事），无并发状态冲突；
- 无子命令 与 `receive` 完全等价：都是启动广播/GATT 常驻待机 + stdin y/n 交互（见 §3.1）；
- `mta-rs receive` = 默认模式的显式别名，方便脚本里写清楚；
- `mta-rs send` = 基于 `send_capture.rs` 改写的通用发送（见 §3.2），**不带 `--device` 时自带扫描 + 交互式选机**，因此不再单列 `scan` 子命令；
- 单二进制优势：一套安装路径、一个 man/--help 入口、setcap 只给一个文件（P2P GO 需要 CAP_NET_ADMIN）；
- 实现位置：新建 `crates/mta-rs-cli/src/main.rs`（一个 bin），依赖 `mta-rs-{core,io,receiver,sender}` 四个 lib crate，内部按子命令分发到各 service；旧 `receive` bin 保留作诊断工具（不被安装）；`capture`/`send_capture` 已移到独立工程 `mta-rs-capture/`，不加入主 workspace 构建。

### 2.2 接收端终端会话示例

```
$ mta-rs --dir ~/下载/MTAShare        # 等价于 mta-rs receive --dir ...
[10:30:01] 适配器 hci0 (C0:B5:D7:59:0F:D0)，广播已启动
[10:30:01] 设备名 MTA-Debian；手机：蓝牙 → 互传 → 点 MTA-Debian → 发送
[10:30:01] 输入 y 接受 / n 拒绝；Ctrl-C 立即断开发送端并清理后退出

[10:30:45] [REQ] task=12345 文件 2 个，共 3,245,678 字节
              1. IMG_20261218.jpg (3,200,000 字节)
              2. note.txt (45,678 字节)
接受? [y/N] (120s 内不输入=拒绝本次传输，服务继续待机，手机可重发) y
[10:30:49] [DL] 20% · 649,135 / 3,245,678 字节
[10:30:50] [DL] 100%
[10:30:50] [OK] 已保存 2 个文件：~/下载/MTAShare/IMG_20261218.jpg, ~/下载/MTAShare/note.txt
```

- **广播/GATT 常驻，无超时**：启动后一直可接收，手机随时可发（与当前已安装版本行为一致）；
- **超时只针对单次传输的 y/n 询问**：手机发来文件 → `SessionEvent::Request` → 打印清单 → stdin 读一行 → `Command::Decide{task_id, accept}`；若用户不回应，仅这**一次请求**被拒绝，服务继续待机，手机可再发一次；
- 进度/结果由 `SessionEvent::{Progress,Saved,Failed,Incomplete,PeerTerminated}` 直接打印；
- 传输中按 `c` + 回车 → `Command::CancelTransfer{task_id}`（只取消当前传输）；
- Ctrl-C → `Command::ForceShutdown`（立即断开 BLE、取消传输、注销广播/GATT 后退出；CLI 不走优雅关闭）；
- y/n 不回应时**完全沿用后端 `ASK_TIMEOUT=120s`**（CLI 不设本地超时、不主动回拒绝），由后端 `DecisionHub::ask()` 兜底按拒绝处理；只影响这一次请求，**不停止广播/GATT**，手机可重发。

### 2.3 发送端终端会话示例

**交互式选设备（`--device` 省略）**：

```
$ mta-rs send ~/Pictures/a.jpg
扫描设备（8s）…
  [1] 童炜的Redmi   FC:D9:...   RSSI=-48
  [2] 童炜的魅族    4C:08:...   RSSI=-76
请选择设备编号（直接回车=1，60s 内不输入则取消发送）: 1
选中：童炜的Redmi (FC:D9:...)
[10:32:10] 建 P2P GO…  SSID=DIRECT-91-MTA-Debian PASS=xxxx freq=5180
[10:32:12] BLE 已写凭据，等手机接收界面连接…
[10:32:15] 手机已连，发送 sendRequest…
[10:32:16] [OK] 手机已保存，status type=1
```

**显式指定（`--device <名字或地址子串>`）**：跳过交互，扫描后自动按子串匹配（匹配多个或非交互环境报错要求更精确）。

选机规则：

- 扫描 8s → 按名字去重（BLE 随机地址会变，同名归并取 RSSI 最高的地址）→ 按 RSSI 降序列出；
- 交互选择：**超时（60s）不自动选第一台，而是取消发送、退出（不建 P2P GO、不写凭据）**；空列表同样直接取消退出；
- 非交互环境（stdin 不是 tty，如管道/CI）：必须给 `--device`，否则报错退出；
- 这部分只是 `mta-rs send` 前端薄壳（得到 `FoundDevice` 的方式），构造 `SendJob` 与调 `service::spawn` 不变，**对 GUI 接口零影响**。

- 进度来自 `mta-rs-sender::Event::{Preparing,WaitingReceiver,RequestSent,Progress,Completed,...}`；
- 发送中 Ctrl-C → CLI 只调用一次后端 `SendControl::send_cancel()`：置位取消；活动 WSS 会话发 `status type=3 reason="user refuse"` 并确认写出，不等待文件发送完成，随后由 `send_cancel` 立即调用 `cleanup` 释放 P2P/AP 分组与 BLE。CLI 不自行实现清理逻辑；
- 发送完成后不自动退出：提示“是否结束本次任务？[Y/n]（n=继续发送，Ctrl-C=清理并退出）”。本次 BLE 连接由后端在任务结束时清理；输入 `n` 回到选机流程，不复用已完成会话的蓝牙连接。

## 3. 实现映射（复用现成 API，不改后端）

### 3.1 `receive` 子命令模块（原 `receive.rs` 逻辑迁入 CLI bin）

| 现成 API | 用法 |
|---|---|
| `Config{ download_dir, auto_accept:false, device_name, encrypt_receive }` | 从命令行参数填充 |
| `service::spawn(config, events_tx, cmd_rx)` | 原样调用 |
| `Event::Session(SessionEvent::Request{task_id,files,total_size})` | 打印清单，stdin 读 y/n |
| `Command::Decide{task_id, accept}` | 用户的 y/n 回传 |
| `Command::CancelTransfer{task_id}` | 传输中按 c |
| `Command::ForceShutdown` | Ctrl-C（立即清理，CLI 不走优雅关闭） |
| `SessionCtl.ask: AskFn`（`events.rs:72`） | **备选**：也可把 stdin 询问做成 AskFn 注入，但 `Command::Decide` 路径已通，优先用它，避免第二条询问路径 |

改动量：约 50 行（参数解析 + stdin 循环分支）。

### 3.2 `send` 子命令模块（基于 `send_capture.rs` 改写，逻辑迁入 CLI bin）

| 现成 API | 来源/用法 |
|---|---|
| `mta_rs_io::scan::spawn_scan(Duration)` / `ScanMessage` | 扫设备（`send_capture.rs:find_device()` 可直接抄） |
| `FoundDevice{name,address,rssi,...}` | 选中目标 |
| `SendJob{device,files,sender_name,ap_p2p_emulation,cancel}` | 构造（`send_capture.rs:65-71`） |
| `mta_linux_sender::service::spawn(job, tx)` | 启动发送 |
| `Event::{Preparing,WaitingReceiver,RequestSent,Progress,Completed,Rejected,Incomplete,Cancelled,Failed,Finished}` | 打印进度/结果（`send_capture.rs:78-105` 的事件循环可复用） |
| `Arc<AtomicBool>` cancel | Ctrl-C 时置位（GUI 的 send_panel 就是这么做的） |

改动量：约 130-160 行（参数解析 + 扫描选机含交互式列表/去重/超时取消 + 事件循环），无新协议逻辑。选机交互细节见 §2.3。

### 3.3 `install-user.sh` 调整

- 删：GUI 二进制 `mta-rs` 构建/安装、图标/desktop/D-Bus GUI service 安装、托盘提示、旧 GUI 清理（约 50 行）；
- 增：`cargo build --release -p mta-rs-cli`（单 bin `mta-rs`），安装为 `~/.local/bin/mta-rs`；
- 保留：`setcap`（CLI 建 P2P GO 仍需 CAP_NET_ADMIN）、**两个 root helper 原样保留**（见 §3.5）。

### 3.4 设置模块迁移（关键：从 GTK crate 搬到 core）

**现状问题**：用户配置 `Config`（download_dir / auto_accept / encrypt_receive / autostart / device_name / auto_resend_credentials / shutdown_timeout_secs / ap_p2p_emulation / adv_brand / log_level）目前定义在 `mta-rs-gtk/src/config.rs`，且用 `glib::user_config_dir()` 等 5 处 glib 路径函数。无 GUI 后 CLI 无法使用它。

**做法**：把 `config.rs` 搬到 `mta-rs-core/src/config.rs`，**去掉 glib 依赖，改纯 std 实现**：
- `config_dir()` = `XDG_CONFIG_HOME`（缺省 `~/.config`）/ `mta-rs`；
- `downloads_dir()` = `XDG_DOWNLOAD_DIR`（缺省 `~/下载` 或 `~/Downloads`）/ `MTAShare`；
- `autostart_path()` = `XDG_CONFIG_HOME/autostart/io.github.mta-rs.MtaRs.desktop`；
- **D-Bus / systemd 标识符全改为 mta-rs**：服务名 `io.github.mta-rs.P2PHelper` / `io.github.mta-rs.BluetoothReset`，unit `mta-rs-p2p-helper.service` / `mta-rs-bt-helper.service`，二进制 `/usr/local/bin/mta-rs-{p2p,bt}-helper`（helper crate 的 `data/*.service` 与两个 install-helper.sh 同步替换）；
- **配置迁移链**：旧 `mta-receive` → `mta-linux` → `mta-rs` 三级自动迁移（保留现有 mta-receive 迁移逻辑，再加 mta-linux→mta-rs），避免历史用户配置丢失；
- **旧系统服务清理**：安装脚本需提示用户手动 `systemctl disable --now mta-linux-{p2p,bt}-helper` 并删除 `/etc/systemd/system/mta-linux-*.service` 与 `/usr/local/bin/mta-linux-*`（新脚本不自动删旧服务，避免误删他人服务）；
- `LogLevel` 枚举一并搬走。

**两前端共享**：mta-rs-gtk crate 的 `settings.rs`/`lib.rs` 把 `use crate::config` 改为 `use mta_rs_core::config`；配置文件路径不变（`~/.config/mta-rs/config.json`），两边互认。后端零改动（core 只是多了个纯数据模块）。

### 3.4.1 资源目录与品牌映射 JSON 化

现状问题：品牌映射（`brand_to_type`/`brand_name`/`brand_icon_file`/`BRAND_CHOICES`）全部写死在 `mta-rs-core/src/brand.rs`，品牌图标放在 `mta-rs-gtk/data/icons/brands/`——新增品牌要改代码 + 重新编译，图标应迁到共享资源目录供两前端使用。

**统一资源目录 `mta-rs/resources/`（项目根，两前端共用）**：

```
mta-rs/
  resources/
    brands.json                 # 品牌清单 + 映射规则（唯一数据源）
    icons/brands/device_*.png   # 品牌图标（从 gtk/data 移来）
    icons/app-icon.svg, tray-*.svg, tray-*.argb   # GUI 图标（GTK 前端用）
```

**`brands.json` 数据结构**（`ids` = 该品牌用于 adv 声明的 brand id，单值，也是扫描时的精确匹配项；`ranges` = 识别用的 ID 段）：

```json
{
  "brands": [
    { "name": "未知",   "icon": "device_default.png", "ids": [0],  "ranges": [],       "selectable": true },
    { "name": "魅族",   "icon": "device_meizu.png",   "ids": [50], "ranges": [[50,59]], "selectable": true },
    { "name": "小米",   "icon": "device_xiaomi.png",  "ids": [30], "ranges": [[30,39]], "selectable": true },
    { "name": "Redmi",  "icon": "device_redmi.png",   "ids": [31], "ranges": [],       "selectable": true },
    { "name": "OPPO",   "icon": "device_oppo.png",    "ids": [10], "ranges": [[10,19]], "selectable": true },
    { "name": "realme", "icon": "device_realme.png",  "ids": [11], "ranges": [],       "selectable": true },
    { "name": "vivo",   "icon": "device_vivo.png",    "ids": [20], "ranges": [[20,29]], "selectable": true },
    { "name": "一加",   "icon": "device_oneplus.png", "ids": [41], "ranges": [[41,45]], "selectable": true },
    { "name": "三星",   "icon": "device_samsung.png", "ids": [70], "ranges": [[70,75]], "selectable": true },
    { "name": "未知品牌1", "icon": "device_default.png", "ids": [], "ranges": [[80,89]],   "selectable": false },
    { "name": "未知品牌2", "icon": "device_default.png", "ids": [], "ranges": [[100,109]], "selectable": false },
    { "name": "未知品牌3", "icon": "device_default.png", "ids": [], "ranges": [[110,119]], "selectable": false }
  ]
}
```

字段语义（全部用户可理解）：

- `name` = 显示名（`brand_name()` 直接返回它，设备列表里看到的就是这个）；
- `icon` = 图标文件名（`brand_icon_file()` 直接返回它）；
- `ids` = 该品牌用于**本机 adv 声明**的 brand id（单值；`config set adv_brand` 写回 `ids[0]`），同时是扫描时的**精确匹配项**——如小米=30、Redmi=31；
- `ranges` = 识别用的 ID 段，如小米覆盖 30-39（用于把收到的广播 ID 翻译成品牌）；
- `selectable` = 是否出现在 `config set adv_brand` 交互列表 / GUI 下拉。

**扫描查找规则（唯一、无歧义）**：收到广播的 brand ID X →

1. **先遍历所有条目的 `ids`**，X 精确命中即返回该条目（如 31 → Redmi 的 ids=[31]，即使它落在小米的 30-39 段内也是 Redmi 优先）；
2. `ids` 都没中，再遍历 `ranges`，X 落在哪段用哪条（如 35 → 小米）；
3. 都不命中 → 未知 / `device_default.png`。

`ids` 精确优先于 `ranges`——这正是"特殊品牌（Redmi/realme）从通用段（小米/OPPO）里抠出来"的机制，不需要 overrides。

**不设 `type`/`overrides`**：`type` 是内部索引（唯一用途查 name/icon，JSON 直给后冗余）；`overrides` 与"ids 精确优先"是同一功能，用 ids 统一表达，避免重复定义。新增品牌 = 填 name/icon/ids/ranges，无需理解内部术语。

**代码改造**：

- `mta-rs-core/src/brand.rs`：`brand_to_type`/`brand_name`/`brand_icon_file` 改为**运行时从 JSON 加载**（`include_str!("../../resources/brands.json")` 编译进二进制作内置默认，零外部依赖、离线可用）；`BRAND_CHOICES` 常量删除，交互列表由 JSON 的 `selectable:true` 条目动态生成；
- 可选覆盖：`~/.config/mta-rs/brands.json` 若存在则覆盖内置清单——新增/改品牌只改这个文件，不用重新编译；
- `brand_name` 等函数签名从 `&'static str` 改为 `String`（返回 JSON 里的名字），调用点（scan.rs 的 `brand_label`、lib.rs 的改名提示、GUI 下拉）同步适配；
- GUI 图标：`send_panel.rs` 的 `include_bytes!("../data/icons/brands/...")` 改为从 `resources/icons/brands/` 引用（GTK 前端同步改路径），或统一由 core 提供 `brand_icon_bytes()`（CLI 不用图标，GUI 用）。

**效果**：新增品牌 = 改一行 JSON（必要时加一个 PNG），两前端都生效；`config set adv_brand` 的交互列表和 GUI 下拉自动同步，不再有"代码写死、改一处漏一处"的问题。

改动量：brand.rs 重写 ~100 行 + JSON 资源 ~30 行 + 调用点适配 ~20 行 + 图标路径迁移 ~20 行。

### 3.5 helper 安排（两个都保留）

| helper | 调用方 | 安排 |
|---|---|---|
| `mta-rs-p2p-helper` | `mta-rs-sender/src/service.rs`（后端，`mta_rs_io::p2p_helper` D-Bus 调用） | **master 保留 crate + 安装段原样**；发送建真 P2P GO 必需 |
| `mta-rs-bt-helper` | 原仅 `mta-rs-gtk/src/gnome_rfkill.rs`（GUI 托盘"重置蓝牙"） | **master 也保留 crate + 安装段原样**；CLI 新增 `reset-bluetooth` 子命令调它（蓝牙卡死是本项目高频故障） |

两个 helper 的 systemd unit / D-Bus service / polkit 文件都在各自 crate 的 `data/` 下，与 GUI 无关；安装脚本的 helper 段（含 sudo、daemon-reload、enable/restart）原样保留。

### 3.6 设置 CLI：子命令

`mta-rs config <get|set|list>` —— 读写 `~/.config/mta-rs/config.json`（§3.4 迁移后的模块）：

```bash
mta-rs config list                          # 打印全部设置（含当前值）
mta-rs config get auto_accept               # 打印单项
mta-rs config set auto_accept true          # 改单项并保存（类型校验）
mta-rs config set download_dir ~/下载/MTAShare
mta-rs config set device_name "我的电脑"
mta-rs config set encrypt_receive true      # 需重启 receive 子命令生效
mta-rs config set ap_p2p_emulation true
mta-rs config set adv_brand                 # 不带值 → 交互式品牌选择（见下）
mta-rs config set adv_brand 30              # 带值 → 脚本友好，直接写 0x1e 小米
mta-rs config set log_level debug
mta-rs config autostart on|off              # 增删 ~/.config/autostart/*.desktop
mta-rs reset-bluetooth                      # 调 mta-rs-bt-helper D-Bus（§3.5）
```

`adv_brand` 交互式选择（数据源 = §3.4.1 的 `brands.json` 中 `selectable:true` 的条目，与 GUI 下拉同源）：

```
$ mta-rs config set adv_brand
当前：小米（30）
选择发送时声明的品牌（当前值直接回车保留）:
  [1] 未知品牌（00，默认）
  [2] 魅族（50）
  [3] 小米（30）          ← 当前
  [4] Redmi（31）
  [5] OPPO（10）
  [6] realme（11）
  [7] vivo（20）
  [8] 一加（41）
  [9] 三星（70）
请输入编号 [1-9，回车=保留当前，q=取消]: 4
已设置 adv_brand=0x1f（Redmi），下次启动发送生效
```

- 交互输入与带值两种形式并存：带值时行为不变（脚本/CI 用），不带值才进入交互；
- 超时/非法输入/q → 取消，不改配置（与 send 选机一致的"超时即取消"原则）；
- 非交互 stdin（管道/CI）不带值 → 报错要求给值；
- 改动量约 30-40 行，仍属 CLI 薄壳；`brands.json` 的 `selectable` 条目是公共数据源，GUI 接口零影响。

- 运行时生效规则与 GUI 一致：`auto_accept`/`download_dir`/`device_name` 通过 `Command::SetAutoAccept/SetDownloadDir/SetDeviceName` 可在接收服务运行时改（CLI 可在 receive 子命令里加 stdin 命令，或提示重启）；
- `encrypt_receive`/`adv_brand`/`ap_p2p_emulation`/`log_level` 需重启相应子命令生效（与 GUI 设置窗口的提示一致）。

## 4. 开放给 GTK / 其他 GUI 前端的预留接口

**核心：不新增 IPC 层。** GUI 继续走现有的**进程内 Event/Command 异步通道**（mta-rs-gtk crate 原样保留）。CLI 与 GUI 是**同一组后端 API 的两个消费者**。

### 4.1 后端对外接口（已存在，无需改）

接收方向（`mta-rs-receiver`）：

```
输入：Command = Decide{task_id,accept} | CancelTransfer{task_id}
            | SetAutoAccept(bool) | SetDownloadDir(PathBuf) | SetDeviceName(String) | Shutdown
输出：Event   = Started{adapter,address,device_name} | Ble{instances} | Power{on,blocked}
            | WaitingBluetooth{blocked} | AdvRetrying{message} | DeviceName{name}
            | Session(SessionEvent) | Error{message} | Stopped
配置：Config  = {download_dir, auto_accept, device_name, encrypt_receive}
启动：service::spawn(config, events_tx, cmd_rx) -> JoinHandle
```

发送方向（`mta-rs-sender`）：

```
输入：SendJob  = {device, files, sender_name, ap_p2p_emulation, cancel:Arc<AtomicBool>}
输出：Event    = Preparing{device,mode} | WaitingReceiver{port,ip,ssid,psk,mode}
              | RequestSent | Progress{transferred,total} | Completed | Rejected{reason}
              | Incomplete | Cancelled | Failed{reason} | Finished
启动：service::spawn(job, events_tx) -> JoinHandle
```

会话层（`mta-rs-io::events`）：`SessionEvent`（Request/Progress/Saved/Failed/Rejected/Incomplete/PeerTerminated/CancelledByUser/Text）+ `SessionCtl{events,ask,cancelled}`。

### 4.2 前端接入契约

任何前端（CLI / GTK / 未来的 Web/TUI）只需满足：

1. **建通道**：`async_channel::unbounded::<Event>()` 与 `unbounded::<Command>()`；
2. **起服务**：调 `service::spawn`（进程内线程），或——若未来要跨进程——把这两个通道换成 D-Bus/Unix socket，后端 API 契约不变；
3. **消费 Event**：按变体渲染（终端打印 / GTK 通知托盘 / Web push），**不得忽略 `AdvRetrying`、`Power`、`Ble` 的语义**（见 receiver `Event` 注释：关蓝牙时心跳仍报实例 1，UI 要忽略）；
4. **回传 Command**：用户决定只能是上表变体；`ASK_TIMEOUT=120s` 内不回 `Decide` 后端自动拒绝；
5. **生命周期**：CLI Ctrl-C 发 `Command::ForceShutdown`，由后端断 BLE、取消会话、注销广播/GATT 并清理 P2P 组，等 JoinHandle 结束再退出；GUI 退出使用带超时的 `Command::Shutdown`。

### 4.3 未来跨进程前端的预留（本次不做）

若以后要 GUI 与后端分进程（GUI 崩了不影响传输），替换点是唯一且清晰的：

- 把 `Event`/`Command` 从 `async_channel` 换成 D-Bus signal/method（后端加一个 `mta-rs-daemon` bin 持有 service）；
- `SessionCtl.ask`（`AskFn`）天然适合映射成远程询问（前端注册 ask 回调 → daemon 收到 Request 时回调前端）；
- 后端 crate 内部逻辑、协议、状态机**完全不用动**。

CLI 前端只是进程内消费者之一；跨进程预留是"契约不变、传输层可换"，不提前实现。

## 5. 仓库 / crate 结构（单仓多前端，无分支）

- **一个仓库、一个分支**：后端只保留一份，CLI 与 GTK 作为两个前端 crate 并存；
- workspace members：`mta-rs-core` / `mta-rs-io` / `mta-rs-receiver` / `mta-rs-sender` / `mta-rs-p2p-helper` / `mta-rs-bt-helper` / **`mta-rs-cli`（新）** / **`mta-rs-gtk`（现有，保留）**；
- 编译互不影响：
  ```bash
  cargo build --release -p mta-rs-cli    # 纯 CLI 成果
  cargo build --release -p mta-rs-gtk   # 带 GUI 成果
  cargo build --release --workspace     # 两个都要
  ```
- 安装脚本 `install-user.sh` 装哪个前端：默认装 `mta-rs-cli`；GTK 前端的安装（图标/desktop/tray）独立为 `install-gtk.sh` 或用 `--features gtk` 控制，两前端可共存；
- **后端改动只需一次**（如日后的 P2P 修复），CLI 与 GTK 立即同时受益，没有分支同步/cherry-pick 负担；
- 第三方接入：按 §4 的前端契约实现新 crate（如 `mta-rs-egui`），依赖 receiver/sender 即可，不碰后端、不建分支。

## 6. 改动清单与规模

| 项 | 规模 | 前端改动 | 后端改动 |
|---|---|---|---|
| 整体改名 mta-rs（目录/crate/二进制/配置/D-Bus，含机械替换） | ~全局 | 改 | 机械替换 |
| 新 `mta-rs-cli` crate（单 bin + 子命令分发） | ~30 行骨架 | 新增 | — |
| `receive` 子命令（stdin 交互，迁入原 `receive.rs`） | ~50 行 | 新增 | — |
| `send` 子命令（基于 `send_capture.rs` 改写，含交互式选机） | ~130-160 行 | 新增 | — |
| `config` 子命令（list/get/set/autostart，含 adv_brand 交互式选择） | ~110-120 行 | 新增 | — |
| `reset-bluetooth` 子命令（调 bt-helper D-Bus） | ~30 行 | 新增 | — |
| config 模块从 gtk 搬到 core（去 glib，纯 std） | ~80 行迁移 | 改 | core 新增纯数据模块 |
| 品牌映射 JSON 化 + 资源目录统一（§3.4.1） | ~170 行 | 改/新增 | brand 查找改读 JSON（协议逻辑不变） |
| `install-user.sh` 改装 CLI | ~50 行删 / ~15 行增 | 改 | — |
| 文档（框架说明书 + 本方案落定） | ~40 行 | 改 | — |
| **合计** | **~640-650 行** | 薄壳/迁移/资源配置 | **协议/状态机 0 改动** |

## 7. 待确认

- 命令形态（已定）：无子命令 = `receive`（启动即待机接收，与现状一致）；显式 `receive` 为等价别名；其余子命令 `send` / `config` / `reset-bluetooth`（`scan` 已取消，功能并入 `send`）。
- 接收端 y/n 超时（已定）：**完全沿用后端 `ASK_TIMEOUT=120s`**，CLI 不设本地超时；超时仅拒绝本次传输，广播/GATT 继续待机。
- 发送端多设备匹配（已定）：交互式列出去重设备列表、**60s 超时取消发送**（不自动选第一台）；非交互 stdin 必须给 `--device`。
- config 模块搬到 core 后，GTK 前端的 `settings.rs`/`lib.rs` 同步改 import（`use crate::config` → `use mta_rs_core::config`），保证两前端共享同一份配置实现。
- 品牌 JSON 的覆盖策略（§3.4.1）：`include_str!` 内置默认 + `~/.config/mta-rs/brands.json` 外部覆盖，是否采用？（保证离线可用又方便用户改）
