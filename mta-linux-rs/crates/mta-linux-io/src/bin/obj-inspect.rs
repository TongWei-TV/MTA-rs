//! 只导出 advertisement 对象，不注册，用于检查属性序列化格式。

use anyhow::Result;
use std::collections::HashMap;
use tracing_subscriber::EnvFilter;
use zbus::zvariant::ObjectPath;

use mta_linux_io::advertising::{make_main_service_data, make_scan_service_data};
use mta_linux_io::{constants::*, device_name};

struct Adv {
    main_data: Vec<u8>,
    scan_data: Vec<u8>,
}

#[zbus::interface(name = "org.bluez.LEAdvertisement1")]
impl Adv {
    #[zbus(property, name = "Type")]
    fn adv_type(&self) -> String { "peripheral".to_string() }

    #[zbus(property, name = "ServiceUUIDs")]
    fn service_uuids(&self) -> Vec<String> { vec![ADV_SERVICE_UUID.to_string()] }

    #[zbus(property, name = "LocalName")]
    fn local_name(&self) -> String { device_name().to_string() }

    #[zbus(property, name = "Discoverable")]
    fn discoverable(&self) -> bool { true }

    #[zbus(property, name = "ServiceData")]
    fn service_data(&self) -> HashMap<String, Vec<u8>> {
        HashMap::from([(SD_MAIN_UUID.to_string(), self.main_data.clone())])
    }

    #[zbus(property, name = "ScanResponseServiceData")]
    fn scan_response_service_data(&self) -> HashMap<String, Vec<u8>> {
        HashMap::from([(SD_SCAN_UUID.to_string(), self.scan_data.clone())])
    }

    #[zbus(name = "Release")]
    fn release(&self) {}
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")))
        .with_target(false)
        .init();

    let conn = zbus::Connection::system().await?;
    conn.object_server().at(
        ObjectPath::try_from("/org/mta/advertisement0")?,
        Adv {
            main_data: make_main_service_data("C0:B5:D7:59:0F:D0", AdvProfile::Fixed),
            scan_data: make_scan_service_data(device_name(), "C0:B5:D7:59:0F:D0", AdvProfile::Fixed),
        },
    ).await?;
    let unique = conn.unique_name().map(|n| n.to_string()).unwrap_or_default();
    println!("唯一名: {unique}");
    println!("自省命令：gdbus introspect --system --dest {unique} --object-path /org/mta/advertisement0");
    println!("属性命令：gdbus call --system --dest {unique} --object-path /org/mta/advertisement0 --method org.freedesktop.DBus.Properties.GetAll org.bluez.LEAdvertisement1");
    tokio::time::sleep(std::time::Duration::from_secs(60)).await;
    Ok(())
}
