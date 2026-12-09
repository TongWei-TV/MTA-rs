//! WiFi 建网（发送方角色）：优先用 NetworkManager 开热点 AP。
//!
//! 本机网卡不支持 P2P 模式，因此发送方统一用普通 AP（WPA2-AP）冒充 P2P GO。
//! 手机收到 BLE 写入的 P2pInfo 后按 SSID/PSK 连接本热点，再连本机 WSS。
//! 实测 P2P GO 在无线层就是 WPA2-AP，非 P2P 客户端可以连接。
//!
//! 顺序（见 PROGRESS §18.15）：prepare(只生成凭据) → activate(起热点) →
//! 等 3s 芯片稳定 → BLE 写凭据 → WSS。这样手机收到凭据时热点已存在。

use anyhow::{anyhow, Context};
use mtapy_core::{device_name, system_device_name};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Duration;
use tokio::process::Command;
use tracing::info;

/// 建网结果：给手机写的凭据。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupInfo {
    /// 设备级固定 ID（16 位 hex），写入 P2pInfo.id / WSS senderId。
    pub id: String,
    pub ssid: String,
    pub psk: String,
    /// AP/P2P 接口自身的 MAC（手机按 BSSID 精确连接）。
    pub mac: String,
    /// 本机热点 IP（NM shared 默认 10.42.0.1）。
    pub ip: String,
    /// 热点接口名（AP 模式就是物理网卡，如 wlp2s0）。
    pub ifname: String,
    /// 实际工作频率（MHz），写入 P2pInfo.freq。
    pub freq: u32,
}

const AP_CONNECTION: &str = "mta-linux-ap";
/// 上次被临时关闭 autoconnect 的 WiFi 连接（stop_group 时恢复）。
static DISABLED_WIFI: Mutex<Vec<String>> = Mutex::new(Vec::new());
static AP_ACTIVE: AtomicBool = AtomicBool::new(false);

/// 显式指定的 AP 信道（`MTA_AP_CHANNEL`）。
///
/// 返回 `Some` 表示用户/环境显式指定，此时应覆盖持久化分组里的 `freq`；
/// 返回 `None` 表示未指定，沿用持久化值（默认 ch1 = 2412MHz）。
fn explicit_ap_channel() -> Option<u32> {
    std::env::var("MTA_AP_CHANNEL")
        .ok()
        .and_then(|s| s.trim().parse().ok())
        .filter(|c| (1..=14).contains(c) || (36..=165).contains(c))
}

/// AP 使用的信道（2.4GHz ch1 = 2412MHz，兼容性最好）。
/// 可用 `MTA_AP_CHANNEL` 覆盖（1-14 或 36-165）。
fn ap_channel() -> u32 {
    explicit_ap_channel().unwrap_or(1)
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

/// 不支持 P2P 时的用户可读错误（保留给测试/提示，生产流程不再用它阻断）。
pub fn unsupported_message(ifname: &str) -> String {
    format!("无线网卡 {ifname} 不支持 WiFi P2P 模式，将使用热点 AP 模式发送。")
}

/// 检查网卡是否支持 P2P 模式（仅诊断用，发送流程不再依赖它）。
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
        if t.trim_start_matches('*').trim() == "p2p" {
            return Some(true);
        }
    }
    Some(false)
}

/// wpa_cli 路径候选（P2P 路径保留，采集/诊断用）。
fn wpa_cli() -> &'static str {
    for p in ["/usr/sbin/wpa_cli", "/sbin/wpa_cli"] {
        if std::path::Path::new(p).exists() {
            return p;
        }
    }
    "wpa_cli"
}

async fn cli(args: &[&str], timeout: Duration) -> anyhow::Result<String> {
    let fut = Command::new(wpa_cli())
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output();
    let out = tokio::time::timeout(timeout, fut)
        .await
        .map_err(|_| anyhow!("wpa_cli {} 超时", args.join(" ")))?
        .with_context(|| format!("调用 wpa_cli {} 失败", args.join(" ")))?;
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if !out.status.success() || text.eq_ignore_ascii_case("FAIL") {
        return Err(anyhow!(
            "wpa_cli {} 失败: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(text)
}

async fn nmcli(args: &[&str], timeout: Duration) -> anyhow::Result<std::process::Output> {
    let fut = Command::new("nmcli")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output();
    tokio::time::timeout(timeout, fut)
        .await
        .map_err(|_| anyhow!("nmcli {} 超时", args.join(" ")))?
        .with_context(|| format!("调用 nmcli {} 失败", args.join(" ")))
}

fn short_err(out: &std::process::Output) -> String {
    let s = if out.stderr.is_empty() {
        String::from_utf8_lossy(&out.stdout)
    } else {
        String::from_utf8_lossy(&out.stderr)
    };
    s.replace('\n', " ").chars().take(200).collect()
}

/// 建网（生产路径）：统一用 NetworkManager 热点 AP 模式。
///
/// 采集专用开关 `MTA_SEND_CAPTURE=1` 会注入合成组（不真起热点），
/// 仅用于抓 BLE/WSS 数据，不影响正常发送。
pub async fn start_group(ifname: &str, _timeout: Duration) -> anyhow::Result<GroupInfo> {
    if std::env::var("MTA_SEND_CAPTURE").as_deref() == Ok("1") {
        let g = synthetic_group_for_capture(ifname);
        info!("[CAP][SEND-P2P] 注入合成组（采集专用）: {:?}", g);
        return Ok(g);
    }

    let mut group = prepare_ap(ifname).await;
    activate_ap(&mut group).await?;
    Ok(group)
}

/// 仅采集用：合成一个不真建热点的组，手机连不上 → WSS 超时，正好作为采集终点。
fn synthetic_group_for_capture(ifname: &str) -> GroupInfo {
    GroupInfo {
        id: "0000000000000000".into(),
        ssid: "DIRECT-MTA-CAPTURE".into(),
        psk: "12345678".into(),
        mac: "00:11:22:33:44:55".into(),
        ip: "192.168.137.1".into(),
        ifname: format!("p2p-{ifname}-0"),
        freq: 2412,
    }
}

/// 第一步：准备热点凭据（不启动热点，避免 BLE 连接被 WiFi 切换打断）。
///
/// 行为对齐真机：分组是本机的，未删除前复用同一份 SSID/PSK/ID。
/// - `MTA_AP_RESET=1` 时删除持久化分组并重新生成（对应手机"删除 Wi-Fi Direct 分组"）；
/// - 已存在 `~/.config/mta-linux/ap_group.json` 时直接复用；
/// - 否则生成一次并写回配置。
pub async fn prepare_ap(ifname: &str) -> GroupInfo {
    let mac = physical_mac(ifname);
    let ch = ap_channel();
    let freq = channel_to_freq(ch);

    // 处理重置请求
    crate::ap_group::reset_if_requested();

    let short_name: String = device_name().chars().take(12).collect();

    if let Some(stored) = crate::ap_group::load() {
        // 硬件变化保护：换了网卡（物理 MAC 变了）时旧分组凭据失效，重新生成。
        if stored.bssid != mac && mac != "00:00:00:00:00:00" {
            info!(
                "[AP-GROUP] 物理 MAC 变化（{} → {}），丢弃旧分组并重建",
                stored.bssid, mac
            );
            let _ = std::fs::remove_file(crate::ap_group::group_file());
        } else if !stored.ssid.ends_with(&format!("-{short_name}")) {
            // 旧版本 SSID 后缀是主机名；现在统一为 MTA-<os>，重建一次。
            info!(
                "[AP-GROUP] SSID 仍是旧命名（{}），改为 DIRECT-xx-{} 并重建",
                stored.ssid, short_name
            );
            let _ = std::fs::remove_file(crate::ap_group::group_file());
        } else {
            // 信道显式指定（MTA_AP_CHANNEL）时覆盖存储值，并回写，
            // 否则会出现「热点实际在 5GHz，但写进 P2pInfo 的 freq 还是 2.4GHz」的矛盾。
            let (stored_freq, freq_source) = match explicit_ap_channel() {
                Some(ch) => {
                    let f = channel_to_freq(ch);
                    if f != stored.freq {
                        let mut updated = stored.clone();
                        updated.freq = f;
                        if let Err(e) = crate::ap_group::save(&updated) {
                            tracing::warn!("[AP-GROUP] 回写信道失败: {e}");
                        }
                        info!(
                            "[AP-GROUP] MTA_AP_CHANNEL={ch} 覆盖存储信道: {} → {}MHz（已回写）",
                            stored.freq, f
                        );
                    }
                    (f, "env")
                }
                // 未显式指定：沿用存储的信道（默认值 ch1 不覆盖持久化选择）。
                None => (stored.freq, "stored"),
            };
            let group = GroupInfo {
                id: stored.id,
                ssid: stored.ssid,
                psk: stored.psk,
                mac: stored.bssid,
                ip: "10.42.0.1".into(),
                ifname: ifname.to_string(),
                freq: stored_freq,
            };
            info!(
                "[AP-GROUP] 复用已保存的分组: id={} ssid={} psk={} bssid={} freq={}MHz（来源: {freq_source}）",
                group.id, group.ssid, group.psk, group.mac, group.freq
            );
            return group;
        }
    }

    // 首次生成：SSID = DIRECT-<hostname hash 2 位>-<MTA-发行版>。
    // 后缀用 MTA-<os>（如 MTA-Debian），主机名只参与 hash，保证多台同发行版不撞名。
    let host = system_device_name();
    let hash: u32 = host.bytes().fold(0u32, |h, b| h.wrapping_mul(31).wrapping_add(b as u32));
    let ssid = format!("DIRECT-{:02}-{}", hash % 100, short_name);
    let psk = random_psk();
    let id = crate::ap_group::device_id_from_mac(&mac);

    let stored = crate::ap_group::StoredGroup {
        id: id.clone(),
        ssid: ssid.clone(),
        psk: psk.clone(),
        bssid: mac.clone(),
        freq,
    };
    if let Err(e) = crate::ap_group::save(&stored) {
        tracing::warn!("[AP-GROUP] 保存分组失败（下次会重新生成）: {e}");
    } else {
        info!("[AP-GROUP] 新分组已保存: {}", crate::ap_group::group_file().display());
    }

    let group = GroupInfo {
        id,
        ssid,
        psk,
        mac,
        ip: "10.42.0.1".into(),
        ifname: ifname.to_string(),
        freq,
    };
    info!("[AP] 凭据已生成（未启动）: id={} ssid={} psk={} mac={} ch={} freq={}MHz",
        group.id, group.ssid, group.psk, group.mac, ch, freq);
    group
}

/// 随机 8 位 PSK（用 File::read_exact 只读 8 字节，大小写字母+数字）。
/// 注意：绝不能用 std::fs::read("/dev/urandom")——它会无限读取直到 OOM。
fn random_psk() -> String {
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

/// 第二步：真正启动 NM 热点，并读回实际信道频率写入 group.freq。
pub async fn activate_ap(group: &mut GroupInfo) -> anyhow::Result<()> {
    info!("[AP] 启动 NetworkManager 热点（AP 模式）…");

    // 记录并临时关闭其它 WiFi 连接的 autoconnect，防止会话中被切走（PROGRESS §18.14）。
    let mut disabled = Vec::new();
    if let Ok(out) = nmcli(&["-t", "-f", "NAME,TYPE", "con", "show"], Duration::from_secs(15)).await {
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            if let Some((name, ty)) = line.split_once(':') {
                if ty == "wifi" && name != AP_CONNECTION {
                    let _ = nmcli(
                        &["connection", "modify", name, "connection.autoconnect", "no"],
                        Duration::from_secs(10),
                    ).await;
                    disabled.push(name.to_string());
                }
            }
        }
    }
    *DISABLED_WIFI.lock().unwrap() = disabled;

    let _ = nmcli(&["connection", "delete", AP_CONNECTION], Duration::from_secs(15)).await;

    // 信道来源以 group.freq 为准（它可能是环境显式指定、也可能是持久化分组里的值），
    // 反推回信道号后起热点，保证「热点实际信道」与「写进 P2pInfo 的 freq」一致。
    let ch = freq_to_channel(group.freq);
    let band = if ch <= 14 { "bg" } else { "a" };
    let add = nmcli(
        &["connection", "add", "type", "wifi", "ifname", &group.ifname,
          "con-name", AP_CONNECTION, "ssid", &group.ssid],
        Duration::from_secs(20),
    ).await?;
    if !add.status.success() {
        return Err(anyhow!("建立热点配置失败: {}", short_err(&add)));
    }

    let psk = group.psk.clone();
    let mac = group.mac.clone();
    let ch_s = ch.to_string();
    // 注意：AP 模式不能设 802-11-wireless.bssid（那是 station 模式指定目标 AP 的），
    // 也不能让它随机 MAC——用 cloned-mac-address 固定为物理 MAC，
    // 否则 hostapd 实际 BSSID 与我们写进 P2pInfo 的不一致，手机连不上。
    let mod_out = nmcli(
        &["connection", "modify", AP_CONNECTION,
          "802-11-wireless.mode", "ap",
          "802-11-wireless.band", band,
          "802-11-wireless.channel", &ch_s,
          "802-11-wireless.cloned-mac-address", &mac,
          "wifi-sec.key-mgmt", "wpa-psk",
          "wifi-sec.psk", &psk,
          "ipv4.method", "shared",
          "connection.autoconnect", "yes",
          "connection.autoconnect-priority", "999"],
        Duration::from_secs(20),
    ).await?;
    if !mod_out.status.success() {
        return Err(anyhow!("配置热点失败: {}", short_err(&mod_out)));
    }

    let up = nmcli(
        &["connection", "up", AP_CONNECTION],
        Duration::from_secs(30),
    ).await?;
    if !up.status.success() {
        return Err(anyhow!("启动热点失败: {}", short_err(&up)));
    }
    AP_ACTIVE.store(true, Ordering::SeqCst);

    // 等 NM 分配 10.42.x 地址（最多 15s）
    for _ in 0..30 {
        if let Some(ip) = local_ip(&group.ifname).await {
            if ip.starts_with("10.42.") {
                group.ip = ip.clone();
                info!("[AP] 热点已启动: {} / {} / {} ({}MHz)", group.ssid, group.ifname, ip, group.freq);
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }

    // 读回实际信道频率 + BSSID（iw dev <if> info: "addr XX:XX" / "channel N (XXXX MHz)"）。
    // 关键：写进 P2pInfo 的 mac 必须是 hostapd 实际广播的 BSSID，
    // 否则手机按错误 BSSID 关联，表现为"密码正确却连不上"。
    if let Some((freq, bssid)) = actual_freq_and_bssid(&group.ifname).await {
        if freq != 0 {
            if freq != group.freq {
                info!("[AP] 实际信道频率修正: {} → {} MHz", group.freq, freq);
            }
            group.freq = freq;
        }
        if !bssid.is_empty() {
            if bssid != group.mac {
                info!("[AP] 实际 BSSID 修正: {} → {}", group.mac, bssid);
                group.mac = bssid;
                // 同步持久化，避免下次复用旧 BSSID（cloned-mac-address 已固定，理论上不会走到这）。
                let stored = crate::ap_group::StoredGroup {
                    id: group.id.clone(),
                    ssid: group.ssid.clone(),
                    psk: group.psk.clone(),
                    bssid: group.mac.clone(),
                    freq: group.freq,
                };
                let _ = crate::ap_group::save(&stored);
            }
        }
    }
    info!("[AP] 最终凭据: id={} ssid={} bssid={} freq={}MHz",
        group.id, group.ssid, group.mac, group.freq);
    Ok(())
}

/// 从 `iw dev <if> info` 解析实际频率（MHz）和 BSSID（addr 行）。
async fn actual_freq_and_bssid(ifname: &str) -> Option<(u32, String)> {
    let out = Command::new("/usr/sbin/iw")
        .args(["dev", ifname, "info"])
        .stdin(Stdio::null())
        .output()
        .await
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let mut freq = 0u32;
    let mut bssid = String::new();
    for line in text.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("addr ") {
            bssid = rest.split_whitespace().next().unwrap_or("").to_string();
        }
        for token in t.split_whitespace() {
            if token.ends_with("MHz)") {
                let s = token.trim_end_matches("MHz)").trim_start_matches('(');
                if let Ok(f) = s.parse::<u32>() {
                    freq = f;
                }
            }
        }
    }
    Some((freq, bssid))
}

/// 读物理（永久）MAC：/sys/class/net/<if>/address。
/// 注意 own_bssid()（ip link）可能读到 NM 随机化后的临时 MAC，不能用于 AP BSSID。
fn physical_mac(ifname: &str) -> String {
    let mac = std::fs::read_to_string(format!("/sys/class/net/{ifname}/address"))
        .map(|s| s.trim().to_ascii_lowercase())
        .unwrap_or_default();
    if mac.is_empty() || mac == "00:00:00:00:00:00" {
        "00:00:00:00:00:00".to_string()
    } else {
        mac
    }
}

async fn local_ip(ifname: &str) -> Option<String> {
    let out = Command::new("ip")
        .args(["-4", "-o", "addr", "show", "dev", ifname])
        .stdin(Stdio::null())
        .output()
        .await
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    text.split_whitespace()
        .find(|s| s.contains('/'))
        .and_then(|s| s.split('/').next())
        .map(|s| s.to_string())
}

/// 取接口 MAC（即 AP 的 BSSID）。
pub async fn own_bssid(ifname: &str) -> String {
    let out = Command::new("ip")
        .args(["-o", "link", "show", "dev", ifname])
        .stdin(Stdio::null())
        .output()
        .await
        .ok();
    if let Some(out) = out {
        let text = String::from_utf8_lossy(&out.stdout);
        if let Some(pos) = text.find("link/ether") {
            if let Some(mac) = text[pos + 10..].split_whitespace().next() {
                return mac.to_string();
            }
        }
    }
    "00:00:00:00:00:00".to_string()
}

/// 结束会话：拆 AP（或 P2P 组），恢复原 WiFi 自动连接。
pub async fn stop_group(_ifname: &str) {
    if AP_ACTIVE.swap(false, Ordering::SeqCst) {
        let _ = nmcli(&["connection", "down", AP_CONNECTION], Duration::from_secs(20)).await;
        let _ = nmcli(&["connection", "delete", AP_CONNECTION], Duration::from_secs(15)).await;
        let disabled: Vec<String> = DISABLED_WIFI.lock().unwrap().drain(..).collect();
        for name in disabled {
            let _ = nmcli(
                &["connection", "modify", &name, "connection.autoconnect", "yes"],
                Duration::from_secs(10),
            ).await;
        }
        info!("[AP] 热点已拆除，其它 WiFi 连接 autoconnect 已恢复");
    }
    // P2P 组清理（若曾用采集/诊断路径建过）
    let ifname = _ifname;
    let args = ["-i", ifname, "p2p_group_remove", ifname];
    match cli(&args, Duration::from_secs(10)).await {
        Ok(_) => info!("[P2P-GO] 组已移除"),
        Err(e) => tracing::debug!("[P2P-GO] 无需移除组: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::{channel_to_freq, parse_iw_modes, supports_p2p};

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
    fn detects_current_card_without_p2p() {
        assert_eq!(supports_p2p("wlp2s0"), Some(false));
    }

    #[test]
    fn random_psk_is_8_chars_and_terminates() {
        // 回归测试：曾经用 fs::read("/dev/urandom") 会无限读直到 OOM。
        // 现在必须瞬间返回 8 位字符串。
        let psk = super::random_psk();
        assert_eq!(psk.len(), 8);
        assert!(psk.chars().all(|c| c.is_ascii_alphanumeric()));
    }
}
