//! 通信采集模式：启动接收服务 + 自动配对 Agent + BlueZ 事件监控，
//! 把从启动到接收完成的每一次通信（原始字节 + 解析后字段 + 解密信息）
//! 以 [CAP] 前缀打印到 stdout，由外层 tee 到日志文件。
//!
//! 运行（在仓库根目录）：
//!   ./run_capture.sh
//! 或者：
//!   cd mta-rs && cargo run -p mta-rs-receiver --bin capture 2>&1 | tee ../capture.log

use std::path::PathBuf;
use std::time::Duration;

use anyhow::Result;
use async_channel::unbounded;
use mta_rs_io::SessionEvent;
use mta_rs_receiver::{service, Command, Config, Event};
use tracing_subscriber::EnvFilter;

fn init_logging() {
    // 带时间戳（毫秒），方便按时间顺序排列通信
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .with_target(false)
        .with_timer(tracing_subscriber::fmt::time::SystemTime)
        .with_ansi(false)
        .init();
}

#[tokio::main]
async fn main() -> Result<()> {
    init_logging();

    println!("================================================================");
    println!("  MTA 全量通信采集模式");
    println!("  采集启动时间: {}", chrono_local_now());
    println!("  所有 [CAP] 日志 = 一次通信的原始数据 + 解析结果");
    println!("  日志同时写入 capture.log（由 run_capture.sh tee）");
    println!("================================================================");

    // 注册自动配对 Agent + 监控 BlueZ 事件
    let conn = zbus::Connection::system().await?;
    let agent_guard = match mta_rs_io::bluez_monitor::register_capture_agent(&conn).await {
        Ok(g) => {
            println!("  自动配对 Agent: 已注册（红米申请配对会自动同意）");
            Some(g)
        }
        Err(e) => {
            eprintln!("  自动配对 Agent: 注册失败: {e}（配对可能卡住）");
            None
        }
    };
    if let Err(e) = mta_rs_io::bluez_monitor::monitor_bluez_events(conn.clone()).await {
        eprintln!("  BlueZ 事件监控: 启动失败: {e}");
    }

    let (events_tx, events_rx) = unbounded::<Event>();
    let (cmd_tx, cmd_rx) = unbounded::<Command>();

    let config = Config {
        download_dir: PathBuf::from("received_files"),
        auto_accept: true, // 自动接收，避免用户交互打断采集
        device_name: mta_rs_io::client_name().to_string(),
        encrypt_receive: false,
    };
    println!("  自动接收: 开启（收到文件请求直接接受）");
    println!("  下载目录: received_files");
    println!();
    println!("  >>> 现在请在红米发送端上操作：互传 → 选 MTA-Debian → 发送文件");
    println!("  >>> 采集中…（Ctrl-C 结束）");
    println!();

    let svc = service::spawn(config, events_tx, cmd_rx);

    let ctrlc_tx = cmd_tx.clone();
    ctrlc::set_handler(move || {
        println!("\n收到 Ctrl-C，撤销广播与 GATT…");
        let _ = ctrlc_tx.try_send(Command::ForceShutdown);
    })?;

    let mut bt_on = true;
    loop {
        match events_rx.recv().await {
            Ok(Event::Started { adapter, address, device_name }) => {
                println!("[CAP][SVC] 服务已启动 adapter={adapter} addr={address} name={device_name}");
            }
            Ok(Event::Power { on, .. }) => bt_on = on,
            Ok(Event::Ble { instances }) => {
                if bt_on {
                    tracing::info!("[CAP][HB] 广播实例={instances:?}");
                }
            }
            Ok(Event::Session(SessionEvent::Request { task_id, files, total_size })) => {
                println!("[CAP][REQ] task={task_id} 文件={} 个 共={total_size} 字节", files.len());
                for f in &files {
                    println!("[CAP][REQ]   - {} ({})", f.name, f.size);
                }
            }
            Ok(Event::Session(SessionEvent::Progress { transferred, total, .. })) => {
                tracing::info!("[CAP][PROGRESS] {transferred}/{total}");
            }
            Ok(Event::Session(SessionEvent::Saved { files, .. })) => {
                println!("[CAP][SAVED] {} 个文件", files.len());
                for f in &files {
                    println!("[CAP][SAVED]   {}", f.display());
                }
            }
            Ok(Event::Session(SessionEvent::Failed { reason, .. }))
            | Ok(Event::Session(SessionEvent::PreSessionFailed { reason, .. })) => {
                println!("[CAP][FAILED] {reason}");
            }
            Ok(Event::Session(SessionEvent::Rejected { task_id })) => {
                println!("[CAP][REJECTED] {task_id}");
            }
            Ok(Event::Session(SessionEvent::Text { text, .. })) => {
                println!("[CAP][TEXT] {text}");
            }
            Ok(Event::Error { message }) => {
                println!("[CAP][FATAL] {message}");
            }
            Ok(Event::DeviceName { name }) => {
                println!("[CAP][SVC] 设备名已更新: {name}");
            }
            Ok(Event::Stopped) => break,
            Err(_) => break,
            _ => {}
        }
    }

    drop(agent_guard);
    tokio::time::sleep(Duration::from_millis(200)).await;
    svc.join().ok();
    println!("采集结束：{}", chrono_local_now());
    Ok(())
}

fn chrono_local_now() -> String {
    // 用 system 时间的 UTC+8 近似显示（仅用于日志标题，精确时间看每行 tracing 时间戳）
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let secs = secs + 8 * 3600; // UTC+8
    let days = secs / 86400;
    let rem = secs % 86400;
    let (y, m, d) = civil_from_days(days as i64);
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02} +08:00", rem / 3600, (rem % 3600) / 60, rem % 60)
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let mut y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    y += if m <= 2 { 1 } else { 0 };
    (y, m, d)
}
