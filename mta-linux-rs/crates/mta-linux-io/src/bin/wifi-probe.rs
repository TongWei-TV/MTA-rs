//! 只测 WiFi 连接逻辑：wifi-probe <ssid> <psk> <bssid>

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .with_target(false)
        .init();

    let mut a = std::env::args().skip(1);
    let ssid = a.next().expect("ssid");
    let psk = a.next().expect("psk");
    let mac = a.next().unwrap_or_default();

    match mta_linux_io::wifi::connect_p2p(&ssid, &psk, &mac).await {
        Some(host) => println!("connected, GO = {host}"),
        None => println!("connect_p2p 失败"),
    }
}
