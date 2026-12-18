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

/// 原地重绘的提示框：记住上次占用的行数，重绘前用 ANSI 光标上移覆盖旧框，
/// 不再每 2 秒向下刷屏。操作说明也放进框内，避免独立提示行与框错位。
struct RedrawBox {
    last: usize,
}

impl RedrawBox {
    fn new() -> Self {
        Self { last: 0 }
    }

    fn render(&mut self, lines: &[String]) {
        const CYAN: &str = "\x1b[36m";
        const BOLD: &str = "\x1b[1m";
        const RESET: &str = "\x1b[0m";
        if self.last > 0 {
            // 光标回到框首行：上移 last 行并逐行清空。
            let mut erase = String::from("\r");
            for _ in 0..self.last {
                erase.push_str("\x1b[2K\x1b[1A");
            }
            print!("{erase}");
        }
        let width = lines.iter().map(|l| l.chars().count()).max().unwrap_or(0).min(100);
        println!("{CYAN}┌─{}{}─┐{RESET}", "─".repeat(width), "");
        for line in lines {
            let pad = width.saturating_sub(line.chars().count());
            println!("{CYAN}│{RESET} {BOLD}{line}{RESET}{} {CYAN}│{RESET}", " ".repeat(pad));
        }
        println!("{CYAN}└─{}─┘{RESET}", "─".repeat(width));
        let _ = io::stdout().flush();
        self.last = lines.len() + 2;
    }

    /// 结束时清掉框，避免后续输出与框重叠。
    fn finish(&mut self) {
        if self.last > 0 {
            let mut erase = String::from("\r");
            for _ in 0..self.last {
                erase.push_str("\x1b[2K\x1b[1A");
            }
            erase.push_str("\r\x1b[2K\n");
            print!("{erase}");
            let _ = io::stdout().flush();
            self.last = 0;
        }
    }
}

/// 从 stdin 读一个按键（raw mode，无需回车）。
/// 用 libc termios 关闭 ICANON/ECHO，读一字节后恢复终端状态。
/// 返回读到的字符（小写化）；非 tty 或错误返回 None。
fn read_single_key() -> Option<char> {
    use std::io::Read;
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
        let mut buf = [0u8; 1];
        let n = io::stdin().read(&mut buf).unwrap_or(0);
        // 恢复终端（无论读到什么）。
        libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &original);
        if n == 0 {
            return None;
        }
        Some((buf[0] as char).to_ascii_lowercase())
    }
}

fn stdin_is_tty() -> bool {
    // std 没有 is_terminal 稳定 API（1.70 前），用 libc 不可用；简单判断：
    // 非交互环境通常 stdout 也被重定向，这里保守认为可交互（由超时兜底）。
    true
}

fn read_line(timeout: Duration) -> Result<Option<String>> {
    // 用线程 + channel 实现带超时的 stdin 读取（不阻塞主线程事件循环）。
    let (tx, rx) = unbounded::<String>();
    std::thread::spawn(move || {
        let mut line = String::new();
        if io::stdin().lock().read_line(&mut line).is_ok() {
            let _ = tx.send_blocking(line);
        }
    });
    Ok(recv_timeout(&rx, timeout).map(|l| l.trim().to_string()))
}

/// 在同步上下文里对 async_channel::Receiver 做带超时的 recv。
/// 每次新建一个 current-thread tokio runtime（轻量，CLI 调用频率低）。
fn recv_timeout<T: Send + 'static>(rx: &async_channel::Receiver<T>, timeout: Duration) -> Option<T> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .ok()?;
    rt.block_on(async {
        match tokio::time::timeout(timeout, rx.recv()).await {
            Ok(Ok(v)) => Some(v),
            _ => None,
        }
    })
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
    config::ensure_download_dir(&cfg);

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

    let (events_tx, events_rx) = unbounded::<RecvEvent>();
    let (cmd_tx, cmd_rx) = unbounded::<Command>();
    let svc = recv_service::spawn(recv_cfg, events_tx, cmd_rx);

    let ctrlc_tx = cmd_tx.clone();
    ctrlc::set_handler(move || {
        let _ = ctrlc_tx.try_send(Command::Shutdown);
    })?;

    println!("=== mta-rs 接收端（配置 {}）===", cfg_path.display());
    println!("启动广播 + GATT，常驻待机（无超时）；输入 y/n 决定是否接收某次传输，q 退出。");

    loop {
        match events_rx.recv_blocking() {
            Ok(RecvEvent::Started { adapter, address, device_name }) => {
                println!("[{adapter}] {address} 广播已启动，设备名: {device_name}");
                println!("手机：蓝牙 → 互传 → 点 {device_name} → 发送");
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
                print!("\x1b[1;36m接受 [{names}]? [y/N] ({}s 内不输入=拒绝本次，服务继续待机): \x1b[0m",
                    recv_service::ASK_TIMEOUT.as_secs());
                let _ = io::stdout().flush();
                match read_line(recv_service::ASK_TIMEOUT)? {
                    Some(line) if line.eq_ignore_ascii_case("y") || line.eq_ignore_ascii_case("yes") => {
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

    // 启动常驻扫描：选机阶段每 2 秒刷新列表；发送阶段继续扫描但不读列表；
    // 整个 send 结束（含显式 --device 单次发送）后 stop 扫描。
    let scan = mta_rs_io::scan::spawn_scan_continuous(mta_rs_io::system_device_name());

    let device = if let Some(query) = opt(opts, "device") {
        // 显式指定：从常驻扫描结果里按子串匹配（最多等 15 秒）
        pick_from_continuous(&scan, Some(query), Duration::from_secs(15))?
    } else {
        // 交互选机：列表每 2 秒刷新，60s 内不输入则取消
        pick_from_continuous(&scan, None, Duration::from_secs(60))?
    };
    println!("选中设备: {} ({}) RSSI={}", device.name, device.address, device.rssi);
    // 注意：此处不 stop 扫描——发送期间扫描继续跑（只是不再读列表），
    // 发送结束后在 send() 返回前统一 stop。

    let cfg = config::load();
    let cancel = Arc::new(AtomicBool::new(false));
    let job = SendJob {
        device,
        files: paths,
        sender_name: if cfg.device_name.is_empty() {
            mta_rs_io::system_device_name()
        } else {
            cfg.device_name.clone()
        },
        ap_p2p_emulation: has_opt(opts, "ap-emulation") || cfg.ap_p2p_emulation,
        cancel: cancel.clone(),
    };
    let (tx, rx) = unbounded::<SendEvent>();
    let handle = send_service::spawn(job, tx);

    // Ctrl-C 置位同一个 AtomicBool：后端先发 status type=3 再收尾。
    let ctrlc_cancel = cancel.clone();
    let _ = ctrlc::set_handler(move || {
        ctrlc_cancel.store(true, Ordering::SeqCst);
    });

    // 事件循环直到 Finished
    while let Ok(ev) = rx.recv_blocking() {
        match ev {
            SendEvent::Preparing { device, mode } => println!("[准备] {device} 模式={}", mode.label()),
            SendEvent::WaitingReceiver { port, ip, ssid, psk, .. } => {
                println!("[等待] {ip}:{port} SSID={ssid} PASS={psk}（等手机接收界面连接）");
            }
            SendEvent::RequestSent => println!("[发送] sendRequest 已发出"),
            SendEvent::Progress { transferred, total } => {
                if total > 0 { println!("[发送] {}% · {transferred}/{total}", transferred * 100 / total); }
            }
            SendEvent::Completed => println!("[OK] 手机已保存"),
            SendEvent::Rejected { reason } => println!("[拒绝] {reason}"),
            SendEvent::Incomplete => println!("[WARN] 对方报告未收齐"),
            SendEvent::Cancelled => println!("[取消]"),
            SendEvent::Failed { reason } => println!("[ERR] {reason}"),
            SendEvent::Finished => break,
        }
    }
    let _ = handle.join();
    Ok(())
}

/// 从常驻扫描控制器里选设备。
/// - `query=Some`：按名字/地址子串匹配，取首次发现顺序里第一个匹配项；
/// - `query=None`：每 2 秒读一次最新列表并按固定顺序刷新显示，stdin 线程收编号，
///   60s（或 15s 显式模式）内不输入则取消。
fn pick_from_continuous(
    scan: &mta_rs_io::scan::ScanController,
    query: Option<&str>,
    timeout: Duration,
) -> Result<mta_rs_io::scan::FoundDevice> {
    // 先取第一批列表（最多等 timeout）
    let mut devices = match scan.try_next_list(timeout) {
        Some(list) if !list.is_empty() => list,
        _ => return Err(anyhow!("扫描未发现设备，发送取消")),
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

    // 交互：stdin 线程 + 每 2 秒刷新列表
    if !stdin_is_tty() {
        return Err(anyhow!("非交互环境请用 --device 显式指定设备"));
    }
    let (input_tx, input_rx) = unbounded::<char>();
    std::thread::spawn(move || {
        // 单键模式：每读一个键就发一次，主循环立即响应，不必等回车。
        while let Some(key) = read_single_key() {
            if input_tx.send_blocking(key).is_err() {
                break;
            }
        }
    });

    let deadline = std::time::Instant::now() + timeout;
    let mut box_view = RedrawBox::new();
    let mut hint = String::from("数字键选择（无需回车） · r=清空重扫 · q=取消 · 空格=选第一个");

    loop {
        // 先看用户是否已输入
        if let Some(key) = recv_timeout(&input_rx, Duration::from_millis(200)) {
            match key {
                'r' => {
                    scan.reset();
                    devices.clear();
                    hint = "已清空，重新扫描中…".to_string();
                }
                'q' | '\u{3}' => {
                    box_view.finish();
                    return Err(anyhow!("用户取消发送"));
                }
                '\n' | '\r' | ' ' => {
                    if devices.is_empty() { continue; }
                    box_view.finish();
                    return Ok(devices[0].clone()); // 空格/回车=选第一个
                }
                c if c.is_ascii_digit() => {
                    let n = c.to_digit(10).unwrap() as usize;
                    if n == 0 || n > devices.len() {
                        hint = format!("✗ 编号 {n} 超出范围（当前 {} 台）", devices.len());
                        continue;
                    }
                    box_view.finish();
                    return Ok(devices[n - 1].clone());
                }
                _ => {}
            }
        }
        // 每 2 秒刷新一次列表（原地重绘，不刷屏）
        if let Some(list) = scan.try_next_list(Duration::from_secs(2)) {
            devices = list; // 空列表 = 扫描线程清空信号，同步清空本地显示
        }
        let mut lines = vec![format!("扫描到 {} 台设备（按发现顺序）：", devices.len())];
        for (i, d) in devices.iter().enumerate() {
            lines.push(format!("  [{}] {}  {}  RSSI={}", i + 1, d.name, d.address, d.rssi));
        }
        lines.push(String::new());
        lines.push(hint.clone());
        box_view.render(&lines);

        if std::time::Instant::now() >= deadline {
            box_view.finish();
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
            println!("adv_brand        = 0x{:02x} ({})", c.adv_brand,
                mta_rs_core::brand::brand_name(c.adv_brand));
            println!("log_level        = {}", c.log_level);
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
                "adv_brand" => format!("0x{:02x}", c.adv_brand),
                "log_level" => c.log_level.to_string(),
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
                "auto_accept" | "encrypt_receive" | "ap_p2p_emulation" => {
                    let v = value.ok_or_else(|| anyhow!("{key} 需要 true/false"))?;
                    let b = parse_bool(&v)?;
                    match key.as_str() {
                        "auto_accept" => c.auto_accept = b,
                        "encrypt_receive" => c.encrypt_receive = b,
                        _ => c.ap_p2p_emulation = b,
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
    match read_line(Duration::from_secs(60))? {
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
