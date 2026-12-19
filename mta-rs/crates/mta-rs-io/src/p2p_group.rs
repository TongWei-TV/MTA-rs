//! 本机 Wi-Fi Direct / AP 分组凭据的持久化与复用。
//!
//! 行为对齐真机（meizu17 实测）：
//! - 分组是"发送方（GO）自己的"，不是按接收方区分的；
//! - SSID / PSK / 设备 ID 在分组未被删除前保持稳定；
//! - 只有显式重置（对应手机"删除分组"）才重新生成。
//!
//! 存储位置：`$XDG_CONFIG_HOME/mta-rs/p2p_group.json`（默认 `~/.config/mta-rs/p2p_group.json`），
//! 与 mta-rs-gtk 的 config.json 同目录。使用纯 std::fs，不依赖 GTK。
//! 旧版本 `ap_group.json` 仍可读取，首次保存/重置时迁移到新文件名（旧文件不删除，便于回退）。

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// 网卡身份（用于判断是否换了网卡，不是 GO 的实际 BSSID）。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct NicIdentity {
    /// 网卡永久 MAC（`ip link` 的 `permaddr`）。P2P GO 会把接口 MAC 随机化，
    /// 必须用永久地址判断硬件是否变化，否则每次发送都会误判换网卡。
    pub mac: String,
    /// 网卡接口名，仅作记录，不参与身份判断。
    #[serde(default)]
    pub ifname: String,
}

/// 持久化的分组配置。
///
/// 注意：这里**没有** GO 的实际 BSSID。GO 的实际 BSSID 是 supplicant 每次建组
/// 随机分配的 P2P 接口地址，不跨会话复用；本文件只保存稳定的身份/凭据字段。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StoredGroup {
    /// 设备级 id：UUIDv4 hex 的前 16 字符，如 `c67802bf15cf42e0`
    /// （= `P2pInfo.id` / WSS senderId；主广播取前 6 字符、名字帧取第 7–16 字符）。
    pub id: String,
    /// 热点名（DIRECT-xx-<主机名>）。
    pub ssid: String,
    /// 热点密码；与 SSID 同生命周期，分组未删除前保持不变。
    /// 旧配置可能没有该字段，由上层在首次复用时的迁移逻辑补生成并写回。
    #[serde(default)]
    pub psk: String,
    /// 网卡身份（永久 MAC + 接口名），用于检测是否换网卡。
    #[serde(default)]
    pub nic: NicIdentity,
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
    base.join("mta-rs")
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

/// 本机设备级id（生成规则：进程内静态 UUID v4 的 hex 前 16 字符，如 `c67802bf15cf42e0`），
/// 供分组/P2pInfo 复用。
///
/// 实现在 [`crate::device_id`]。注意：按真机规则该 id **不持久化**，
/// 进程重启后会换新（与 P2pInfo.id / 主广播 / 名字帧同源）。
pub fn local_device_id() -> String {
    crate::device_id::local_device_id()
}

/// 从指定路径读取分组；格式非法/字段缺失视为不存在。
pub fn load_from(path: &Path) -> Option<StoredGroup> {
    let text = std::fs::read_to_string(path).ok()?;
    // 新格式
    if let Ok(g) = serde_json::from_str::<StoredGroup>(&text) {
        if !g.id.is_empty() && !g.ssid.is_empty() && !g.nic.mac.is_empty() {
            return Some(g);
        }
    }
    // 旧格式兼容：`id` 可能是 32 位 hex 或字节数组，网卡身份可能在顶层 `bssid`。
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    let id = normalize_id(v.get("id")?)?;
    let ssid = v.get("ssid")?.as_str()?.to_string();
    let psk = v
        .get("psk")
        .and_then(|p| p.as_str())
        .unwrap_or("")
        .to_string();
    let nic = v
        .get("nic")
        .and_then(|n| serde_json::from_value::<NicIdentity>(n.clone()).ok())
        .or_else(|| {
            v.get("bssid").and_then(|b| b.as_str()).map(|mac| NicIdentity {
                mac: mac.to_string(),
                ifname: String::new(),
            })
        })?;
    if id.is_empty() || ssid.is_empty() || nic.mac.is_empty() {
        return None;
    }
    Some(StoredGroup { id, ssid, psk, nic })
}

/// 归一化设备级 id：字符串取前 16 字符；旧的字节数组按 hex 展开后取前 16 字符
/// （恰好等于 UUID hex 的前 16 个字符）。
fn normalize_id(v: &serde_json::Value) -> Option<String> {
    match v {
        serde_json::Value::String(s) => {
            let t: String = s.chars().take(16).collect();
            (!t.is_empty()).then_some(t)
        }
        serde_json::Value::Array(a) => {
            let mut hex = String::with_capacity(a.len() * 2);
            for x in a {
                hex.push_str(&format!("{:02x}", x.as_u64()? as u8));
            }
            let t: String = hex.chars().take(16).collect();
            (!t.is_empty()).then_some(t)
        }
        _ => None,
    }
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
        assert_eq!(a.len(), 16, "设备级 id 是 UUID hex 的前 16 字符");
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn save_load_and_reset_group() {
        // 用显式路径，避免修改全局环境变量影响并行测试。
        let tmp = std::env::temp_dir().join(format!("mta-ap-group-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let path = tmp.join("mta-rs").join(GROUP_FILE_NAME);

        // 1) 无文件 → None
        assert!(load_from(&path).is_none());

        // 2) 保存 → 读回相同值
        let g = StoredGroup {
            id: "137898b99b2b4ee".into(),
            ssid: "DIRECT-91-HP".into(),
            psk: "Abcd1234".into(),
            nic: NicIdentity {
                mac: "c0:b5:d7:59:0f:cf".into(),
                ifname: "wlp2s0".into(),
            },
        };
        save_to(&path, &g).unwrap();
        assert_eq!(load_from(&path), Some(g.clone()));
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("\"psk\": \"Abcd1234\""), "PSK 应持久化: {text}");
        assert!(!text.contains("\"freq\""), "新格式不应再保存 freq: {text}");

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
    fn legacy_bssid_field_is_migrated_to_nic() {
        // 旧格式把物理 MAC 写在顶层 bssid；加载时应迁移到 nic.mac。
        let tmp = std::env::temp_dir().join(format!("mta-group-bssid-{}", std::process::id()));
        let path = tmp.join("mta-rs").join(GROUP_FILE_NAME);
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            r#"{"id":"0123456789abcdef0123456789abcdef","ssid":"DIRECT-42-MTA-Debian","bssid":"c0:b5:d7:59:0f:cf","freq":5745}"#,
        )
        .unwrap();
        let g = load_from(&path).expect("旧格式应可加载");
        assert_eq!(g.ssid, "DIRECT-42-MTA-Debian");
        assert!(g.psk.is_empty(), "旧格式没有 PSK，由上层补生成");
        assert_eq!(g.nic.mac, "c0:b5:d7:59:0f:cf");
        assert!(g.nic.ifname.is_empty());
        assert_eq!(g.id, "0123456789abcdef");

        // 重新保存后应写成新格式：顶层不再有 bssid
        save_to(&path, &g).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("\"bssid\""), "新格式不应再出现 bssid: {text}");
        assert!(!text.contains("\"freq\""), "新格式不应再保存 freq: {text}");
        assert_eq!(load_from(&path), Some(g));

        // 更旧的字节数组 id 也应归一化回字符串（16 字节 → hex 前 16 字符）
        std::fs::write(
            &path,
            r#"{"id":[198,120,2,191,21,207,66,224,159,152,122,24,224,189,146,120],"ssid":"DIRECT-42-MTA-Debian","freq":5180,"nic":{"mac":"c0:b5:d7:59:0f:cf","ifname":"wlp2s0"}}"#,
        )
        .unwrap();
        let g2 = load_from(&path).expect("字节数组 id 应可加载");
        assert_eq!(g2.id, "c67802bf15cf42e0");
        assert_eq!(g2.ssid, "DIRECT-42-MTA-Debian");
        assert_eq!(g2.nic.mac, "c0:b5:d7:59:0f:cf");
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn group_file_uses_new_name() {
        let p = group_file();
        assert!(p.ends_with("mta-rs/p2p_group.json"), "实际路径: {}", p.display());
        assert!(legacy_group_file().ends_with("mta-rs/ap_group.json"));
    }

    #[test]
    fn legacy_group_is_migrated_without_delete() {
        // 用显式路径验证迁移规则：新文件不存在时读旧文件并写入新文件名，旧文件保留。
        let tmp = std::env::temp_dir().join(format!("mta-group-migrate-{}", std::process::id()));
        let dir = tmp.join("mta-rs");
        let new_path = dir.join(GROUP_FILE_NAME);
        let old_path = dir.join(LEGACY_GROUP_FILE_NAME);
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&dir).unwrap();

        let g = StoredGroup {
            id: "0123456789abcdef".into(),
            ssid: "DIRECT-42-MTA-Debian".into(),
            psk: "Z9yxW8vu".into(),
            nic: NicIdentity {
                mac: "c0:b5:d7:59:0f:cf".into(),
                ifname: "wlp2s0".into(),
            },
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
