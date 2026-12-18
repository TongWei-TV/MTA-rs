//! 蓝牙相关的系统交互：
//! - unblock_bluetooth()：通过 GNOME SettingsDaemon 的会话 D-Bus 解除软阻塞（无需 root）。
//! - reset_bluetooth()：通过 root helper 的系统 D-Bus + polkit 授权复位蓝牙（无需裸 pkexec）。
//!
//! 两者都是同步 D-Bus 调用，放到后台线程跑。

use gtk::gio;
use gtk::glib::{self, prelude::*};
use gtk::gio::prelude::DBusProxyExt;

const BUS: &str = "org.gnome.SettingsDaemon.Rfkill";
const PATH: &str = "/org/gnome/SettingsDaemon/Rfkill";

const BT_RESET_BUS: &str = "io.github.mtalinux.BluetoothReset";
const BT_RESET_PATH: &str = "/io/github/mtalinux/BluetoothReset";
const BT_RESET_IFACE: &str = "io.github.mtalinux.BluetoothReset";

/// 解除蓝牙航空模式/软阻塞。同步 D-Bus 调用，放到后台线程跑。
pub fn unblock_bluetooth() -> Result<(), String> {
    let conn = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE)
        .map_err(|e| format!("连接会话 D-Bus 失败: {e}"))?;

    // Properties.Set 的第三个参数必须是 variant（签名 ssv），
    // 不能直接塞 bool（会变成 ssb，SettingsDaemon 报 UnknownMethod）。
    let value = glib::Variant::from_variant(&false.to_variant());
    let args = glib::Variant::tuple_from_iter([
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

/// 调用 root helper 复位蓝牙：优先注销 MTA 自己的广播/GATT，
/// 必要时才 try-restart bluetoothd。授权由 polkit 统一处理（系统弹窗），
/// 本进程不再直接 pkexec 任何命令。
pub fn reset_bluetooth() -> Result<String, String> {
    let conn = gio::bus_get_sync(gio::BusType::System, gio::Cancellable::NONE)
        .map_err(|e| format!("连接系统 D-Bus 失败: {e}"))?;
    let proxy = gio::DBusProxy::new_sync(
        &conn,
        gio::DBusProxyFlags::NONE,
        None,
        Some(BT_RESET_BUS),
        BT_RESET_PATH,
        BT_RESET_IFACE,
        gio::Cancellable::NONE,
    )
    .map_err(|e| format!("连接蓝牙复位服务失败（mta-linux-bt-helper 未安装或未启动？）: {e}"))?;

    // polkit 可能弹密码框等待用户交互，超时放宽到 60 秒。
    let reply = proxy
        .call_sync(
            "Reset",
            None::<&glib::Variant>,
            gio::DBusCallFlags::NONE,
            60_000,
            gio::Cancellable::NONE,
        )
        .map_err(|e| {
            format!(
                "复位蓝牙失败（请确认已安装 mta-linux-bt-helper 且系统有 polkit 认证代理）: {e}"
            )
        })?;
    // D-Bus 返回类型是 s，但消息体是单元素元组 (s)，要用 child_value(0) 取。
    let summary = reply
        .child_value(0)
        .str()
        .map(|s| s.to_string())
        .unwrap_or_default();
    Ok(summary)
}
