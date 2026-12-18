//! 本地假手机：验证 wss.rs 的 TLS/WebSocket 会话与下载逻辑。
//!
//! 用法：wss-probe 127.0.0.1 9443 /tmp/out
//! 配套脚本：.run/fake_phone.py
//! 加 `events` 参数可打印 SessionEvent 序列（用例4验证 PeerTerminated）。
//!   wss-probe 127.0.0.1 9443 /tmp/out events

use anyhow::Result;
use std::path::Path;

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .with_target(false)
        .init();

    let mut args = std::env::args().skip(1);
    let host = args.next().unwrap_or_else(|| "127.0.0.1".to_string());
    let port: u16 = args.next().unwrap_or_else(|| "9443".to_string()).parse()?;
    let out = args.next().unwrap_or_else(|| "/tmp/mta_out".to_string());
    let print_events = args.next().as_deref() == Some("events");

    if print_events {
        let (tx, rx) = async_channel::unbounded::<mta_linux_io::events::SessionEvent>();
        let printer = tokio::spawn(async move {
            while let Ok(ev) = rx.recv().await {
                println!("[EVENT] {ev:?}");
            }
        });
        let ctl = mta_linux_io::SessionCtl::with_cancel(Some(tx), None, Default::default());
        let result = mta_linux_io::wss::run_session(&host, port, Path::new(&out), &ctl).await;
        drop(ctl);
        let _ = printer.await;
        result
    } else {
        mta_linux_io::wss::run_session(&host, port, Path::new(&out), &mta_linux_io::SessionCtl::none())
            .await
    }
}
