//! WiFi 建网（发送方角色）：P2P 能力探测与凭据准备。
//!
//! 真实 Wi-Fi Direct GO 仅由 root helper（`p2p_helper::create_group`，D-Bus CreateGroup）
//! 建立；本模块不再直接启动 wpa_supplicant / dnsmasq 或配置网络接口。
//!
//! 凭据（SSID/PSK/ID）持久化在 `p2p_group.json`。
//! 频段选择：优先 5GHz（依据 `iw list` 实际能力、排除 DFS/disabled），
//! 不支持 5GHz 时回退 2.4GHz ch1；`MTA_P2P_CHANNEL` 可显式覆盖。
//!
//! 顺序（见 PROGRESS §18.15）：prepare/建组 → 等芯片稳定 → BLE 写凭据 → WSS。
//! 这样接收端收到凭据时热点/组已存在。

use mta_rs_core::client_name;
use tracing::info;

/// 建网结果：给接收端写的凭据。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupInfo {
    /// 设备级id（生成规则：进程内静态 UUID v4 的 32 位 hex），写入 P2pInfo.id / WSS senderId。
    pub id: String,
    pub ssid: String,
    pub psk: String,
    /// P2P 接口自身的 MAC（接收端按 BSSID 精确连接）。
    pub mac: String,
    /// 主接口 P2P Device Address（Android P2P fast-connect 按此找 peer）。
    /// 与 BSSID 通常相差 +2；读不到时回退为 mac。
    /// 用于"先 BSSID、失败后重发 p2p_dev_addr"的凭据重发策略。
    pub p2p_dev_addr: String,
    /// 本机热点 IP。
    pub ip: String,
    /// P2P 组接口名。
    pub ifname: String,
    /// 实际工作频率（MHz），写入 P2pInfo.freq。
    pub freq: u32,
}

/// 本机无线网卡的 P2P 能力。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct P2pCapability {
    pub ifname: Option<String>,
    /// `Some(true)` = 硬件/驱动声明支持 P2P；`Some(false)` = 明确不支持；
    /// `None` = 无法探测（没有 `iw` 或没有无线网卡）。
    pub supports_p2p: Option<bool>,
}

impl P2pCapability {
    /// 是否可以使用真正的 P2P GO（只看硬件是否支持）。
    ///
    /// 真 GO 由 root helper（`p2p_helper::create_group`，D-Bus `CreateGroup`）建立，
    /// 本进程不需要 CAP_NET_ADMIN；helper 状态由发送服务在运行时检查。
    pub fn can_use_p2p(&self) -> bool {
        self.supports_p2p == Some(true)
    }

    pub fn ifname_or_unknown(&self) -> &str {
        self.ifname.as_deref().unwrap_or("无线网卡")
    }

    /// 面板/服务共用的用户可读说明。
    pub fn unsupported_message(&self) -> String {
        match (&self.ifname, self.supports_p2p) {
            (Some(ifname), Some(false)) => format!(
                "无线网卡 {ifname} 不支持 Wi-Fi Direct（P2P）模式，无法通过 P2P 发送文件。\n\n\
                 请换用支持 Wi-Fi Direct（P2P）的无线网卡。"
            ),
            (Some(ifname), None) => format!(
                "无法探测无线网卡 {ifname} 的 P2P 能力（缺少 iw 或驱动未报告模式）。\n\n\
                 为避免误导，默认不按标准 P2P 流程发送。"
            ),
            _ => "没有找到可用的无线网卡，无法发送文件。".to_string(),
        }
    }
}

/// 显式指定的 P2P 信道（`MTA_P2P_CHANNEL`）。
///
/// 返回 `Some` 表示用户/环境显式指定，此时覆盖持久化分组里的 `freq`；
/// 返回 `None` 表示未指定，沿用持久化值，无持久化值时按当前网卡能力自动选频。
fn explicit_ap_channel() -> Option<u32> {
    std::env::var("MTA_P2P_CHANNEL")
        .ok()
        .and_then(|s| s.trim().parse().ok())
        .filter(|c| valid_channel(*c))
}

/// 信道是否为可用频段：2.4GHz 1-14，或 5GHz 36-165（含 5.8GHz 149-165）。
fn valid_channel(ch: u32) -> bool {
    (1..=14).contains(&ch) || (36..=165).contains(&ch)
}

/// 频率是否属于 5GHz 频段。
fn is_5g(freq: u32) -> bool {
    (5000..=5900).contains(&freq)
}

/// 频率是否在给定的 `iw list` 可用频率表内（排除 disabled/DFS）。
#[cfg(test)]
fn freq_in_iw_text(freq: u32, text: &str) -> bool {
    parse_iw_frequencies(text)
        .iter()
        .any(|(f, dfs)| *f == freq && !*dfs)
}

/// 按当前网卡能力选择 P2P 信道：优先 5GHz，回退 2.4GHz。
///
/// 规则：
/// 1. `MTA_P2P_CHANNEL` 显式指定优先；
/// 2. 5GHz 首选 ch36/5180MHz（非 DFS、全球通用），其次按 `iw list` 的实际可用频率表选任一非 DFS 5GHz 信道；
/// 3. 网卡不支持 5GHz 或全部 5GHz 信道被禁用时回退 ch1/2412MHz；
/// 4. `iw list` 不可用时保守回退 ch1（不改变既有行为）。
fn ap_channel() -> u32 {
    if let Some(ch) = explicit_ap_channel() {
        return ch;
    }
    let Some(text) = iw_list_text() else {
        return 1;
    };
    let freqs = parse_iw_frequencies(&text);
    for preferred in [5180u32, 5200, 5220, 5240, 5745, 5765, 5785, 5805, 5825] {
        if freqs.iter().any(|(f, dfs)| *f == preferred && !*dfs) {
            // preferred 本身就是频率（如 5180），信道号 = 频率 / 5 - 1000。
            return preferred / 5 - 1000;
        }
    }
    // 任何其它可用的非 DFS 5GHz 信道（如 5260/5280 已排除，故这里通常不触发）。
    if let Some((f, _)) = freqs.iter().find(|(f, dfs)| is_5g(*f) && !*dfs) {
        return f / 5 - 1000;
    }
    1
}

/// 调用 `iw list`（与 capability 模块一致的路径顺序），失败返回 None。
fn iw_list_text() -> Option<String> {
    for p in ["iw", "/usr/sbin/iw", "/sbin/iw"] {
        if let Ok(out) = std::process::Command::new(p).arg("list").output() {
            if out.status.success() {
                return Some(String::from_utf8_lossy(&out.stdout).to_string());
            }
        }
    }
    None
}

/// 从 `iw list` 提取可用频率（MHz）及其是否为 DFS 信道。
/// 只解析 `* 5180.0 MHz [36] (radar detection)` 形式的频率行，跳过 `(disabled)`。
fn parse_iw_frequencies(text: &str) -> Vec<(u32, bool)> {
    let mut out = Vec::new();
    for line in text.lines() {
        let t = line.trim();
        if !t.starts_with('*') || !t.contains("MHz") || t.contains("(disabled)") {
            continue;
        }
        let Some(freq_s) = t.split_whitespace().nth(1) else { continue };
        let Ok(freq_f) = freq_s.parse::<f64>() else { continue };
        let freq = freq_f as u32;
        if freq < 5000 {
            continue; // 只收集 5GHz 频率；2.4GHz 由回退逻辑固定 ch1 处理
        }
        out.push((freq, t.contains("radar detection")));
    }
    out
}

/// 信道 → 频率（MHz）。
pub fn channel_to_freq(ch: u32) -> u32 {
    match ch {
        1..=13 => 2412 + (ch - 1) * 5,
        14 => 2484,
        36..=165 => 5000 + ch * 5,
        _ => 2412,
    }
}

/// 频率（MHz）→ 信道；无法识别时回退 2.4GHz ch1。
pub fn freq_to_channel(freq: u32) -> u32 {
    match freq {
        2412..=2472 if (freq - 2412) % 5 == 0 => (freq - 2412) / 5 + 1,
        2484 => 14,
        5000..=5825 if freq % 5 == 0 => freq / 5 - 1000,
        _ => 1,
    }
}

/// 不支持 P2P 时的用户可读错误（保留给测试/提示）。
pub fn unsupported_message(ifname: &str) -> String {
    format!(
        "无线网卡 {ifname} 不支持 Wi-Fi Direct（P2P）模式。\n\n\
         请改用支持 P2P 的无线网卡。"
    )
}

/// 探测本机用于发送的无线网卡。
///
/// 依次尝试：`MTA_WIFI_IFNAME` 显式指定 → 支持 P2P 的无线网卡 → 第一块无线网卡。
/// 排除 `p2p-*` 组接口和 `p2p-dev-*` 控制接口，避免把它们当成物理网卡。
pub fn detect_wireless_ifname() -> Option<String> {
    if let Ok(name) = std::env::var("MTA_WIFI_IFNAME") {
        let name = name.trim();
        if !name.is_empty() {
            return Some(name.to_string());
        }
    }

    let mut candidates = Vec::new();
    let entries = std::fs::read_dir("/sys/class/net").ok()?;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name == "lo" || name.starts_with("p2p") {
            continue;
        }
        let path = entry.path();
        if path.join("wireless").exists() || path.join("phy80211").exists() {
            candidates.push(name);
        }
    }
    candidates.sort();
    candidates
        .iter()
        .find(|name| supports_p2p(name) == Some(true))
        .cloned()
        .or_else(|| candidates.into_iter().next())
}


/// 探测本机发送能力：无线网卡 + 是否支持 P2P。
pub fn capability() -> P2pCapability {
    match detect_wireless_ifname() {
        Some(ifname) => {
            let supports_p2p = supports_p2p(&ifname);
            info!(
                "[P2P] 发送网卡 {ifname}：P2P 支持 = {:?}",
                supports_p2p
            );
            P2pCapability {
                ifname: Some(ifname),
                supports_p2p,
            }
        }
        None => {
            info!("[P2P] 未找到无线网卡");
            P2pCapability {
                ifname: None,
                supports_p2p: None,
            }
        }
    }
}

/// 检查网卡是否支持 P2P 模式。
///
/// 只看 `iw list` 的 "Supported interface modes" 段；下游驱动可能报告
/// `P2P-GO` / `P2P-client`（而不是字面 `p2p`），两者都算支持。
/// 软件段的 `start_p2p_device` 不算硬件 P2P 支持。
pub fn supports_p2p(_ifname: &str) -> Option<bool> {
    let mut output = None;
    for p in ["iw", "/usr/sbin/iw", "/sbin/iw"] {
        if let Ok(o) = std::process::Command::new(p).arg("list").output() {
            output = Some(o);
            break;
        }
    }
    let output = output?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    parse_iw_modes(&text)
}

/// 纯函数解析 `iw list` 输出：只看硬件 "Supported interface modes" 段。
fn parse_iw_modes(text: &str) -> Option<bool> {
    let start = text.find("Supported interface modes:")?;
    let mut found = false;
    for line in text[start + "Supported interface modes:".len()..].lines() {
        let t = line.trim();
        if !t.starts_with('*') {
            if found {
                break;
            }
            continue;
        }
        found = true;
        let mode = t.trim_start_matches('*').trim();
        // 下游 rtw88 驱动报告 P2P-GO / P2P-client；主线驱动可能只报 p2p。
        if mode.eq_ignore_ascii_case("p2p")
            || mode.eq_ignore_ascii_case("p2p-go")
            || mode.eq_ignore_ascii_case("p2p-client")
        {
            return Some(true);
        }
    }
    Some(false)
}

/// 读物理（永久）MAC：`ip -o link show` 的 permaddr，失败回退 sysfs。
/// 注意不能用 `/sys/class/net/<if>/address`：P2P GO 会把主接口 MAC 换成随机值，
/// 导致每次发送误判"物理 MAC 变化"而反复重建分组。
fn physical_mac(ifname: &str) -> String {
    if let Ok(out) = std::process::Command::new("ip")
        .args(["-o", "link", "show", ifname])
        .output()
    {
        let text = String::from_utf8_lossy(&out.stdout);
        // `ip -o` 用反斜杠分隔各段，紧跟 permaddr 的 token 可能带尾随 `\`，
        // 必须先剥掉再做 MAC 校验。
        if let Some(rest) = text.split("permaddr ").nth(1) {
            let tok = rest.split_whitespace().next().unwrap_or("");
            let perm = tok.trim_end_matches('\\').to_ascii_lowercase();
            if is_valid_mac(&perm) {
                return perm;
            }
        }
    }
    let mac = std::fs::read_to_string(format!("/sys/class/net/{ifname}/address"))
        .map(|s| s.trim().to_ascii_lowercase())
        .unwrap_or_default();
    if mac.is_empty() || mac == "00:00:00:00:00:00" {
        "00:00:00:00:00:00".to_string()
    } else {
        mac
    }
}

/// 6 段十六进制 MAC 校验（防止把 ip 输出的其它 token 误当 MAC）。
fn is_valid_mac(mac: &str) -> bool {
    let parts: Vec<&str> = mac.split(':').collect();
    parts.len() == 6
        && parts.iter().all(|p| {
            p.len() == 2 && p.chars().all(|c| c.is_ascii_hexdigit())
        })
}

/// 第一步：准备热点凭据（不启动热点，避免 BLE 连接被 WiFi 切换打断）。
///
/// 行为对齐真机：分组是本机的，未删除前复用同一份 SSID/PSK/ID。
/// - `MTA_P2P_RESET=1` 时删除持久化分组并重新生成（对应接收端"删除 Wi-Fi Direct 分组"）；
/// - 已存在 `~/.config/mta-rs/p2p_group.json`（或旧 `ap_group.json`，自动迁移）时直接复用；
/// - 否则生成一次并写回配置。
pub async fn prepare_group(ifname: &str) -> GroupInfo {
    let mac = physical_mac(ifname);
    // 设备级id（生成规则：进程内静态 UUID v4，不持久化），与分组是否重建无关；
    // 对齐真机「P2pInfo.id 不随 P2P 分组重建而变」的行为。
    // 注意：进程重启后会换新（真机同样如此）。
    let device_id = crate::device_id::local_device_id();
    // P2P helper 建组会按频段重新选路并回读实际频率；这里先给一个兜底信道。
    let fallback_freq = channel_to_freq(ap_channel());

    // 处理重置请求（只重建 SSID/PSK，设备 ID 不变）
    crate::p2p_group::reset_if_requested();

    let short_name: String = client_name().chars().take(12).collect();

    if let Some(stored) = crate::p2p_group::load() {
        // 硬件变化保护：换了网卡（物理 MAC 变了）时旧分组凭据失效，重新生成。
        let mut recreate = false;
        if stored.nic.mac != mac && mac != "00:00:00:00:00:00" {
            info!(
                "[P2P-GROUP] 物理 MAC 变化（{} → {}），丢弃旧分组并重建",
                stored.nic.mac, mac
            );
            let _ = std::fs::remove_file(crate::p2p_group::group_file());
            recreate = true;
        } else if !stored.ssid.ends_with(&format!("-{short_name}")) {
            // 旧版本 SSID 后缀是主机名；现在统一为 MTA-<os>，重建一次。
            info!(
                "[P2P-GROUP] SSID 仍是旧命名（{}），改为 DIRECT-xx-{} 并重建",
                stored.ssid, short_name
            );
            let _ = std::fs::remove_file(crate::p2p_group::group_file());
            recreate = true;
        }
        if !recreate {
            // 分组 id 统一为设备 ID；旧配置没有 PSK 时生成一次并固化。
            // PSK 与 SSID 同生命周期：文件在则复用，重置/换网卡/换 SSID 才重建。
            let mut updated = stored.clone();
            let mut changed = false;
            if updated.id != device_id {
                info!("[P2P-GROUP] 分组 id 统一为设备 ID: {} → {}", updated.id, device_id);
                updated.id = device_id.clone();
                changed = true;
            }
            if updated.psk.is_empty() {
                updated.psk = random_psk();
                changed = true;
                info!("[P2P-GROUP] 旧分组缺少 PSK，已生成并固化");
            }
            if changed {
                if let Err(e) = crate::p2p_group::save(&updated) {
                    tracing::warn!("[P2P-GROUP] 回写分组凭据失败: {e}");
                }
            }
            let group = GroupInfo {
                id: updated.id,
                ssid: updated.ssid,
                psk: updated.psk,
                // 实际 P2P Device Address 由 helper 建组后回读；此处先按物理 MAC 兜底。
                p2p_dev_addr: updated.nic.mac.clone(),
                mac: updated.nic.mac,
                ip: "10.42.0.1".into(),
                ifname: ifname.to_string(),
                freq: fallback_freq,
            };
            info!(
                "[P2P-GROUP] 复用已保存的分组: id={} ssid={} psk={} bssid={}（PSK 已固化）",
                group.id, group.ssid, group.psk, group.mac
            );
            return group;
        }
    }

    // 首次生成：SSID = DIRECT-<device_id 哈希映射的 2 个字符>-<MTA-发行版>。
    // 两字符取设备级 id 的哈希并映射到 0-9a-z；不改已有 p2p_group.json 的 SSID。
    let ssid = format!("DIRECT-{}-{}", ssid_hash_chars(&device_id), short_name);
    let psk = random_psk();
    let id = device_id.clone();

    let stored = crate::p2p_group::StoredGroup {
        id: device_id.clone(),
        ssid: ssid.clone(),
        psk: psk.clone(),
        nic: crate::p2p_group::NicIdentity {
            mac: mac.clone(),
            ifname: ifname.to_string(),
        },
    };
    if let Err(e) = crate::p2p_group::save(&stored) {
        tracing::warn!("[P2P-GROUP] 保存分组失败（下次会重新生成）: {e}");
    } else {
        info!("[P2P-GROUP] 新分组已保存: {}", crate::p2p_group::group_file().display());
    }

    let group = GroupInfo {
        id,
        ssid,
        psk,
        // 实际 P2P Device Address 在建组状态里读；此处先按物理 MAC 兜底。
        p2p_dev_addr: mac.clone(),
        mac,
        ip: "10.42.0.1".into(),
        ifname: ifname.to_string(),
        freq: fallback_freq,
    };
    info!("[AP] 凭据已生成（未启动）: id={} ssid={} psk={} mac={} freq={}MHz（AP 兜底频率，P2P 建组时重选）",
        group.id, group.ssid, group.psk, group.mac, group.freq);
    group
}

/// 设备级 id 哈希映射为 SSID 的 2 个字符（0-9a-z）。
fn ssid_hash_chars(device_id: &str) -> String {
    const CHARS: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let hash: u32 = device_id
        .bytes()
        .fold(0u32, |h, b| h.wrapping_mul(31).wrapping_add(b as u32));
    let n = (hash % (36 * 36)) as usize;
    format!("{}{}", CHARS[n / 36] as char, CHARS[n % 36] as char)
}

/// 随机 8 位 PSK（用 File::read_exact 只读 8 字节，大小写字母+数字）。
/// 注意：绝不能用 std::fs::read("/dev/urandom")——它会无限读取直到 OOM。
pub fn random_psk() -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz23456789";
    let mut bytes = [0u8; 8];
    let ok = std::fs::File::open("/dev/urandom")
        .and_then(|mut f| std::io::Read::read_exact(&mut f, &mut bytes))
        .is_ok();
    if !ok {
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(1);
        bytes = seed.to_le_bytes();
    }
    bytes.iter().map(|b| ALPHABET[(*b as usize) % ALPHABET.len()] as char).collect()
}


#[cfg(test)]
mod tests {
    use super::{
        channel_to_freq, is_5g, parse_iw_frequencies, parse_iw_modes, valid_channel,
    };

    #[test]
    fn channel_to_freq_matches_24_and_5ghz() {
        assert_eq!(channel_to_freq(1), 2412);
        assert_eq!(channel_to_freq(6), 2437);
        assert_eq!(channel_to_freq(14), 2484);
        assert_eq!(channel_to_freq(36), 5180);
        assert_eq!(channel_to_freq(153), 5765);
    }

    #[test]
    fn freq_to_channel_round_trips() {
        for ch in [1u32, 6, 11, 13, 14, 36, 40, 44, 48, 149, 153, 157, 161, 165] {
            assert_eq!(super::freq_to_channel(super::channel_to_freq(ch)), ch, "ch={ch}");
        }
    }

    #[test]
    fn freq_to_channel_falls_back_to_1_for_unknown() {
        assert_eq!(super::freq_to_channel(0), 1);
        assert_eq!(super::freq_to_channel(1234), 1);
    }

    #[test]
    fn parser_ignores_software_start_p2p_device() {
        let iw = "Wiphy phy0\n\tSupported interface modes:\n\
                 \t * IBSS\n\t * managed\n\t * AP\n\t * monitor\n\
                 Band 1:\n\tsoftware interface modes (can always be added):\n\
                 \t * start_p2p_device\n";
        assert_eq!(parse_iw_modes(iw), Some(false));
    }

    #[test]
    fn parser_detects_real_p2p_mode() {
        let iw = "Wiphy phy0\n\tSupported interface modes:\n\
                 \t * managed\n\t * P2P-GO\n\t * p2p\n\
                 Band 1:\n";
        assert_eq!(parse_iw_modes(iw), Some(true));
    }

    #[test]
    fn parser_detects_downstream_p2p_go_and_client_modes() {
        let iw = "Wiphy phy0\n\tSupported interface modes:\n\
                 \t * IBSS\n\t * managed\n\t * AP\n\t * monitor\n\
                 \t * P2P-client\n\t * P2P-GO\n\
                 Band 1:\n";
        assert_eq!(parse_iw_modes(iw), Some(true));
    }

    #[test]
    fn capability_reports_current_card() {
        let cap = super::capability();
        assert!(cap.ifname.is_some(), "应找到无线网卡");
        // rtw88 downstream 驱动报告 P2P-GO/P2P-client；接线后应判为支持。
        assert_eq!(cap.supports_p2p, Some(true));
    }

    #[test]
    fn random_psk_is_8_chars_and_terminates() {
        // 回归测试：曾经用 fs::read("/dev/urandom") 会无限读直到 OOM。
        // 现在必须瞬间返回 8 位字符串。
        let psk = super::random_psk();
        assert_eq!(psk.len(), 8);
        assert!(psk.chars().all(|c| c.is_ascii_alphanumeric()));
    }

    #[test]
    fn parses_5g_frequencies_excluding_disabled_and_dfs() {
        let iw = "Band 1:\n\
                  \t\tFrequencies:\n\
                  \t\t\t* 2412.0 MHz [1] (20.0 dBm)\n\
                  \tBand 2:\n\
                  \t\tFrequencies:\n\
                  \t\t\t* 5180.0 MHz [36] (23.0 dBm)\n\
                  \t\t\t* 5260.0 MHz [52] (20.0 dBm) (radar detection)\n\
                  \t\t\t* 5745.0 MHz [149] (33.0 dBm)\n\
                  \t\t\t* 5805.0 MHz [161] (disabled)\n";
        let freqs = parse_iw_frequencies(iw);
        assert_eq!(freqs, vec![(5180, false), (5260, true), (5745, false)]);
        assert!(super::freq_in_iw_text(5180, iw));
        assert!(!super::freq_in_iw_text(5260, iw), "DFS 信道不可用");
        assert!(!super::freq_in_iw_text(5805, iw), "disabled 信道不可用");
    }

    #[test]
    fn band_and_channel_helpers() {
        assert!(is_5g(5180));
        assert!(is_5g(5825));
        assert!(!is_5g(2412));
        assert!(valid_channel(1));
        assert!(valid_channel(14));
        assert!(valid_channel(36));
        assert!(valid_channel(165));
        assert!(!valid_channel(0));
        assert!(!valid_channel(15));
        assert!(!valid_channel(166));
    }
}
