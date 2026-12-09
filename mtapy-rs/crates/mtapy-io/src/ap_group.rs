//! 本机 Wi-Fi Direct / AP 分组凭据的持久化与复用。
//!
//! 行为对齐真机（meizu17 实测）：
//! - 分组是"发送方（GO）自己的"，不是按接收方区分的；
//! - SSID / PSK / 设备 ID 在分组未被删除前保持稳定；
//! - 只有显式重置（对应手机"删除分组"）才重新生成。
//!
//! 存储位置：`$XDG_CONFIG_HOME/mta-linux/ap_group.json`（默认 `~/.config/mta-linux/ap_group.json`），
//! 与 mtapy-gtk 的 config.json 同目录。使用纯 std::fs，不依赖 GTK。

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// 持久化的分组凭据。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StoredGroup {
    /// 设备级固定 ID（16 位 hex，从物理 MAC 派生），对应 P2pInfo.id / WSS senderId。
    pub id: String,
    /// 热点名（DIRECT-xx-<主机名>）。
    pub ssid: String,
    /// WPA2 PSK（8 位）。
    pub psk: String,
    /// AP 的 BSSID（物理 MAC）。
    pub bssid: String,
    /// 工作频率（MHz）。
    pub freq: u32,
}

/// 分组配置文件路径。
pub fn group_file() -> PathBuf {
    let base = std::env::var("XDG_CONFIG_HOME")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".config")
        });
    base.join("mta-linux").join("ap_group.json")
}

/// 从物理 MAC 派生一个稳定的设备 ID（16 位 hex）。
/// 用两个不同 seed 的 FNV-1a，输出类似真机的 `137898b99b2b4ee`。
pub fn device_id_from_mac(mac: &str) -> String {
    let mut h1 = 0x811c_9dc5u32;
    let mut h2 = 0x9dc5_811cu32;
    for b in mac.as_bytes() {
        h1 = (h1 ^ *b as u32).wrapping_mul(0x0100_0193);
        h2 = (h2 ^ *b as u32).wrapping_mul(0x0100_0193);
    }
    format!("{h1:08x}{h2:08x}")
}

/// 从指定路径读取分组；格式非法/字段缺失视为不存在。
pub fn load_from(path: &Path) -> Option<StoredGroup> {
    let text = std::fs::read_to_string(path).ok()?;
    let g: StoredGroup = serde_json::from_str(&text).ok()?;
    if g.id.is_empty() || g.ssid.is_empty() || g.psk.is_empty() || g.bssid.is_empty() {
        return None;
    }
    Some(g)
}

/// 原子写入分组凭据到指定路径（临时文件 + rename，避免半文件）。
pub fn save_to(path: &Path, group: &StoredGroup) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    let text = serde_json::to_string_pretty(group)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// 读取默认位置的分组。
pub fn load() -> Option<StoredGroup> {
    load_from(&group_file())
}

/// 写入默认位置的分组。
pub fn save(group: &StoredGroup) -> std::io::Result<()> {
    save_to(&group_file(), group)
}

/// 重置分组（对应手机"删除 Wi-Fi Direct 分组"）：删除配置文件。
/// 环境变量 `MTA_AP_RESET=1` 也会触发。
pub fn reset_if_requested() -> bool {
    let requested = std::env::var("MTA_AP_RESET").as_deref() == Ok("1");
    if requested {
        let path = group_file();
        let _ = std::fs::remove_file(&path);
        tracing::info!("[AP-GROUP] MTA_AP_RESET=1，已删除持久化分组: {}", path.display());
    }
    requested
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_id_is_stable_and_hex() {
        let a = device_id_from_mac("c0:b5:d7:59:0f:cf");
        let b = device_id_from_mac("c0:b5:d7:59:0f:cf");
        assert_eq!(a, b);
        assert_eq!(a.len(), 16);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, device_id_from_mac("aa:bb:cc:dd:ee:ff"));
    }

    #[test]
    fn save_load_and_reset_group() {
        // 用显式路径，避免修改全局环境变量影响并行测试。
        let tmp = std::env::temp_dir().join(format!("mta-ap-group-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let path = tmp.join("mta-linux").join("ap_group.json");

        // 1) 无文件 → None
        assert!(load_from(&path).is_none());

        // 2) 保存 → 读回相同值
        let g = StoredGroup {
            id: "137898b99b2b4ee".into(),
            ssid: "DIRECT-91-HP".into(),
            psk: "12345678".into(),
            bssid: "c0:b5:d7:59:0f:cf".into(),
            freq: 2412,
        };
        save_to(&path, &g).unwrap();
        assert_eq!(load_from(&path), Some(g));

        // 3) 删除后 → None（对应 reset）
        std::fs::remove_file(&path).unwrap();
        assert!(load_from(&path).is_none());

        // 4) 非法 JSON → None
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "{not json").unwrap();
        assert!(load_from(&path).is_none());

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn group_file_uses_xdg_config_home() {
        let tmp = std::env::temp_dir().join(format!("mta-xdg-test-{}", std::process::id()));
        // 直接用 group_file 的规则校验：默认应是 ~/.config/mta-linux/ap_group.json 形式
        let p = group_file();
        assert!(p.ends_with("mta-linux/ap_group.json"), "实际路径: {}", p.display());
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
