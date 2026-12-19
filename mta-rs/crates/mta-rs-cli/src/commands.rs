//! 各子命令实现：receive / send / config / reset-bluetooth。
//! 全部是 CLI 薄壳——只把 stdin/stdout 接到后端的 Event/Command 通道上，不改后端。

use anyhow::{anyhow, Result};
use async_channel::unbounded;
use std::collections::HashMap;
use std::io::{self, BufRead, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use mta_rs_core::config;
use mta_rs_io::SessionEvent;
use mta_rs_receiver::{service as recv_service, Command, Config as RecvConfig, Event as RecvEvent};
use mta_rs_sender::{service as send_service, Event as SendEvent, SendJob};

type Opts = HashMap<String, Option<String>>;

fn opt<'a>(opts: &'a Opts, key: &str) -> Option<&'a str> {
    opts.get(key).and_then(|v| v.as_deref())
}

fn has_opt(opts: &Opts, key: &str) -> bool {
    opts.contains_key(key)
}

/// 解析优雅关闭超时：0 或 none 表示不超时（None），其余为非负秒数。
fn parse_shutdown_timeout(value: &str) -> Result<Option<u64>> {
    let v = value.trim();
    if v.eq_ignore_ascii_case("none") {
        return Ok(None);
    }
    let secs: u64 = v
        .parse()
        .map_err(|_| anyhow!("关闭超时必须是秒数（0 = 不超时）"))?;
    Ok((secs > 0).then_some(secs))
}

/// 交互提示用醒目样式：青色边框 + 粗体文件名。
/// 用 ANSI 转义序列；若输出被重定向（非 tty）仍可用，终端会渲染。
fn prompt_box(lines: &[String]) {
    const CYAN: &str = "\x1b[36m";
    const BOLD: &str = "\x1b[1m";
    const RESET: &str = "\x1b[0m";
    let width = lines.iter().map(|l| l.chars().count()).max().unwrap_or(0).min(100);
    println!("{CYAN}┌─{}{}─┐{RESET}", "─".repeat(width), "");
    for line in lines {
        let pad = width.saturating_sub(line.chars().count());
        println!("{CYAN}│{RESET} {BOLD}{line}{RESET}{} {CYAN}│{RESET}", " ".repeat(pad));
    }
    println!("{CYAN}└─{}─┘{RESET}", "─".repeat(width));
}

/// 交互选机期间把 stdin 设为 raw 模式，作用域结束时恢复原始 termios。
/// 不再按单键恢复，避免离开选机后终端仍停留在 raw 模式。
struct RawTerminal {
    original: libc::termios,
}

impl RawTerminal {
    fn enter() -> Option<Self> {
        // SAFETY: tcgetattr/tcsetattr 只操作标准输入 fd 的 termios。
        unsafe {
            let mut termios: libc::termios = std::mem::zeroed();
            if libc::tcgetattr(libc::STDIN_FILENO, &mut termios) != 0 {
                return None;
            }
            let original = termios;
            // 关闭 canonical 模式与回显，读 1 字节即返回。
            termios.c_lflag &= !(libc::ICANON | libc::ECHO);
            termios.c_cc[libc::VMIN] = 1;
            termios.c_cc[libc::VTIME] = 0;
            if libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &termios) != 0 {
                return None;
            }
            Some(Self { original })
        }
    }
}

impl Drop for RawTerminal {
    fn drop(&mut self) {
        // SAFETY: 恢复进入 raw 模式前保存的 termios。
        unsafe {
            libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &self.original);
        }
    }
}

/// 用 poll 带超时等待 stdin 按键（raw mode 下无需回车）。
/// 返回 `Some(key)`（小写化）或超时/读取失败时的 `None`。
fn read_key_timeout(timeout: Duration) -> Option<char> {
    let mut pfd = libc::pollfd {
        fd: libc::STDIN_FILENO,
        events: libc::POLLIN,
        revents: 0,
    };
    let ms = timeout.as_millis().min(i32::MAX as u128) as i32;
    // SAFETY: poll 只读写栈上的 pollfd。
    let rc = unsafe { libc::poll(&mut pfd, 1, ms) };
    if rc <= 0 || (pfd.revents & (libc::POLLIN | libc::POLLHUP)) == 0 {
        return None;
    }
    use std::io::Read;
    let mut buf = [0u8; 1];
    // 已可读且 VMIN=1，读 1 字节不会阻塞。
    match io::stdin().read(&mut buf) {
        Ok(1) => Some((buf[0] as char).to_ascii_lowercase()),
        _ => None,
    }
}

fn stdin_is_tty() -> bool {
    // std 没有 is_terminal 稳定 API（1.70 前），用 libc 不可用；简单判断：
    // 非交互环境通常 stdout 也被重定向，这里保守认为可交互（由超时兜底）。
    true
}

fn read_line(timeout: Option<Duration>, shutdown: Option<&Arc<AtomicBool>>) -> Result<Option<String>> {
    // 用线程 + channel 实现带超时的 stdin 读取（不阻塞主线程事件循环）。
    // 传入 shutdown 时按 100ms 轮询，Ctrl-C 设置标志后尽快返回，避免主线程卡在
    // read_line 上、收不到后端事件循环发出的 Stopped。
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    std::thread::spawn(move || {
        let mut line = String::new();
        if io::stdin().lock().read_line(&mut line).is_ok() {
            let _ = tx.send(line);
        }
    });
    let deadline = timeout.map(|t| std::time::Instant::now() + t);
    loop {
        if shutdown.is_some_and(|s| s.load(Ordering::SeqCst)) {
            return Ok(None);
        }
        let wait = match deadline {
            Some(deadline) => {
                let remaining = deadline.saturating_duration_since(std::time::Instant::now());
                if remaining.is_zero() {
                    return Ok(None);
                }
                remaining.min(Duration::from_millis(100))
            }
            None => Duration::from_millis(100),
        };
        match rx.recv_timeout(wait) {
            Ok(line) => return Ok(Some(line.trim().to_string())),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return Ok(None),
        }
    }
}

// ============================ receive ============================

pub fn receive(opts: &Opts) -> Result<()> {
    let cfg_path = config::config_path();
    let mut cfg = config::load();
    if let Some(dir) = opt(opts, "dir") {
        cfg.download_dir = PathBuf::from(dir).to_string_lossy().to_string();
    }
    if let Some(name) = opt(opts, "name") {
        cfg.device_name = name.to_string();
    }
    if has_opt(opts, "auto-accept") {
        cfg.auto_accept = true;
    }
    if has_opt(opts, "encrypt") {
        cfg.encrypt_receive = true;
    }
    // CLI 不提供优雅关闭：Ctrl-C 统一走后端的立即清理路径。
    config::ensure_download_dir(&cfg);

    // 把配置里的声明品牌传给广播层：主广播 ServiceData UUID 低字节 = adv_brand。
    // 与 GTK 前端一致（mta-rs-gtk/src/lib.rs），`parse_u8_env` 按十六进制解析，
    // 所以写入必须用 `{:#04x}`（如 0x1f）。
    std::env::set_var("MTA_ADV_BRAND", format!("{:#04x}", cfg.adv_brand));

    let recv_cfg = RecvConfig {
        download_dir: PathBuf::from(&cfg.download_dir),
        auto_accept: cfg.auto_accept,
        device_name: if cfg.device_name.is_empty() {
            // §1.3 注③：广播名（名字帧 [10:25]）为空时用系统主机名，
            // 不能用 client_name()（那是 MTA-<发行版>，只用于 SSID 后缀）。
            mta_rs_io::system_device_name()
        } else {
            cfg.device_name.clone()
        },
        encrypt_receive: cfg.encrypt_receive,
    };

    // 首次启动记录网卡/驱动/能力；后续启动比对，变化时更新能力位。
    // 必须在 spawn_service（注册广播）之前完成，保证第一次广播注册就用上新能力位。
    let cap = mta_rs_io::capability::refresh();
    tracing::info!(
        "[CAP] 能力探测结果: {} 个无线网卡, flags=0x{:02x}, needs_refresh={}",
        cap.record().nics.len(),
        cap.record().flags,
        cap.needs_adv_refresh()
    );

    let (events_tx, events_rx) = unbounded::<RecvEvent>();
    let (cmd_tx, cmd_rx) = unbounded::<Command>();
    let svc = recv_service::spawn(recv_cfg, events_tx, cmd_rx);

    let shutdown = Arc::new(AtomicBool::new(false));
    let ctrlc_shutdown = shutdown.clone();
    let ctrlc_tx = cmd_tx.clone();
    ctrlc::set_handler(move || {
        ctrlc_shutdown.store(true, Ordering::SeqCst);
        let _ = ctrlc_tx.try_send(Command::ForceShutdown);
    })?;

    println!("=== mta-rs 接收端（配置 {}）===", cfg_path.display());
    println!("启动广播 + GATT，常驻待机（无超时）；输入 y/n 决定是否接收某次传输，q 退出；Ctrl-C 立即断开发送端并清理。");

    'events: loop {
        match events_rx.recv_blocking() {
            Ok(RecvEvent::Started { adapter, address, device_name }) => {
                println!("[{adapter}] {address} 广播已启动，设备名: {device_name}");
                println!("发送端：蓝牙 → 互传 → 点 {device_name} → 发送");
            }
            Ok(RecvEvent::Session(SessionEvent::Request { task_id, files, total_size })) => {
                // 文件名是用户做决定最关心的信息，用醒目的框展示（含文件名/大小）。
                let mut lines = vec![format!(
                    "收到文件传输请求：{} 个文件，共 {total_size} 字节",
                    files.len()
                )];
                for f in &files {
                    lines.push(format!("  • {} ({} 字节)", f.name, f.size));
                }
                prompt_box(&lines);

                if cfg.auto_accept {
                    let _ = cmd_tx.try_send(Command::Decide { task_id: task_id.clone(), accept: true });
                    println!("[自动接收] 已接受");
                    continue;
                }
                let names = files.iter().map(|f| f.name.clone()).collect::<Vec<_>>().join(", ");
                print!("\x1b[1;36m接受 [{names}]? [Y/n] (回车=接受，{}s 内不输入=拒绝本次，服务继续待机): \x1b[0m",
                    recv_service::ASK_TIMEOUT.as_secs());
                let _ = io::stdout().flush();
                let line = read_line(Some(recv_service::ASK_TIMEOUT), Some(&shutdown))?;
                if shutdown.load(Ordering::SeqCst) {
                    break 'events;
                }
                // 空行（直接回车）等同 y；其余仍按 y/yes 接受，其它拒绝。
                match line {
                    Some(line) if line.is_empty() || line.eq_ignore_ascii_case("y") || line.eq_ignore_ascii_case("yes") => {
                        let _ = cmd_tx.try_send(Command::Decide { task_id: task_id.clone(), accept: true });
                    }
                    _ => {
                        let _ = cmd_tx.try_send(Command::Decide { task_id: task_id.clone(), accept: false });
                        println!("[拒绝] 本次传输已拒绝");
                    }
                }
            }
            Ok(RecvEvent::Session(SessionEvent::Progress { transferred, total, .. })) => {
                if total > 0 {
                    println!("[DL] {}% · {transferred}/{total}", transferred * 100 / total);
                } else {
                    println!("[DL] {transferred} 字节");
                }
            }
            Ok(RecvEvent::Session(SessionEvent::Saved { files, .. })) => {
                println!("[OK] 已保存 {} 个文件:", files.len());
                for f in files { println!("      {}", f.display()); }
            }
            Ok(RecvEvent::Session(SessionEvent::Failed { reason, .. })) => println!("[ERR] {reason}"),
            Ok(RecvEvent::Session(SessionEvent::Rejected { task_id })) => println!("[REQ] 已拒绝 {task_id}"),
            Ok(RecvEvent::Session(SessionEvent::Incomplete { received, expected, .. })) => {
                println!("[WARN] 文件未收齐: {received:?}/{expected}");
            }
            Ok(RecvEvent::Session(SessionEvent::PeerTerminated { reason, .. })) => {
                println!("[STOP] 对方终止: {reason}");
            }
            Ok(RecvEvent::Session(SessionEvent::CancelledByUser { task_id })) => {
                println!("[CANCEL] 已取消 {task_id}");
            }
            Ok(RecvEvent::Session(SessionEvent::Text { text, .. })) => println!("[TEXT] {text}"),
            Ok(RecvEvent::Ble { instances }) => {
                tracing::debug!("[BLE] 心跳实例 {instances:?}");
            }
            Ok(RecvEvent::WaitingBluetooth { blocked }) => {
                if blocked { println!("[BLE] 蓝牙被软阻塞，等待开启…"); }
                else { println!("[BLE] 蓝牙未开启，等待…"); }
            }
            Ok(RecvEvent::Power { on, blocked }) => println!("[BLE] 蓝牙电源: on={on} blocked={blocked}"),
            Ok(RecvEvent::AdvRetrying { message }) => println!("[BLE] 广播注册失败，自动重试: {message}"),
            Ok(RecvEvent::DeviceName { name }) => println!("[NAME] 设备名变为 {name}"),
            Ok(RecvEvent::Error { message }) => eprintln!("[FATAL] {message}"),
            Ok(RecvEvent::Stopped) | Err(_) => break,
        }
    }
    let _ = svc.join();
    Ok(())
}

// ============================ send ============================

pub fn send(files: &[String], opts: &Opts) -> Result<()> {
    if files.is_empty() {
        return Err(anyhow!("send 需要至少一个文件（用法：mta-rs send <文件...>）"));
    }
    let mut paths = Vec::new();
    for f in files {
        let p = PathBuf::from(f);
        if !p.exists() {
            return Err(anyhow!("文件不存在: {}", p.display()));
        }
        paths.push(p);
    }

    // 启动常驻扫描：选机阶段每 2 秒刷新列表；发送阶段继续扫描但不读列表。
    // 一次进程内可连续发送多个设备，发送完一个后回到同一套选机流程。
    let scan = mta_rs_io::scan::spawn_scan_continuous(mta_rs_io::system_device_name());
    let shutdown = Arc::new(AtomicBool::new(false));
    let cancel = Arc::new(AtomicBool::new(false));
    let ctrlc_shutdown = shutdown.clone();
    let ctrlc_cancel = cancel.clone();
    let _ = ctrlc::set_handler(move || {
        ctrlc_shutdown.store(true, Ordering::SeqCst);
        ctrlc_cancel.store(true, Ordering::SeqCst);
    });

    let cfg = config::load();
    let sender_name = if cfg.device_name.is_empty() {
        mta_rs_io::system_device_name()
    } else {
        cfg.device_name.clone()
    };
    let ap_p2p_emulation = has_opt(opts, "ap-emulation") || cfg.ap_p2p_emulation;

    loop {
        if shutdown.load(Ordering::SeqCst) {
            break;
        }
        scan.set_quiet(false);
        let picked = if let Some(query) = opt(opts, "device") {
            // 显式指定：从常驻扫描结果里按子串匹配（最多等 15 秒）
            pick_from_continuous(&scan, Some(query), Duration::from_secs(15), Some(&shutdown))
        } else {
            // 交互选机：列表每 2 秒刷新，60s 内不输入则取消
            pick_from_continuous(&scan, None, Duration::from_secs(60), Some(&shutdown))
        };
        let device = match picked {
            Ok(d) => d,
            Err(e) => {
                if shutdown.load(Ordering::SeqCst) {
                    break;
                }
                return Err(e);
            }
        };
        if shutdown.load(Ordering::SeqCst) {
            break;
        }
        // 选完设备后静音扫描日志：扫描线程继续跑（供并行/后续使用），但不再刷
        // SCAN-DEV/SCAN-SD，避免淹没发送阶段的输出。
        scan.set_quiet(true);
        println!("选中设备: {} ({}) RSSI={}", device.name, device.address, device.rssi);

        let job = SendJob {
            device: device.clone(),
            files: paths.clone(),
            sender_name: sender_name.clone(),
            ap_p2p_emulation,
            auto_resend_credentials: cfg.auto_resend_credentials,
            cancel: cancel.clone(),
        };
        let (tx, rx) = unbounded::<SendEvent>();
        let handle = send_service::spawn(job, tx);

        // 事件循环直到 Finished
        let mut completed = false;
        let mut ble_attempted = false;
        while let Ok(ev) = rx.recv_blocking() {
            match ev {
                SendEvent::Preparing { device, mode } => {
                    ble_attempted = true;
                    println!("[准备] {device} 模式={}", mode.label())
                }
                SendEvent::WaitingReceiver { port, ip, ssid, psk, .. } => {
                    println!("[等待] {ip}:{port} SSID={ssid} PASS={psk}（等接收端进入接收界面并连接）");
                }
                SendEvent::RequestSent => println!("[发送] sendRequest 已发出"),
                SendEvent::Progress { transferred, total } => {
                    if total > 0 { println!("[发送] {}% · {transferred}/{total}", transferred * 100 / total); }
                }
                SendEvent::Completed => {
                    println!("[OK] 接收端已保存");
                    completed = true;
                }
                SendEvent::Rejected { reason } => println!("[拒绝] {reason}"),
                SendEvent::Incomplete => println!("[WARN] 对方报告未收齐"),
                SendEvent::Cancelled => println!("[取消]"),
                SendEvent::Failed { reason } => println!("[ERR] {reason}"),
                SendEvent::Finished => break,
            }
        }
        let _ = handle.join();

        if shutdown.load(Ordering::SeqCst) || !completed {
            if ble_attempted {
                disconnect_ble(&device.address);
            }
            break;
        }

        // 等待用户决定是否继续；此时才断开本次发送的 BLE 连接。
        print!("是否结束本次任务？[Y/n]（n=继续发送，Ctrl-C=清理并退出）: ");
        let _ = io::stdout().flush();
        let line = read_line(None, Some(&shutdown))?;
        let continue_send = !shutdown.load(Ordering::SeqCst)
            && matches!(
                line.as_deref(),
                Some("n") | Some("N") | Some("no") | Some("NO")
            );

        // 不论退出还是继续，都先断开本次已建立的 BLE 连接，避免进程退出后
        // 残留连接，或继续发送时复用已完成的蓝牙连接。
        if ble_attempted {
            disconnect_ble(&device.address);
        }
        if !continue_send {
            break;
        }
        continue;
    }

    scan.stop();
    Ok(())
}

/// 显式断开本次发送建立的 BLE 连接（BlueZ 的 D-Bus 会话退出后连接可能残留）。
fn disconnect_ble(address: &str) {
    let rt = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("[BLE] 创建断开连接 runtime 失败: {e}");
            return;
        }
    };
    rt.block_on(async {
        match tokio::time::timeout(
            Duration::from_secs(3),
            tokio::process::Command::new("bluetoothctl")
                .args(["disconnect", address])
                .output(),
        )
        .await
        {
            Ok(Ok(out)) => {
                let stdout = String::from_utf8_lossy(&out.stdout);
                let stderr = String::from_utf8_lossy(&out.stderr);
                if out.status.success() {
                    println!("[BLE] 已断开发送端连接 {address}");
                } else {
                    eprintln!(
                        "[BLE] 断开发送端连接失败: {}{}",
                        stdout.trim(),
                        stderr.trim()
                    );
                }
            }
            Ok(Err(e)) => eprintln!("[BLE] 执行 bluetoothctl 失败: {e}"),
            Err(_) => eprintln!("[BLE] 断开发送端连接超时（3s）"),
        }
    });
}

/// 从常驻扫描控制器里选设备。
/// - `query=Some`：按名字/地址子串匹配，取首次发现顺序里第一个匹配项；
/// - `query=None`：每 2 秒读一次最新列表并按固定顺序刷新显示，stdin 线程收编号，
///   60s（或 15s 显式模式）内不输入则取消。
fn pick_from_continuous(
    scan: &mta_rs_io::scan::ScanController,
    query: Option<&str>,
    timeout: Duration,
    shutdown: Option<&Arc<AtomicBool>>,
) -> Result<mta_rs_io::scan::FoundDevice> {
    // 先取第一批列表（最多等 timeout）；等待期间也能被 Ctrl-C 打断。
    let deadline = std::time::Instant::now() + timeout;
    let mut devices = loop {
        if shutdown.is_some_and(|s| s.load(Ordering::SeqCst)) {
            return Err(anyhow!("用户取消发送"));
        }
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        if remaining.is_zero() {
            return Err(anyhow!("扫描未发现设备，发送取消"));
        }
        if let Some(list) = scan.try_next_list(remaining.min(Duration::from_millis(250))) {
            if !list.is_empty() {
                break list;
            }
        }
    };

    if let Some(q) = query {
        let q = q.to_ascii_lowercase();
        let found = devices
            .iter()
            .find(|d| d.name.to_ascii_lowercase().contains(&q) || d.address.eq_ignore_ascii_case(&q));
        return found
            .cloned()
            .ok_or_else(|| anyhow!("未找到匹配设备: {q}"));
    }

    // 交互：本线程用 poll 超时读键 + 每 2 秒刷新列表，不启后台 stdin 线程。
    if !stdin_is_tty() {
        return Err(anyhow!("非交互环境请用 --device 显式指定设备"));
    }
    // raw 模式随作用域结束自动恢复，选机返回（含错误/超时）不会残留。
    let _raw = RawTerminal::enter()
        .ok_or_else(|| anyhow!("无法将终端切换到 raw 模式"))?;

    let deadline = std::time::Instant::now() + timeout;
    print!("\x1b[36m正在扫描（每 2 秒读取结果，有变化才更新列表，按发现顺序）；按数字键直接选，r=清空重扫，Ctrl-C=取消（无需回车）: \x1b[0m");
    let _ = io::stdout().flush();

    // 首屏先显示一次当前列表；之后每 2 秒读取扫描结果，只有变化才刷新显示。
    let render = |devices: &[mta_rs_io::scan::FoundDevice]| {
        let mut lines = vec![format!("扫描到 {} 台设备（按发现顺序）：", devices.len())];
        for (i, d) in devices.iter().enumerate() {
            lines.push(format!("  [{}] {}  {}  RSSI={}", i + 1, d.name, d.address, d.rssi));
        }
        prompt_box(&lines);
    };
    render(&devices);
    let mut last_poll = std::time::Instant::now();

    loop {
        if shutdown.is_some_and(|s| s.load(Ordering::SeqCst)) {
            return Err(anyhow!("用户取消发送"));
        }
        // 先看用户是否已输入（最多等 200ms，不阻塞列表刷新）
        if let Some(key) = read_key_timeout(Duration::from_millis(200)) {
            match key {
                'r' => {
                    scan.reset();
                    devices.clear();
                    println!("\x1b[33m已清空设备列表，重新扫描中…\x1b[0m");
                    last_poll = std::time::Instant::now();
                    continue;
                }
                '\u{3}' => {
                    // 终端若把 Ctrl-C 当作普通字节传给应用，也按统一取消路径处理。
                    if let Some(s) = shutdown {
                        s.store(true, Ordering::SeqCst);
                    }
                    return Err(anyhow!("用户取消发送"));
                }
                '\n' | '\r' | ' ' => {
                    if devices.is_empty() { continue; }
                    return Ok(devices[0].clone()); // 回车/空格=选第一个
                }
                c if c.is_ascii_digit() => {
                    let n = c.to_digit(10).unwrap() as usize;
                    if n == 0 || n > devices.len() {
                        println!("\x1b[31m编号 {n} 超出范围（当前 {} 台）\x1b[0m", devices.len());
                        continue;
                    }
                    return Ok(devices[n - 1].clone());
                }
                _ => {} // 忽略其他键
            }
        }
        // 每 2 秒读取一次扫描结果；只有列表有变化才更新显示
        if last_poll.elapsed() >= Duration::from_secs(2) {
            last_poll = std::time::Instant::now();
            if let Some(list) = scan.latest_list() {
                if list != devices {
                    devices = list; // 空列表 = 扫描线程清空信号，同步清空本地显示
                    render(&devices);
                }
            }
        }
        if std::time::Instant::now() >= deadline {
            return Err(anyhow!("选择超时（{}s），发送已取消", timeout.as_secs()));
        }
    }
}

// ============================ config ============================

pub fn config(args: &[String]) -> Result<()> {
    let (sub, rest) = match args.first().map(String::as_str) {
        Some(s) => (s, &args[1..]),
        None => {
            println!("用法: mta-rs config <list|get|set|autostart> [键 [值]]");
            return Ok(());
        }
    };
    match sub {
        "list" => {
            let c = mta_rs_core::config::load();
            println!("download_dir     = {}", c.download_dir);
            println!("auto_accept      = {}", c.auto_accept);
            println!("encrypt_receive  = {}", c.encrypt_receive);
            println!("autostart        = {}", mta_rs_core::config::autostart_enabled());
            println!("device_name      = {}", c.device_name);
            println!("ap_p2p_emulation = {}", c.ap_p2p_emulation);
            println!(
                "auto_resend_credentials = {}",
                c.auto_resend_credentials
            );
            println!("adv_brand        = 0x{:02x} ({})", c.adv_brand,
                mta_rs_core::brand::brand_name(c.adv_brand));
            println!("log_level        = {}", c.log_level);
            println!(
                "shutdown_timeout_secs = {}",
                c.shutdown_timeout_secs
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| "none".into())
            );
        }
        "get" => {
            let key = rest.first().ok_or_else(|| anyhow!("config get 需要键名"))?;
            let c = mta_rs_core::config::load();
            let v = match key.as_str() {
                "download_dir" => c.download_dir.clone(),
                "auto_accept" => c.auto_accept.to_string(),
                "encrypt_receive" => c.encrypt_receive.to_string(),
                "autostart" => mta_rs_core::config::autostart_enabled().to_string(),
                "device_name" => c.device_name.clone(),
                "ap_p2p_emulation" => c.ap_p2p_emulation.to_string(),
                "auto_resend_credentials" => c.auto_resend_credentials.to_string(),
                "adv_brand" => format!("0x{:02x}", c.adv_brand),
                "log_level" => c.log_level.to_string(),
                "shutdown_timeout_secs" => c
                    .shutdown_timeout_secs
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| "none".into()),
                _ => return Err(anyhow!("未知配置项: {key}")),
            };
            println!("{key} = {v}");
        }
        "set" => {
            let key = rest.first().ok_or_else(|| anyhow!("config set 需要键名"))?;
            let mut c = mta_rs_core::config::load();
            let value = rest.get(1).cloned();
            match key.as_str() {
                "adv_brand" => {
                    let v = match value {
                        Some(v) => parse_brand_arg(&v)?,
                        None => interactive_brand()?,
                    };
                    c.adv_brand = v;
                    println!("adv_brand = 0x{v:02x} ({})", mta_rs_core::brand::brand_name(v));
                }
                "shutdown_timeout_secs" => {
                    let v = value.ok_or_else(|| {
                        anyhow!("shutdown_timeout_secs 需要秒数（0 或 none = 不超时）")
                    })?;
                    let secs = parse_shutdown_timeout(&v)?;
                    c.shutdown_timeout_secs = secs;
                    println!(
                        "shutdown_timeout_secs = {}",
                        secs.map(|s| s.to_string())
                            .unwrap_or_else(|| "none".into())
                    );
                }
                "auto_accept"
                | "encrypt_receive"
                | "ap_p2p_emulation"
                | "auto_resend_credentials" => {
                    let v = value.ok_or_else(|| anyhow!("{key} 需要 true/false"))?;
                    let b = parse_bool(&v)?;
                    match key.as_str() {
                        "auto_accept" => c.auto_accept = b,
                        "encrypt_receive" => c.encrypt_receive = b,
                        "ap_p2p_emulation" => c.ap_p2p_emulation = b,
                        _ => c.auto_resend_credentials = b,
                    }
                    println!("{key} = {b}");
                }
                "download_dir" | "device_name" => {
                    let v = value.ok_or_else(|| anyhow!("{key} 需要值"))?;
                    if key == "download_dir" { c.download_dir = v.clone(); } else { c.device_name = v.clone(); }
                    println!("{key} = {v}");
                }
                "log_level" => {
                    let v = value.ok_or_else(|| anyhow!("log_level 需要值"))?;
                    let lv = match v.as_str() {
                        "error" => mta_rs_core::config::LogLevel::Error,
                        "warn" => mta_rs_core::config::LogLevel::Warn,
                        "info" => mta_rs_core::config::LogLevel::Info,
                        "debug" => mta_rs_core::config::LogLevel::Debug,
                        "trace" => mta_rs_core::config::LogLevel::Trace,
                        _ => return Err(anyhow!("未知日志级别: {v}")),
                    };
                    c.log_level = lv;
                    println!("log_level = {lv}");
                }
                _ => return Err(anyhow!("未知配置项: {key}")),
            }
            mta_rs_core::config::save(&c)?;
            println!("已保存到 {}", mta_rs_core::config::config_path().display());
        }
        "autostart" => {
            let v = rest.first().ok_or_else(|| anyhow!("autostart 需要 on/off"))?;
            match v.as_str() {
                "on" => mta_rs_core::config::set_autostart(true)?,
                "off" => mta_rs_core::config::set_autostart(false)?,
                _ => return Err(anyhow!("autostart 只接受 on/off")),
            }
            println!("autostart = {}", v);
        }
        _ => return Err(anyhow!("未知 config 子命令: {sub}")),
    }
    Ok(())
}

fn parse_bool(v: &str) -> Result<bool> {
    match v {
        "true" | "1" | "yes" => Ok(true),
        "false" | "0" | "no" => Ok(false),
        _ => Err(anyhow!("布尔值只能是 true/false")),
    }
}

fn parse_brand_arg(v: &str) -> Result<u8> {
    if let Ok(n) = v.parse::<u8>() { return Ok(n); }
    let trimmed = v.trim_start_matches("0x");
    u8::from_str_radix(trimmed, 16).map_err(|_| anyhow!("无效的 brand id: {v}"))
}

fn interactive_brand() -> Result<u8> {
    let choices = mta_rs_core::brand::brand_choices();
    let current = mta_rs_core::config::load().adv_brand;
    let mut lines = vec![
        format!("选择发送时声明的品牌（当前：{} 0x{current:02x}）",
            mta_rs_core::brand::brand_name(current)),
    ];
    for (i, (id, name)) in choices.iter().enumerate() {
        let mark = if *id == current { "  ← 当前" } else { "" };
        lines.push(format!("  [{}] {}（{}）{}", i + 1, name, id, mark));
    }
    prompt_box(&lines);
    print!("\x1b[36m请输入编号 [1-{}，回车=保留，q=取消]: \x1b[0m", choices.len());
    let _ = io::stdout().flush();
    match read_line(Some(Duration::from_secs(60)), None)? {
        None => Err(anyhow!("选择超时（60s），已取消")),
        Some(line) if line.is_empty() => Ok(current),
        Some(line) if line.eq_ignore_ascii_case("q") => Err(anyhow!("已取消")),
        Some(line) => {
            let n: usize = line.parse().map_err(|_| anyhow!("无效编号: {line}"))?;
            if n == 0 || n > choices.len() { return Err(anyhow!("编号超出范围")); }
            Ok(choices[n - 1].0)
        }
    }
}

// ============================ reset-bluetooth ============================

pub fn reset_bluetooth() -> Result<()> {
    // 使用 tokio 运行时执行异步 D-Bus 调用
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    rt.block_on(async {
        let conn = zbus::Connection::system().await?;
        let proxy = zbus::Proxy::new(
            &conn,
            "io.github.mta_rs.BluetoothReset",
            "/io/github/mta_rs/BluetoothReset",
            "io.github.mta_rs.BluetoothReset",
        ).await?;
        let summary: String = proxy.call("reset", &()).await?;
        println!("蓝牙复位完成: {summary}");
        Ok(())
    })
}
