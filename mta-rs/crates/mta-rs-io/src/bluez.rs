//! BlueZ 适配器对象路径动态发现。
//!
//! 不能硬编码 `/org/bluez/hci0`：系统的蓝牙适配器未必叫 hci0（本机只有 hci1），
//! 硬编码会让所有打到 hci0 的 D-Bus 调用报 `UnknownObject`，导致广播/GATT 注册、
//! 可发现性设置全部失败。
//!
//! 发现方式和网卡（`detect_wireless_ifname`）一致：扫 `/sys/class/bluetooth/hciX`，
//! 优先 hci0，否则取字典序第一个，拼成 `/org/bluez/hciX`。

use anyhow::{anyhow, Result};

/// 发现 BlueZ 默认适配器的 D-Bus 对象路径（如 `/org/bluez/hci1`）。
///
/// 规则与 `bluer::Session::default_adapter()` 一致：优先 hci0，否则字典序第一个。
pub fn adapter_path() -> Result<String> {
    let mut names: Vec<String> = Vec::new();
    let entries = std::fs::read_dir("/sys/class/bluetooth")
        .map_err(|e| anyhow!("读取 /sys/class/bluetooth 失败: {e}"))?;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with("hci") && name[3..].chars().all(|c| c.is_ascii_digit()) {
            names.push(name);
        }
    }

    if names.is_empty() {
        return Err(anyhow!("/sys/class/bluetooth 下未发现 hciX 适配器"));
    }

    let chosen = if names.iter().any(|n| n == "hci0") {
        "hci0".to_string()
    } else {
        names.sort();
        names.remove(0)
    };
    Ok(format!("/org/bluez/{chosen}"))
}
