# mta-rs 纯 CLI 后端交互说明书

> 状态：2026-12-23 按现行 `mta-rs-cli` 代码校订，实际行为以 `crates/mta-rs-cli/src/{main,commands}.rs` 为准。
> 本文只描述 CLI 前端的命令行形态、终端交互与实现映射；项目架构、共享配置、运行时资源、后端 `Event`/`Command` 契约与双 helper 安装见《项目框架及技术实现说明书》§1–§3、§6。

## 1. 纯终端操作方式

### 1.1 命令（纯 CLI 前端 `mta-rs`）

**CLI 前端 `mta-rs` 与 GTK 前端 `mta-rs-gtk` 为两个独立二进制，共用同一组后端 crate；CLI 不带子命令 = 接收模式**：

```bash
mta-rs [--dir <目录>] [--name <设备名>] [--auto-accept] [--encrypt]   # 无子命令 = receive（默认）
mta-rs receive [同上参数]                                            # 显式别名，等价
mta-rs send <文件...> [--device <名字或地址>]
mta-rs config <list|get|set|autostart> [键 [值]]
mta-rs reset-bluetooth
mta-rs --help / --version
```

- 各模式互斥（每次进程只做一件事），无并发状态冲突；
- 无子命令 与 `receive` 完全等价：都是启动广播/GATT 常驻待机 + stdin y/n 交互（见 §2.2）；
- `mta-rs receive` = 默认模式的显式别名，方便脚本里写清楚；
- `mta-rs send` = 通用发送（见 §1.3），**不带 `--device` 时自带扫描 + 交互式选机**，因此不再单列 `scan` 子命令；
- 实现位置：`crates/mta-rs-cli/src/{main,commands}.rs`（一个 bin `mta-rs`），依赖 `mta-rs-{core,io,receiver,sender}` 四个 lib crate。
- **当前状态**：本节方案已实现；实际 CLI 行为以 `crates/mta-rs-cli/src/main.rs`、`commands.rs` 为准，行内状态展示与 AP 分路清理仅涉及 GTK 前端。

### 1.2 接收端终端会话示例

```
$ mta-rs --dir ~/下载/MTAShare        # 等价于 mta-rs receive --dir ...
=== mta-rs 接收端（配置 ~/.config/mta-rs/config.json）===
启动广播 + GATT，常驻待机（无超时）；输入 y/n 决定是否接收某次传输，q 退出；Ctrl-C 立即断开发送端并清理。
[hci0] C0:B5:D7:59:0F:D0 广播已启动，设备名: MTA-Debian
发送端：蓝牙 → 互传 → 点 MTA-Debian → 发送

┌────────────────────────────────────┐
│ 收到文件传输请求：2 个文件，共 3245678 字节 │
│   • IMG_20261218.jpg (3200000 字节)      │
│   • note.txt (45678 字节)                │
└────────────────────────────────────┘
接受 [IMG_20261218.jpg, note.txt]? [Y/n] (回车=接受，30s 内不输入=拒绝本次，服务继续待机): y
[DL] 20% · 649135/3245678
[DL] 100% · 3245678/3245678
[OK] 已保存 2 个文件:
      ~/下载/MTAShare/IMG_20261218.jpg
      ~/下载/MTAShare/note.txt
```

- **广播/GATT 常驻，无超时**：启动后一直可接收，手机随时可发；
- **参数覆盖配置**：`--dir` / `--name` / `--auto-accept` / `--encrypt` 从 `mta_rs_core::config::Config` 加载后逐项覆盖，`MTA_ADV_BRAND` 由配置 `adv_brand`（十六进制）写入环境变量，与 GTK 一致；启动前先跑 `capability::refresh()` 更新能力位，再注册广播；
- **超时只针对单次传输的 y/n 询问**：手机发来文件 → `SessionEvent::Request` → 醒目框打印清单 → stdin 读一行 → `Command::Decide{task_id, accept}`；直接回车等同 `y`，不回应仅这**一次请求**被拒绝，服务继续待机，手机可再发；
- 进度/结果由 `SessionEvent::{Progress,Saved,Failed,PreSessionFailed,Rejected,Incomplete,PeerTerminated,CancelledByUser,Text}` 分别打印（`[DL]`/`[OK]`/`[ERR]`/`[REQ]`/`[WARN]`/`[STOP]`/`[CANCEL]`/`[TEXT]`）；`RecvEvent::{Ble,WaitingBluetooth,Power,AdvRetrying,DeviceName}` 打印状态行，`RecvEvent::Error` 打印 `[FATAL]`；
- 传输中按 `c` + 回车 → `Command::CancelTransfer{task_id}`（只取消当前传输）；实际 `receive()` 事件循环未单独绑定 `c` 键（当前空闲时 stdin 仅在 Request 询问处读取），取消传输入口以 GTK 提供的通知按钮为主；
- Ctrl-C → `Command::ForceShutdown`（立即断开 BLE、取消传输、注销广播/GATT 后退出；CLI 不走优雅关闭）；
- y/n 不回应时**完全沿用后端 `ASK_TIMEOUT=30s`**（CLI 读行带 30s 超时、不主动回拒绝），由后端 `DecisionHub::ask()` 兜底按拒绝处理；只影响这一次请求，**不停止广播/GATT**，手机可重发。

### 1.3 发送端终端会话示例

**交互式选设备（`--device` 省略）**：

```
$ mta-rs send ~/Pictures/a.jpg
正在扫描（每 2 秒读取结果，有变化才更新列表，按发现顺序）；按数字键直接选，r=清空重扫，Ctrl-C=取消（无需回车）:
┌──────────────────────────────────────┐
│ 扫描到 2 台设备（按发现顺序）：             │
│   [1] 童炜的Redmi   FC:D9:...   RSSI=-48  │
│   [2] 童炜的魅族    4C:08:...   RSSI=-76  │
└──────────────────────────────────────┘
选中设备: 童炜的Redmi (FC:D9:...) RSSI=-48
[准备] ...
[等待] <ip>:<port> SSID=DIRECT-91-... PASS=xxxx（等接收端进入接收界面并连接）
[发送] sendRequest 已发出
[发送] 100% · <transferred>/<total>
[OK] 接收端已保存
是否结束本次任务？[Y/n]（n=继续发送，Ctrl-C=清理并退出）:
```

**显式指定（`--device <名字或地址子串>`）**：跳过交互，从常驻扫描结果里按名字/地址子串匹配（最多等 15 秒，取首次发现顺序里第一个匹配项；未命中报错退出）。

选机规则（对应 `commands.rs::pick_from_continuous`；决策已于 2026-12-18 定案）：

- 一次 `spawn_scan_continuous` 常驻扫描覆盖整个发送进程；选机阶段每 2 秒刷新、按**首次发现顺序**展示（不按 RSSI 重排，避免列表跳动），同名设备只更新内容不改位置；选中后 `set_quiet(true)` 静音扫描日志，扫线程继续运行以便后续继续发送；
- 交互选择进入终端 raw 模式，**单键即选**（数字键选对应设备、回车/空格=选第 1 台、`r` 清空重扫、Ctrl-C=取消，无需回车；作用域结束自动恢复 termios）；**60s 超时取消发送、退出（不建 P2P GO、不写凭据）**；空列表同样超时后取消；
- 非交互环境（stdin 不是 tty）：必须给 `--device`，否则报错退出；
- 这部分只是 `mta-rs send` 前端薄壳（得到 `FoundDevice` 的方式），构造 `SendJob` 与调 `send_service::spawn` 不变，**对 GUI 接口零影响**。

- 进度来自 `mta_rs_sender::Event::{Preparing,WaitingReceiver,RequestSent,Progress,Completed,Rejected,Incomplete,Cancelled,Failed,Finished}`；
- 发送中 Ctrl-C → CLI 从 `SendHandle::control()` 取出 `SendControl`，一次性 tokio runtime 调 `control.send_cancel()`：置位取消；活动 WSS 会话发 `status type=3 reason="user refuse"` 并确认写出，不等待文件发送完成，随后由 `send_cancel` 立即调用 `cleanup` 释放 P2P 分组与 BLE。CLI 不自行实现清理逻辑；
- 发送完成后不自动退出：提示“是否结束本次任务？[Y/n]（n=继续发送，Ctrl-C=清理并退出）”。输入 `n` 回到同一套选机流程（复用常驻扫描），不复用已完成会话的蓝牙连接；未 `Completed`（拒绝/失败/取消）或已 Ctrl-C 则直接退出。

## 2. 实现映射（复用现成 API，不改后端）

代码位置：`crates/mta-rs-cli/src/{main,commands}.rs`（`main.rs` 只做参数解析与子命令分发，`commands.rs` 实现各子命令）。

### 2.1 `receive` 子命令模块

| 现成 API | 用法 |
|---|---|
| `config::load()` + `--dir/--name/--auto-accept/--encrypt` 覆盖 | 从 `~/.config/mta-rs/config.json` 加载并填充 `RecvConfig`；`MTA_ADV_BRAND` 设为 `{:#04x}` |
| `capability::refresh()` | 启动前更新无线网卡能力位（先于广播注册） |
| `recv_service::spawn(recv_cfg, events_tx, cmd_rx) -> JoinHandle<()>` | 原样调用（`events.rs` 均为 `async_channel::unbounded`） |
| `RecvEvent::Session(SessionEvent::Request{task_id,files,total_size})` | 醒目框打印清单，stdin 读 y/n（回车=接受，30s 超时） |
| `Command::Decide{task_id, accept}` | 用户的 y/n 回传 |
| `Command::CancelTransfer{task_id}` | 后端提供的传输中取消接口（CLI 当前未绑定按键） |
| `Command::ForceShutdown` | Ctrl-C（立即清理，CLI 不走优雅关闭） |
| `SessionCtl.ask: AskFn`（`events.rs:69`） | **备选**：也可把 stdin 询问做成 AskFn 注入，但 `Command::Decide` 路径已通，优先用它，避免第二条询问路径 |

### 2.2 `send` 子命令模块

| 现成 API | 来源/用法 |
|---|---|
| `mta_rs_io::scan::spawn_scan_continuous(system_device_name())` / `ScanController` | 一次常驻扫描贯穿整个发送进程；`try_next_list` / `latest_list` / `reset` / `set_quiet` / `stop` |
| `FoundDevice{name,address,rssi,...}` | 选中目标（`pick_from_continuous`） |
| `SendJob{device,files,sender_name,auto_resend_credentials,cancel}` | 构造（`commands.rs::send`） |
| `send_service::spawn(job, tx) -> SendHandle` | 返回 `SendHandle{join, control}`；用 `handle.control()` 取 `SendControl`，结束时 `handle.join()` |
| `SendEvent::{Preparing,WaitingReceiver,RequestSent,Progress,Completed,Rejected,Incomplete,Cancelled,Failed,Finished}` | 打印进度/结果，直到 `Finished` |
| `SendControl::send_cancel()` / `cleanup()` | Ctrl-C 时由信号线程一次性 tokio runtime 调 `send_cancel()`；CLI 不自行处理 WS/BLE |

改动量：约 130-160 行（参数解析 + 扫描选机含 raw 单键交互/超时取消 + 事件循环），无新协议逻辑。选机交互细节见 §1.3。

### 2.3 安装脚本（CLI 侧要点）

两个 root helper 与安装总览见框架说明书 §6；CLI 侧要点：deb `mta-rs-cli` 包把单 bin `mta-rs` 装到 `/usr/bin/mta-rs`，并由 postinst 设 `cap_net_admin,cap_net_bind_service,cap_net_raw+eip` 文件能力（本地回退建组兜底）；公共品牌清单由 `mta-rs-common` 装到 `/usr/share/mta-rs`，用户覆盖放 `~/.config/mta-rs/brands.json`，托盘 ARGB 等 GTK 图标与用户图标根由 deb gtk 包建立；CLI 建 P2P GO 优先走 root helper。

### 2.4 设置 CLI：子命令

> 共享配置模块（`mta-rs-core/src/config.rs`）、运行时资源/品牌映射 JSON 化与两个 root helper 属项目整体架构，已归入《项目框架及技术实现说明书》§2.1、§2.2、§6；本节只列 CLI 侧命令与交互。

`mta-rs config <get|set|list|autostart>` —— 读写 `~/.config/mta-rs/config.json`（共享配置模块见框架说明书 §2.1）：

```bash
mta-rs config list                          # 打印全部设置（含当前值）
mta-rs config get auto_accept               # 打印单项
mta-rs config set auto_accept true          # 改单项并保存（true/1/yes、false/0/no）
mta-rs config set download_dir ~/下载/MTAShare
mta-rs config set device_name "我的电脑"
mta-rs config set encrypt_receive true      # 需重启 receive 子命令生效
mta-rs config set auto_resend_credentials true
mta-rs config set shutdown_timeout_secs 30  # 0 或 none = 不超时
mta-rs config set adv_brand                 # 不带值 → 交互式品牌选择（见下）
mta-rs config set adv_brand 30              # 带值 → 脚本友好，直接写 0x1e 小米（十进制/0x 十六进制均可）
mta-rs config set log_level debug           # error/warn/info/debug/trace
mta-rs config autostart on|off              # 增删 ~/.config/autostart/*.desktop
mta-rs reset-bluetooth                      # 调 mta-rs-bt-helper D-Bus（框架说明书 §6）
```

`adv_brand` 交互式选择（数据源见框架说明书 §2.2 的 `brands.json` 中 `selectable:true` 的条目，与 GUI 下拉同源，60s 超时，回车保留当前、q 取消）：

```
$ mta-rs config set adv_brand
┌────────────────────────────────────┐
│ 选择发送时声明的品牌（当前：小米 0x1e）        │
│   [1] 未知（0）                          │
│   [2] 魅族（50）                         │
│   [3] 小米（30）  ← 当前                  │
│   [4] Redmi（31）                       │
│   [5] OPPO（10）                        │
│   [6] realme（11）                      │
│   [7] vivo（20）                        │
│   [8] 一加（41）                         │
│   [9] 三星（70）                         │
└────────────────────────────────────┘
请输入编号 [1-9，回车=保留，q=取消]: 4
adv_brand = 0x1f (Redmi)
已保存到 ~/.config/mta-rs/config.json
```

- 交互输入与带值两种形式并存：带值时行为不变（脚本/CI 用），不带值才进入交互；
- 超时/非法输入/q → 取消，不改配置（与 send 选机一致的"超时即取消"原则）；
- 非交互 stdin（管道/CI）不带值 → 报错要求给值；
- `parse_brand_arg` 同时接受十进制与 `0x` 十六进制；`parse_bool` 接受 `true/1/yes` 与 `false/0/no`；
- 改动量约 30-40 行，仍属 CLI 薄壳；`brands.json` 的 `selectable` 条目是公共数据源，GUI 接口零影响；
- 运行时生效规则与 GUI 一致：`auto_accept`/`download_dir`/`device_name` 通过 `Command::SetAutoAccept/SetDownloadDir/SetDeviceName` 可在接收服务运行时改（CLI 当前未绑定运行时改设置的 stdin 命令，通过 `config set` 修改后重启接收生效）；
- `encrypt_receive`/`adv_brand`/`log_level`/`shutdown_timeout_secs` 需重启相应子命令生效（与 GUI 设置窗口的提示一致）。
