//! BLE 连接 + GATT 读取调试探针。

use std::time::Duration;

#[tokio::main(flavor = "current_thread")]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter("info")
        .with_target(false)
        .init();

    let rx = mta_linux_io::scan::spawn_scan(Duration::from_secs(6));
    let dev = tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            match rx.recv().await {
                Ok(mta_linux_io::scan::ScanMessage::Devices(list)) => {
                    if let Some(d) = list.first() {
                        println!("FOUND: {} {}", d.name, d.address);
                        return d.clone();
                    }
                }
                Ok(mta_linux_io::scan::ScanMessage::Failed(e)) => println!("scan failed: {e}"),
                Err(_) => break,
            }
        }
        panic!("no device")
    })
    .await?;

    let session = bluer::Session::new().await?;
    let adapter = session.default_adapter().await?;
    let addr: bluer::Address = dev.address.parse()?;
    match mta_linux_io::ble_client::read_device_info(&adapter, addr).await {
        Ok((_dev, info)) => println!("INFO JSON: {info}"),
        Err(e) => println!("FAILED: {e:#}"),
    }
    Ok(())
}
