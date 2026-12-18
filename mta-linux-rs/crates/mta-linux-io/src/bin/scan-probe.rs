//! BLE 设备发现探针：调试发送方的设备发现链路。
//!
//! 用法：./scan-probe [秒数]（默认 10 秒）

use std::time::Duration;

use mta_linux_io::scan::{spawn_scan, ScanMessage};

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .with_target(false)
        .init();

    let secs: u64 = std::env::args()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(10);

    let rx = spawn_scan(Duration::from_secs(secs));
    while let Ok(msg) = rx.recv_blocking() {
        match msg {
            ScanMessage::Devices(devices) => {
                println!("\n发现 {} 台 MTA 设备：", devices.len());
                for d in devices {
                    println!("  - {} | {} | {} dBm", d.name, d.address, d.rssi);
                }
            }
            ScanMessage::Failed(reason) => eprintln!("扫描失败: {reason}"),
        }
    }
    Ok(())
}
