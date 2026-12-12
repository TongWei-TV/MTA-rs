//! WiFi 建网（发送方角色）：用 NetworkManager 开热点 AP，凭据同时服务 P2P GO 路径。
//!
//! 发送方用普通 AP（WPA2-AP）近似 P2P GO：手机收到 BLE 写入的 P2pInfo 后按
//! SSID/PSK 连接本热点，再连本机 WSS。凭据（SSID/PSK/ID/freq）持久化在
//! `p2p_group.json`，P2P GO 与近似 AP 两条路径共用。
//!
//! 频段选择：优先 5GHz（依据 `iw list` 实际能力、排除 DFS/disabled），
//! 不支持 5GHz 时回退 2.4GHz ch1；`MTA_P2P_CHANNEL` 可显式覆盖。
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
    /// 设备级id（生成规则：进程内静态 UUID v4 的 32 位 hex），写入 P2pInfo.id / WSS senderId。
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
            return channel_to_freq(preferred) / 5 - 1000;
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

/// 不支持 P2P 时的用户可读错误（保留给测试/提示，生产流程不再用它阻断）。
pub fn unsupported_message(ifname: &str) -> String {
    format!("无线网卡 {ifname} 不支持 WiFi P2P 模式，将使用热点 AP 模式近似 P2P GO 发送。")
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

/// 建网（生产路径）：统一用 NetworkManager 热点 AP 模式（近似 P2P GO）。
///
/// 采集专用开关 `MTA_SEND_CAPTURE=1` 会注入合成组（不真起热点），
/// 仅用于抓 BLE/WSS 数据，不影响正常发送。
pub async fn start_group(ifname: &str, _timeout: Duration) -> anyhow::Result<GroupInfo> {
    if std::env::var("MTA_SEND_CAPTURE").as_deref() == Ok("1") {
        let g = synthetic_group_for_capture(ifname);
        info!("[CAP][SEND-P2P] 注入合成组（采集专用）: {:?}", g);
        return Ok(g);
    }

    let mut group = prepare_group(ifname).await;
    activate_group(&mut group).await?;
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
/// - `MTA_P2P_RESET=1` 时删除持久化分组并重新生成（对应手机"删除 Wi-Fi Direct 分组"）；
/// - 已存在 `~/.config/mta-linux/p2p_group.json`（或旧 `ap_group.json`，自动迁移）时直接复用；
/// - 否则生成一次并写回配置。
pub async fn prepare_group(ifname: &str) -> GroupInfo {
    let mac = physical_mac(ifname);
    // 设备级id（生成规则：进程内静态 UUID v4，不持久化），与分组是否重建无关；
    // 对齐真机「P2pInfo.id 不随 P2P 分组重建而变」的行为。
    // 注意：进程重启后会换新（真机同样如此）。
    let device_id = crate::device_id::local_device_id();
    let ch = ap_channel();
    let freq = channel_to_freq(ch);

    // 处理重置请求（只重建 SSID/PSK，设备 ID 不变）
    crate::p2p_group::reset_if_requested();

    let short_name: String = device_name().chars().take(12).collect();

    if let Some(stored) = crate::p2p_group::load() {
        // 硬件变化保护：换了网卡（物理 MAC 变了）时旧分组凭据失效，重新生成。
        if stored.bssid != mac && mac != "00:00:00:00:00:00" {
            info!(
                "[P2P-GROUP] 物理 MAC 变化（{} → {}），丢弃旧分组并重建",
                stored.bssid, mac
            );
            let _ = std::fs::remove_file(crate::p2p_group::group_file());
        } else if !stored.ssid.ends_with(&format!("-{short_name}")) {
            // 旧版本 SSID 后缀是主机名；现在统一为 MTA-<os>，重建一次。
            info!(
                "[P2P-GROUP] SSID 仍是旧命名（{}），改为 DIRECT-xx-{} 并重建",
                stored.ssid, short_name
            );
            let _ = std::fs::remove_file(crate::p2p_group::group_file());
        } else {
            // 频段按当前能力决定：显式 MTA_P2P_CHANNEL 优先；否则复用仍受支持的
            // 持久化信道；网卡/频段能力变化（如从 5GHz 网卡换成 2.4GHz 网卡、
            // 或旧配置停留在 ch1 但本机已支持 5GHz）时按 ap_channel() 重选并回写。
            let (stored_freq, freq_source) = match explicit_ap_channel() {
                Some(ch) => {
                    let f = channel_to_freq(ch);
                    if f != stored.freq {
                        let mut updated = stored.clone();
                        updated.freq = f;
                        if let Err(e) = crate::p2p_group::save(&updated) {
                            tracing::warn!("[P2P-GROUP] 回写信道失败: {e}");
                        }
                        info!(
                            "[P2P-GROUP] MTA_P2P_CHANNEL={ch} 覆盖存储信道: {} → {}MHz（已回写）",
                            stored.freq, f
                        );
                    }
                    (f, "env")
                }
                None if stored.freq != 0
                    && iw_list_text().is_some_and(|t| freq_in_iw_text(stored.freq, &t)) =>
                {
                    (stored.freq, "stored")
                }
                None => {
                    let f = freq; // ap_channel() 的结果：优先 5GHz，回退 2.4GHz
                    if f != stored.freq {
                        let mut updated = stored.clone();
                        updated.freq = f;
                        if let Err(e) = crate::p2p_group::save(&updated) {
                            tracing::warn!("[P2P-GROUP] 回写信道失败: {e}");
                        }
                        info!(
                            "[P2P-GROUP] 网卡能力变化（或旧配置未选 5GHz），存储信道 {} → {}MHz（已回写）",
                            stored.freq, f
                        );
                    }
                    (f, "capability")
                }
            };
            // 分组 id 统一为物理 MAC 衍生的设备 ID；与旧记录不一致时回写，
            // 保证重建分组（SSID/PSK 变）时 id 依然稳定。
            if stored.id != device_id {
                let mut updated = stored.clone();
                updated.id = device_id.clone();
                if let Err(e) = crate::p2p_group::save(&updated) {
                    tracing::warn!("[P2P-GROUP] 回写设备 ID 失败: {e}");
                }
                info!("[P2P-GROUP] 分组 id 统一为设备 ID: {} → {}", stored.id, device_id);
            }
            let group = GroupInfo {
                id: device_id,
                ssid: stored.ssid,
                psk: stored.psk,
                mac: stored.bssid,
                ip: "10.42.0.1".into(),
                ifname: ifname.to_string(),
                freq: stored_freq,
            };
            info!(
                "[P2P-GROUP] 复用已保存的分组: id={} ssid={} psk={} bssid={} freq={}MHz（来源: {freq_source}）",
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
    let id = device_id.clone();

    let stored = crate::p2p_group::StoredGroup {
        id: id.clone(),
        ssid: ssid.clone(),
        psk: psk.clone(),
        bssid: mac.clone(),
        freq,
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
pub async fn activate_group(group: &mut GroupInfo) -> anyhow::Result<()> {
    info!("[AP] 启动 NetworkManager 热点（AP 模式，近似 P2P GO）…");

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
                let stored = crate::p2p_group::StoredGroup {
                    id: group.id.clone(),
                    ssid: group.ssid.clone(),
                    psk: group.psk.clone(),
                    bssid: group.mac.clone(),
                    freq: group.freq,
                };
                let _ = crate::p2p_group::save(&stored);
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
    use super::{
        channel_to_freq, is_5g, parse_iw_frequencies, parse_iw_modes, supports_p2p, valid_channel,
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
