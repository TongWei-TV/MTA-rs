//! 通过 GNOME SettingsDaemon 的会话 D-Bus 解除蓝牙软阻塞（不需要 root）。
//!
//! GNOME 快捷设置关蓝牙时会写 `BluetoothAirplaneMode=true`，
//! 由 gsd-rfkill 落到 `/sys/class/rfkill/*/soft`。
//! 把它设回 false，gsd 会 unblock 并把适配器重新上电。

use gtk::gio;
use gtk::glib::prelude::*;

const BUS: &str = "org.gnome.SettingsDaemon.Rfkill";
const PATH: &str = "/org/gnome/SettingsDaemon/Rfkill";

/// 解除蓝牙航空模式/软阻塞。同步 D-Bus 调用，放到后台线程跑。
pub fn unblock_bluetooth() -> Result<(), String> {
    let conn = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE)
        .map_err(|e| format!("连接会话 D-Bus 失败: {e}"))?;

    // Properties.Set 的第三个参数必须是 variant（签名 ssv），
    // 不能直接塞 bool（会变成 ssb，SettingsDaemon 报 UnknownMethod）。
    let value = gtk::glib::Variant::from_variant(&false.to_variant());
    let args = gtk::glib::Variant::tuple_from_iter([
        BUS.to_variant(),
        "BluetoothAirplaneMode".to_variant(),
        value,
    ]);

    conn.call_sync(
        Some(BUS),
        PATH,
        "org.freedesktop.DBus.Properties",
        "Set",
        Some(&args),
        None,
        gio::DBusCallFlags::NONE,
        5000,
        gio::Cancellable::NONE,
    )
    .map_err(|e| format!("解除蓝牙软阻塞失败: {e}"))?;

    Ok(())
}
