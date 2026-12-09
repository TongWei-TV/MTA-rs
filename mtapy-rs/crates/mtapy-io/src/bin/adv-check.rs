//! 验证广播 + 扫描响应是否生效。
//!
//! 运行：cargo run -p mtapy-io --bin adv-check
//!
//! 成功标志：打印“广播已启动”，且手机互传列表里出现 `MTA-Debian`。

use anyhow::{Context, Result};
use std::time::Duration;
use tracing_subscriber::EnvFilter;

use mtapy_io::{device_name, ensure_connectable, register_advertisement, AdvProfile};

/// bluetoothd 刚崩过时会有几秒不可用，重试几次。
const RETRIES: usize = 4;

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .with_target(false)
        .init();

    println!("=== mtapy-io 广播验证（主广播 + 扫描响应）===");

    let (profile, bad) = AdvProfile::from_env_or_default();
    if let Some(b) = bad {
        eprintln!("未知 MTA_ADV_PROFILE={b}，回退到 {}", profile.name());
    }
    println!("广播 profile：{}", profile.name());

    let session = bluer::Session::new()
        .await
        .context("无法连接 BlueZ（bluetoothd 在跑吗？）")?;
    let adapter = session
        .default_adapter()
        .await
        .context("找不到默认蓝牙适配器")?;
    let addr = adapter.address().await?;
    println!("适配器: {} ({addr})", adapter.name());

    let conn = zbus::Connection::system().await?;
    ensure_connectable(&conn).await?;

    let mut guard = None;
    let mut last_err = None;
    for attempt in 1..=RETRIES {
        match register_advertisement(&conn, &addr.to_string(), profile, device_name()).await {
            Ok(g) => {
                guard = Some(g);
                break;
            }
            Err(e) => {
                eprintln!("第 {attempt}/{RETRIES} 次注册失败: {e}");
                last_err = Some(e);
                if attempt < RETRIES {
                    tokio::time::sleep(Duration::from_secs(4)).await;
                }
            }
        }
    }
    let mut guard = guard.ok_or_else(|| {
        last_err.unwrap_or_else(|| anyhow::anyhow!("RegisterAdvertisement 连续失败"))
    })?;

    println!();
    println!("================================================================");
    println!("  广播已启动。扫描响应已带设备名: {}", device_name());
    println!();
    println!("  手机验证：设置 → 蓝牙 → 互传/分享，刷新设备列表，");
    println!("           应能看到 `{}`，点击应开始配对/传文件。", device_name());
    println!();
    println!("  按 Ctrl-C 退出（会显式撤销广播，释放实例）。");
    println!("================================================================");
    println!();

    tokio::signal::ctrl_c().await?;
    println!("\n收到 Ctrl-C，撤销广播…");
    guard.unregister().await?;
    tokio::time::sleep(Duration::from_millis(300)).await;
    println!("完成，实例已释放");
    Ok(())
}
