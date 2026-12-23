//! MTA 接收端 CLI（常驻）。
//!
//! 运行：`cargo run -p mta-rs-receiver --bin receive`
//! 发送端互传列表出现 `MTA-Debian`，点发送即可。

use std::path::PathBuf;
use std::time::Duration;

use anyhow::Result;
use async_channel::unbounded;
use mta_rs_io::SessionEvent;
use mta_rs_receiver::{service, Command, Config, Event};
use tracing_subscriber::EnvFilter;

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .with_target(false)
        .init();

    let (events_tx, events_rx) = unbounded::<Event>();
    let (cmd_tx, cmd_rx) = unbounded::<Command>();

    let config = Config {
        download_dir: PathBuf::from("received_files"),
        auto_accept: true,
        device_name: mta_rs_io::client_name().to_string(),
        encrypt_receive: false,
    };
    println!("=== mta-rs-receiver 接收端（广播 + GATT）===");
    let svc = service::spawn(config, events_tx, cmd_rx);

    let ctrlc_tx = cmd_tx.clone();
    ctrlc::set_handler(move || {
        println!("\n收到 Ctrl-C，撤销广播与 GATT…");
        let _ = ctrlc_tx.try_send(Command::ForceShutdown);
    })?;

    let mut last_decile = 0u8;
    // 关蓝牙后心跳仍会报实例 1（BlueZ 不注销客户端），CLI 也跟着静默。
    let mut bt_on = true;
    loop {
        match events_rx.recv_blocking() {
            Ok(Event::Started {
                adapter,
                address,
                device_name,
            }) => {
                println!();
                println!("================================================================");
                println!("  适配器: {adapter} ({address})");
                println!("  广播已启动，设备名: {device_name}");
                println!("  GATT：CHAR_STATUS(read) / CHAR_P2P(write)");
                println!();
                println!("  发送端：蓝牙 → 互传/分享 → 点 `{device_name}` → 发送文件");
                println!("  Ctrl-C 退出");
                println!("================================================================");
                println!();
            }
            Ok(Event::DeviceName { name }) => {
                println!("
[NAME] 设备名已更新: {name}");
            }
            Ok(Event::WaitingBluetooth { blocked }) => {
                if blocked {
                    tracing::warn!("[BLE] 蓝牙被软阻塞（rfkill），等待用户开启…");
                } else {
                    tracing::warn!("[BLE] 蓝牙未开启，等待…");
                }
            }
            Ok(Event::Power { on, blocked }) => {
                bt_on = on;
                if on {
                    tracing::info!("[BLE] 蓝牙已上电（PropertiesChanged），广播应已恢复");
                } else if blocked {
                    tracing::warn!("[BLE] 蓝牙被软阻塞（rfkill），等待用户开启…");
                } else {
                    tracing::warn!("[BLE] 蓝牙已关闭，等待开启…");
                }
            }
            Ok(Event::Ble { instances }) => {
                if !bt_on {
                    continue;
                }
                match instances {
                    Some(1) => tracing::info!("[BLE] 心跳：广播实例 1，等待发送端…"),
                    Some(n) if n > 1 => tracing::warn!(
                        "[BLE] 广播实例 {n}（有多余/泄漏实例）。若发送端搜不到，执行 systemctl try-restart bluetooth"
                    ),
                    Some(_) => tracing::warn!("[BLE] ⚠ 广播实例为 0，发送端搜不到；重启本程序"),
                    None => tracing::warn!("[BLE] 读不到 ActiveInstances"),
                }
            }
            Ok(Event::Session(SessionEvent::Request {
                task_id,
                files,
                total_size,
            })) => {
                println!(
                    "\n[REQ] task={task_id} 文件 {} 个，共 {} 字节",
                    files.len(),
                    total_size
                );
                for f in &files {
                    println!("      - {} ({})", f.name, f.size);
                }
            }
            Ok(Event::Session(SessionEvent::Progress {
                transferred,
                total,
                ..
            })) => {
                let pct = if total > 0 {
                    (transferred.saturating_mul(100) / total).min(100) as u8
                } else {
                    0
                };
                let decile = pct / 10;
                if decile > last_decile || (total > 0 && transferred == total) {
                    last_decile = decile;
                    if total > 0 {
                        println!("[DL] {pct}% · {transferred} / {total} 字节");
                    } else {
                        println!("[DL] {transferred} 字节");
                    }
                }
            }
            Ok(Event::Session(SessionEvent::Saved { files, .. })) => {
                println!("\n[OK] 已保存 {} 个文件：", files.len());
                for f in files {
                    println!("      {}", f.display());
                }
                last_decile = 0;
            }
            Ok(Event::Session(SessionEvent::Failed { reason, .. }))
            | Ok(Event::Session(SessionEvent::PreSessionFailed { reason, .. })) => {
                println!("\n[ERR] {reason}");
            }
            Ok(Event::Session(SessionEvent::Rejected { task_id })) => {
                println!("\n[REQ] 已拒绝 {task_id}");
            }
            Ok(Event::Session(SessionEvent::Incomplete {
                received,
                expected,
                ..
            })) => {
                let detail = match received {
                    Some(n) => format!("已收 {n} / 共 {expected} 个文件"),
                    None => format!("对方报告文件未收齐（共 {expected} 个）"),
                };
                println!("\n[WARN] 文件未收齐: {detail}");
                last_decile = 0;
            }
            Ok(Event::Session(SessionEvent::PeerTerminated { reason, .. })) => {
                println!("\n[STOP] 传输被对方终止: {reason}");
                last_decile = 0;
            }
            Ok(Event::Session(SessionEvent::CancelledByUser { task_id })) => {
                println!("\n[CANCEL] 已取消接收: {task_id}");
                last_decile = 0;
            }
            Ok(Event::Session(SessionEvent::Text { text, .. })) => {
                println!("\n[TEXT] {text}");
            }
            Ok(Event::AdvRetrying { message }) => {
                tracing::warn!(
                    "[BLE] 广播注册失败，服务会自动重试；请手动关闭再打开蓝牙。\n{message}"
                );
            }
            Ok(Event::Error { message }) => {
                eprintln!("\n[FATAL] {message}");
                eprintln!(
                    "提示：若广播起不来，先在系统设置里关闭再打开蓝牙；\
                     仍失败再 systemctl try-restart bluetooth"
                );
            }
            Ok(Event::Stopped) => break,
            Err(_) => break,
        }
    }

    // 给服务线程一点时间完成注销
    std::thread::sleep(Duration::from_millis(200));
    svc.join().ok();
    println!("完成，已释放广播与 GATT");
    Ok(())
}
