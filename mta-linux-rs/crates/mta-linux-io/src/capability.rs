//! 本机无线网卡/驱动能力探测与记录。
//!
//! # 为什么需要
//!
//! 主广播 ServiceData UUID 的高字节是能力位（`bit0=支持 5GHz`、`bit1=支持加密`，
//! 见 `mta-linux-core::brand`）。这个值必须与本机实际能力一致，否则手机端可能按
//! 错误能力发起连接（例如声明了 5GHz 但网卡只支持 2.4GHz）导致连接异常。
//!
//! # 做法
//!
//! - 首次启动：探测无线网卡、驱动、支持的频段/模式，换算能力位并写入
//!   `~/.config/mta-linux/capability.json`。
//! - 后续启动：重新探测并与记录比对；若网卡（名称/MAC/驱动/modalias）或
//!   能力发生变化，则覆盖记录、更新能力位，并调用方据此触发广播重新配置。
//! - 应用任何改动后立即把能力位写进 `MTA_ADV_FLAGS` 环境变量与 core 缓存，
//!   主广播下次注册（`register_advertisement`）即使用新值。
//!
//! 探测失败时回退到保守默认 `0x02`（仅声明加密），不影响应用启动。

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use tracing::{info, warn};

/// 一条无线网卡的静态信息（用于变化比对）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NicInfo {
    /// 接口名，如 `wlp2s0`。
    pub ifname: String,
    /// 物理 MAC（`/sys/class/net/<if>/address`）。
    ///
    /// 注意：部分驱动（如 rtw_8822be）每次初始化会随机化 MAC，这种变化
    /// 不代表能力变化，`compare()` 会忽略本字段。
    pub mac: String,
    /// 驱动名（`/sys/class/net/<if>/device/driver` 的 basename），读不到为空。
    pub driver: String,
    /// 设备 modalias，读不到为空。
    pub modalias: String,
    /// 是否支持 5GHz 频段（`iw list` 频率 >= 5000MHz 且未 disabled）。
    pub supports_5g: bool,
}

/// 落到磁盘的能力记录。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapabilityRecord {
    /// 记录格式版本，便于未来扩展。
    pub version: u32,
    /// 探测到的无线网卡列表（排除 lo / 有线 / 虚拟）。
    pub nics: Vec<NicInfo>,
    /// 能力位（brand.rs 的 bit0/bit1）。
    pub flags: u8,
}

/// 探测/比对结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Detection {
    /// 首次启动，已写入初始记录。
    FirstSeen(CapabilityRecord),
    /// 与记录一致，无需改动。
    Unchanged(CapabilityRecord),
    /// 网卡实际信息或能力发生变化（忽略随机化 MAC），记录已更新，调用方需要重新配置广播。
    Changed {
        old: CapabilityRecord,
        new: CapabilityRecord,
    },
}

impl Detection {
    /// 是否需要触发广播重新配置。
    pub fn needs_adv_refresh(&self) -> bool {
        matches!(self, Detection::FirstSeen(_) | Detection::Changed { .. })
    }

    pub fn record(&self) -> &CapabilityRecord {
        match self {
            Detection::FirstSeen(r) | Detection::Unchanged(r) => r,
            Detection::Changed { new, .. } => new,
        }
    }
}

/// 记录文件路径：`~/.config/mta-linux/capability.json`。
fn record_path() -> PathBuf {
    // 与 config.rs 保持同一目录（XDG_CONFIG_HOME，缺省 ~/.config）。
    glib_user_config_dir().join("mta-linux").join("capability.json")
}

fn glib_user_config_dir() -> PathBuf {
    if let Ok(home) = std::env::var("HOME") {
        if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
            if !xdg.trim().is_empty() {
                return PathBuf::from(xdg);
            }
        }
        return PathBuf::from(home).join(".config");
    }
    PathBuf::from(".config")
}

/// 应用启动入口：探测 → 比对记录 → 更新能力位。
///
/// 无论探测是否成功都会把能力位写入 core 缓存和 `MTA_ADV_FLAGS`，
/// 保证后续广播注册拿到最新值。
pub fn refresh() -> Detection {
    let current = detect();
    let path = record_path();
    let previous = read_record(&path);

    let detection = compare(previous.as_ref(), current);

    match &detection {
        Detection::FirstSeen(r) => {
            info!("[CAP] 首次启动，记录本机网卡与能力: {:?}", r.flags);
            if let Err(e) = write_record(&path, r) {
                warn!("[CAP] 写入能力记录失败（本次仍按探测结果广播）: {e}");
            }
        }
        Detection::Unchanged(r) => {
            info!("[CAP] 网卡与能力未变化（flags=0x{:02x}）", r.flags);
            // 随机化 MAC 等噪声字段变了就更新记录，但不触发广播重配。
            update_noise_only(previous.as_ref(), r, &path);
        }
        Detection::Changed { old, new } => {
            warn!(
                "[CAP] 网卡或能力发生变化（flags 0x{:02x} → 0x{:02x}），更新记录并触发广播重配",
                old.flags, new.flags
            );
            if let Err(e) = write_record(&path, new) {
                warn!("[CAP] 更新能力记录失败（本次仍按探测结果广播）: {e}");
            }
        }
    }

    let flags = detection.record().flags;
    mta_linux_core::set_detected_adv_flags(flags);
    std::env::set_var("MTA_ADV_FLAGS", format!("{flags:#04x}"));
    info!(
        "[CAP] 主广播能力位 = 0x{:02x}（5G={}, 加密={}）",
        flags,
        flags & mta_linux_core::brand::ADV_FLAG_5G != 0,
        flags & mta_linux_core::brand::ADV_FLAG_CRYPT != 0
    );
    detection
}

/// 读记录；解析失败按不存在处理（会重新探测并覆盖）。
fn read_record(path: &std::path::Path) -> Option<CapabilityRecord> {
    let text = std::fs::read_to_string(path).ok()?;
    match serde_json::from_str(&text) {
        Ok(r) => Some(r),
        Err(e) => {
            warn!("[CAP] 解析能力记录失败（重新探测）: {e}");
            None
        }
    }
}

fn write_record(path: &std::path::Path, record: &CapabilityRecord) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let text = serde_json::to_string_pretty(record)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    std::fs::write(path, text)?;
    info!("[CAP] 能力记录已写入 {}", path.display());
    Ok(())
}

/// 纯比较：当前探测结果与历史记录的差异判定（便于单测）。
///
/// 忽略 `NicInfo.mac`：rtw_8822be 等驱动每次初始化会随机化 MAC，
/// 这种噪声变化不代表网卡/能力变化，不应触发广播重配或每次启动重写记录。
/// 其余字段（ifname/driver/modalias/supports_5g/flags）参与比对。
fn compare(previous: Option<&CapabilityRecord>, current: CapabilityRecord) -> Detection {
    let same_except_mac = |old: &CapabilityRecord, new: &CapabilityRecord| {
        old.version == new.version
            && old.flags == new.flags
            && old.nics.len() == new.nics.len()
            && old.nics.iter().zip(&new.nics).all(|(a, b)| {
                a.ifname == b.ifname
                    && a.driver == b.driver
                    && a.modalias == b.modalias
                    && a.supports_5g == b.supports_5g
            })
    };
    match previous {
        None => Detection::FirstSeen(current),
        Some(old) if same_except_mac(&old, &current) => Detection::Unchanged(current),
        Some(old) => Detection::Changed {
            old: old.clone(),
            new: current,
        },
    }
}

/// 仅噪声字段（MAC）变化、但被 `compare` 判为 Unchanged 时，把记录更新到最新值。
/// 由 `refresh()` 显式调用，保持 `compare()` 纯函数、无副作用。
fn update_noise_only(previous: Option<&CapabilityRecord>, current: &CapabilityRecord, path: &std::path::Path) {
    if let Some(old) = previous {
        if old != current {
            if let Err(e) = write_record(path, current) {
                warn!("[CAP] 更新 MAC 等噪声字段失败: {e}");
            }
        }
    }
}

/// 真正探测本机无线网卡与能力。
///
/// 探测逻辑尽量只读 sysfs + 调用 `iw list`，不修改系统状态。
/// 找不到无线网卡时返回空列表 + 保守能力位（仅加密）。
pub fn detect() -> CapabilityRecord {
    let iw_text = iw_list();
    let any_5g = parse_iw_has_5g(iw_text.as_deref().unwrap_or(""));

    let mut nics = Vec::new();
    if let Ok(entries) = std::fs::read_dir("/sys/class/net") {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name == "lo" {
                continue;
            }
            let path = entry.path();
            // 只把无线网卡纳入记录：存在 wireless 或 phy80211 目录。
            if !path.join("wireless").exists() && !path.join("phy80211").exists() {
                continue;
            }
            let mac = read_trim(&path.join("address"));
            let dev = path.join("device");
            let driver = std::fs::read_link(dev.join("driver"))
                .map(|p| p.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default())
                .unwrap_or_default();
            let modalias = read_trim(&dev.join("modalias"));
            nics.push(NicInfo {
                ifname: name,
                mac,
                driver,
                modalias,
                supports_5g: any_5g,
            });
        }
    }
    nics.sort_by(|a, b| a.ifname.cmp(&b.ifname));

    // 加密：本实现内建 ECDH P-256 + AES-256-CTR，始终支持。
    // 5GHz：任一无线网卡在 iw list 里声明了 5GHz 频段即认为支持。
    let supports_crypto = true;
    let flags = mta_linux_core::brand::adv_flags(any_5g, supports_crypto);

    if nics.is_empty() {
        warn!("[CAP] 未探测到无线网卡，能力位回退到保守默认 0x{flags:02x}");
    }

    CapabilityRecord {
        version: 1,
        nics,
        flags,
    }
}

fn read_trim(path: &std::path::Path) -> String {
    std::fs::read_to_string(path)
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}

/// 调用 `iw list`（尝试几个常见路径），失败返回 None。
fn iw_list() -> Option<String> {
    for p in ["iw", "/usr/sbin/iw", "/sbin/iw"] {
        if let Ok(out) = std::process::Command::new(p).arg("list").output() {
            if out.status.success() {
                return Some(String::from_utf8_lossy(&out.stdout).to_string());
            }
        }
    }
    None
}

/// 从 `iw list` 文本判断是否支持 5GHz。
///
/// 只统计形如 `* 5180.0 MHz [36]` 且未标记 `(disabled)` 的频率；
/// 忽略 2.4GHz 频段与注释文本。
pub fn parse_iw_has_5g(text: &str) -> bool {
    for line in text.lines() {
        let t = line.trim();
        if !t.starts_with('*') || !t.contains("MHz") {
            continue;
        }
        if t.contains("(disabled)") {
            continue;
        }
        // 频率出现在 `5180.0 MHz` 之前；取第一个可解析的浮点/整数。
        let freq = t
            .split_whitespace()
            .skip(1)
            .next()
            .and_then(|s| s.parse::<f64>().ok())
            .unwrap_or(0.0);
        if freq >= 5000.0 {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_5g_from_iw_output() {
        let iw = "Wiphy phy0\n\
                  \tBand 1:\n\
                  \t\tFrequencies:\n\
                  \t\t\t* 2412.0 MHz [1] (20.0 dBm)\n\
                  \t\t\t* 2472.0 MHz [13] (disabled)\n\
                  \tBand 2:\n\
                  \t\tFrequencies:\n\
                  \t\t\t* 5180.0 MHz [36] (20.0 dBm)\n";
        assert!(parse_iw_has_5g(iw));
    }

    #[test]
    fn no_5g_with_only_24ghz() {
        let iw = "Band 1:\n\tFrequencies:\n\t\t* 2412.0 MHz [1]\n\t\t* 2462.0 MHz [11]\n";
        assert!(!parse_iw_has_5g(iw));
    }

    #[test]
    fn disabled_5g_does_not_count() {
        let iw = "\t\t* 5180.0 MHz [36] (disabled)\n";
        assert!(!parse_iw_has_5g(iw));
    }

    #[test]
    fn flags_combine_5g_and_crypto() {
        use mta_linux_core::brand::{adv_flags, ADV_FLAG_5G, ADV_FLAG_CRYPT};
        assert_eq!(adv_flags(true, true), ADV_FLAG_5G | ADV_FLAG_CRYPT);
        assert_eq!(adv_flags(false, true), ADV_FLAG_CRYPT);
        assert_eq!(adv_flags(true, false), ADV_FLAG_5G);
        assert_eq!(adv_flags(false, false), 0);
    }

    fn sample(flags: u8, mac: &str) -> CapabilityRecord {
        CapabilityRecord {
            version: 1,
            nics: vec![NicInfo {
                ifname: "wlp2s0".into(),
                mac: mac.into(),
                driver: "rtw_8822be".into(),
                modalias: "pci:...".into(),
                supports_5g: flags & 1 != 0,
            }],
            flags,
        }
    }

    #[test]
    fn compare_detects_nic_and_capability_changes() {
        let old = sample(0x03, "aa:bb:cc:dd:ee:ff");
        // 无记录 → 首次
        assert!(matches!(compare(None, old.clone()), Detection::FirstSeen(_)));
        // 相同 → 无变化
        let d = compare(Some(&old), old.clone());
        assert_eq!(d, Detection::Unchanged(old.clone()));
        assert!(!d.needs_adv_refresh());
        // 仅 MAC 变化（驱动随机化）→ 不算变化、不触发重配，只更新记录
        let d = compare(Some(&old), sample(0x03, "11:22:33:44:55:66"));
        assert_eq!(d, Detection::Unchanged(sample(0x03, "11:22:33:44:55:66")));
        assert!(!d.needs_adv_refresh());
        // 能力位变化（换不支持 5G 的网卡）→ 触发重配
        let d = compare(Some(&old), sample(0x02, "aa:bb:cc:dd:ee:ff"));
        assert!(matches!(d, Detection::Changed { .. }));
        assert!(d.needs_adv_refresh());
    }
}
