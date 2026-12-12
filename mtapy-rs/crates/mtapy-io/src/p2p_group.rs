//! 本机 Wi-Fi Direct / AP 分组凭据的持久化与复用。
//!
//! 行为对齐真机（meizu17 实测）：
//! - 分组是"发送方（GO）自己的"，不是按接收方区分的；
//! - SSID / PSK / 设备 ID 在分组未被删除前保持稳定；
//! - 只有显式重置（对应手机"删除分组"）才重新生成。
//!
//! 存储位置：`$XDG_CONFIG_HOME/mta-linux/p2p_group.json`（默认 `~/.config/mta-linux/p2p_group.json`），
//! 与 mtapy-gtk 的 config.json 同目录。使用纯 std::fs，不依赖 GTK。
//! 旧版本 `ap_group.json` 仍可读取，首次保存/重置时迁移到新文件名（旧文件不删除，便于回退）。

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// 持久化的分组凭据。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StoredGroup {
    /// 设备级id（生成规则：进程内静态 UUID v4 的 32 位 hex，重启换新），对应 P2pInfo.id / WSS senderId。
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

/// 分组配置文件名（P2P GO 与普通 AP 共用同一份凭据）。
pub const GROUP_FILE_NAME: &str = "p2p_group.json";
/// 旧版文件名，仅用于兼容读取/迁移。
pub const LEGACY_GROUP_FILE_NAME: &str = "ap_group.json";

fn config_dir() -> PathBuf {
    let base = std::env::var("XDG_CONFIG_HOME")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".config")
        });
    base.join("mta-linux")
}

/// 分组配置文件路径（新文件名）。
pub fn group_file() -> PathBuf {
    config_dir().join(GROUP_FILE_NAME)
}

/// 旧版分组配置文件路径（兼容读取用）。
pub fn legacy_group_file() -> PathBuf {
    config_dir().join(LEGACY_GROUP_FILE_NAME)
}

/// 读取分组：优先新文件；不存在时回退旧文件并迁移到新文件名。
///
/// 迁移只做一次「读取 + 原子写入」，**不删除旧文件**，回退时删除新文件即可恢复。
/// 新文件已存在时即使旧文件更新也不覆盖（以新路径为准，避免回写造成混乱）。
fn migrate_legacy(path: &Path) -> Option<StoredGroup> {
    let legacy = legacy_group_file();
    if path == legacy || !legacy.exists() {
        return None;
    }
    let group = load_from(&legacy)?;
    if let Err(e) = save_to(path, &group) {
        tracing::warn!(
            "[P2P-GROUP] 旧分组 {} 迁移到 {} 失败（下次仍会回退读取）: {e}",
            legacy.display(),
            path.display()
        );
        return Some(group);
    }
    tracing::info!(
        "[P2P-GROUP] 分组配置已迁移: {} → {}（旧文件保留以便回退）",
        legacy.display(),
        path.display()
    );
    Some(group)
}

/// 本机设备级id（生成规则：进程内静态 UUID v4 的 32 位 hex），供分组/P2pInfo 复用。
///
/// 实现在 [`crate::device_id`]。注意：按真机规则该 id **不持久化**，
/// 进程重启后会换新（与 P2pInfo.id / 主广播 / 名字帧同源）。
pub fn local_device_id() -> String {
    crate::device_id::local_device_id()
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

/// 读取默认位置的分组：优先新文件名，不存在则回退旧文件并迁移。
pub fn load() -> Option<StoredGroup> {
    let path = group_file();
    load_from(&path).or_else(|| migrate_legacy(&path))
}

/// 写入默认位置（新文件名）的分组。
pub fn save(group: &StoredGroup) -> std::io::Result<()> {
    save_to(&group_file(), group)
}

/// 重置分组（对应手机"删除 Wi-Fi Direct 分组"）：删除配置文件。
/// 环境变量 `MTA_P2P_RESET=1` 也会触发。新、旧两个文件名都删，避免重置后又被旧文件污染。
pub fn reset_if_requested() -> bool {
    let requested = std::env::var("MTA_P2P_RESET").as_deref() == Ok("1");
    if requested {
        for path in [group_file(), legacy_group_file()] {
            if path.exists() {
                let _ = std::fs::remove_file(&path);
                tracing::info!("[P2P-GROUP] MTA_P2P_RESET=1，已删除持久化分组: {}", path.display());
            }
        }
    }
    requested
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_id_is_process_stable_uuid_hex() {
        let a = local_device_id();
        assert_eq!(a, local_device_id(), "进程内应恒定");
        assert_eq!(a.len(), 32);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn save_load_and_reset_group() {
        // 用显式路径，避免修改全局环境变量影响并行测试。
        let tmp = std::env::temp_dir().join(format!("mta-ap-group-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let path = tmp.join("mta-linux").join(GROUP_FILE_NAME);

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
    fn group_file_uses_new_name() {
        let p = group_file();
        assert!(p.ends_with("mta-linux/p2p_group.json"), "实际路径: {}", p.display());
        assert!(legacy_group_file().ends_with("mta-linux/ap_group.json"));
    }

    #[test]
    fn legacy_group_is_migrated_without_delete() {
        // 用显式路径验证迁移规则：新文件不存在时读旧文件并写入新文件名，旧文件保留。
        let tmp = std::env::temp_dir().join(format!("mta-group-migrate-{}", std::process::id()));
        let dir = tmp.join("mta-linux");
        let new_path = dir.join(GROUP_FILE_NAME);
        let old_path = dir.join(LEGACY_GROUP_FILE_NAME);
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&dir).unwrap();

        let g = StoredGroup {
            id: "0123456789abcdef0123456789abcdef".into(),
            ssid: "DIRECT-42-MTA-Debian".into(),
            psk: "Abcd2345".into(),
            bssid: "c0:b5:d7:59:0f:cf".into(),
            freq: 5745,
        };
        save_to(&old_path, &g).unwrap();

        let migrated = load_from(&new_path).or_else(|| {
            let loaded = load_from(&old_path)?;
            save_to(&new_path, &loaded).ok()?;
            Some(loaded)
        });
        assert_eq!(migrated, Some(g.clone()));
        assert_eq!(load_from(&new_path), Some(g.clone()));
        assert!(old_path.exists(), "旧文件保留以便回退");
        // 新文件已存在时优先使用它：改写旧文件不应影响读取结果。
        let mut stale = g.clone();
        stale.ssid = "STALE".into();
        save_to(&old_path, &stale).unwrap();
        assert_eq!(load_from(&new_path).unwrap().ssid, "DIRECT-42-MTA-Debian");

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
