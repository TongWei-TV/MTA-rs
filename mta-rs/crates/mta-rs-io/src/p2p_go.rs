//! WiFi 建网（发送方角色）：优先真实 Wi-Fi Direct GO，回退普通 AP。
//!
//! - 网卡支持 P2P：用 wpa_supplicant 建 autonomous P2P GO，读取实际 SSID/BSSID/PSK，
//!   配置 `192.168.49.1/24` 并启动 dnsmasq DHCP；
//! - 网卡不支持且用户显式允许：用 NetworkManager 热点 AP 近似 P2P GO。
//!
//! 凭据（SSID/PSK/ID/freq）持久化在 `p2p_group.json`，两条路径共用。
//!
//! 频段选择：优先 5GHz（依据 `iw list` 实际能力、排除 DFS/disabled），
//! 不支持 5GHz 时回退 2.4GHz ch1；`MTA_P2P_CHANNEL` 可显式覆盖。
//!
//! 顺序（见 PROGRESS §18.15）：prepare/建组 → 等芯片稳定 → BLE 写凭据 → WSS。
//! 这样接收端收到凭据时热点/组已存在。

use anyhow::{anyhow, Context};
use mta_rs_core::client_name;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Duration;
use tokio::process::Command;
use tracing::{info, warn};

/// 建网结果：给接收端写的凭据。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupInfo {
    /// 设备级id（生成规则：进程内静态 UUID v4 的 32 位 hex），写入 P2pInfo.id / WSS senderId。
    pub id: String,
    pub ssid: String,
    pub psk: String,
    /// AP/P2P 接口自身的 MAC（接收端按 BSSID 精确连接）。
    pub mac: String,
    /// 主接口 P2P Device Address（Android P2P fast-connect 按此找 peer）。
    /// 仅 root helper 建组时与 BSSID 不同；本地建组/AP 模式回退为与 mac 相同。
    /// 用于"先 BSSID、失败后重发 p2p_dev_addr"的凭据重发策略。
    pub p2p_dev_addr: String,
    /// 本机热点 IP（NM shared 默认 10.42.0.1）。
    pub ip: String,
    /// 热点接口名（AP 模式就是物理网卡，如 wlp2s0）。
    pub ifname: String,
    /// 实际工作频率（MHz），写入 P2pInfo.freq。
    pub freq: u32,
}

const AP_CONNECTION: &str = "mta-rs-ap";
/// 上次被临时关闭 autoconnect 的 WiFi 连接（stop_group 时恢复）。
static DISABLED_WIFI: Mutex<Vec<String>> = Mutex::new(Vec::new());
static AP_ACTIVE: AtomicBool = AtomicBool::new(false);

/// 发送数据面使用的建网方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendLinkMode {
    /// 标准 Wi-Fi Direct（P2P GO）。
    P2pGo,
    /// 本机不支持 P2P 时，经用户显式允许后用普通 AP 近似 P2P GO。
    ApEmulation,
}

impl SendLinkMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::P2pGo => "Wi-Fi Direct (P2P GO)",
            Self::ApEmulation => "普通 AP 近似 P2P GO",
        }
    }

    pub fn is_emulation(self) -> bool {
        matches!(self, Self::ApEmulation)
    }
}

/// 本机无线网卡的 P2P 能力。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct P2pCapability {
    pub ifname: Option<String>,
    /// `Some(true)` = 硬件/驱动声明支持 P2P；`Some(false)` = 明确不支持；
    /// `None` = 无法探测（没有 `iw` 或没有无线网卡）。
    pub supports_p2p: Option<bool>,
    /// 当前进程是否有权配置组接口（root 或 CAP_NET_ADMIN）。
    /// 仅用于判断 helper 不可用时的本地回退 `start_p2p_group` 是否可行；
    /// 真 GO 主路径走 root helper（D-Bus CreateGroup），不依赖此字段。
    pub can_configure_network: bool,
}

impl P2pCapability {
    /// 是否可以使用真正的 P2P GO（只看硬件是否支持）。
    ///
    /// 真 GO 由 root helper（`p2p_helper::create_group`，D-Bus `CreateGroup`）
    /// 建立，本进程不需要 CAP_NET_ADMIN；只有 helper 不可用时的本地回退
    /// `start_p2p_group` 才需要网络配置权限，而那条路径的失败由发送服务在
    /// 运行时处理（helper → 本地 → AP 回退，见 sender/service.rs::run_inner）。
    /// 因此这里只看硬件能力，与 CLI 发送路径一致——CLI 没有前置权限门控，
    /// 直接把建网决定交给后端。
    pub fn can_use_p2p(&self) -> bool {
        self.supports_p2p == Some(true)
    }

    /// 不支持/未知 P2P 时，用户必须显式开启「用普通 AP 冒充」才能继续。
    pub fn requires_ap_emulation(&self) -> bool {
        !self.can_use_p2p()
    }

    pub fn ifname_or_unknown(&self) -> &str {
        self.ifname.as_deref().unwrap_or("无线网卡")
    }

    /// 面板/服务共用的用户可读说明。
    pub fn unsupported_message(&self) -> String {
        match (&self.ifname, self.supports_p2p) {
            (Some(ifname), Some(false)) => format!(
                "无线网卡 {ifname} 不支持 Wi-Fi Direct（P2P）模式，无法按标准流程发送文件。\n\n\
                 本机当前只能使用普通 AP 近似 P2P GO，而这并非真实 P2P 网络，\
                 接收端端可能拒绝连接或无法识别。"
            ),
            (Some(ifname), None) => format!(
                "无法探测无线网卡 {ifname} 的 P2P 能力（缺少 iw 或驱动未报告模式）。\n\n\
                 为避免误导，默认不按标准 P2P 流程发送。"
            ),
            (Some(ifname), Some(true)) if !self.can_configure_network => format!(
                "无线网卡 {ifname} 支持 Wi-Fi Direct，但当前进程没有网络配置权限。\n\n\
                 真 P2P GO 由 root helper（D-Bus CreateGroup）建立，通常无需本进程权限；\
                 仅当 helper 不可用、回退到本地建组时才需要配置接口与 DHCP 的权限，\
                 此时发送服务会在运行时按回退链处理。"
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
         请改用支持 P2P 的无线网卡，或在设置中显式开启「用普通 AP 冒充 Wi-Fi Direct GO」。"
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

// Linux capability 常量
const PR_CAP_AMBIENT: i32 = 47;
const PR_CAP_AMBIENT_RAISE: u64 = 2;
const CAP_NET_ADMIN: u64 = 12;
const CAP_NET_BIND_SERVICE: u64 = 10;
const CAP_NET_RAW: u64 = 13;

extern "C" {
    fn prctl(option: i32, arg2: u64, arg3: u64, arg4: u64, arg5: u64) -> i32;
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CapHeader {
    version: u32,
    pid: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CapData {
    effective: u32,
    permitted: u32,
    inheritable: u32,
}

/// 把 permitted 中指定的能力复制到 inheritable。
/// capset 规则允许 new_inheritable 是 old_inheritable | old_permitted 的子集。
fn set_inheritable_from_permitted(caps: &[u64]) {
    const V3: u32 = 0x2008_0522;
    let mut hdr = CapHeader { version: V3, pid: 0 };
    let mut data = [CapData::default(); 2];
    let rc = unsafe {
        libc::syscall(
            libc::SYS_capget,
            &mut hdr as *mut CapHeader,
            data.as_mut_ptr(),
        )
    };
    if rc != 0 {
        info!("[P2P] capget 失败 errno={}", std::io::Error::last_os_error());
        return;
    }
    for &cap in caps {
        let idx = (cap / 32) as usize;
        let bit = 1u32 << (cap % 32);
        if data[idx].permitted & bit != 0 {
            data[idx].inheritable |= bit;
        }
    }
    let rc = unsafe {
        libc::syscall(
            libc::SYS_capset,
            &hdr as *const CapHeader,
            data.as_ptr(),
        )
    };
    if rc != 0 {
        info!(
            "[P2P] capset(inheritable) 失败 errno={}",
            std::io::Error::last_os_error()
        );
    }
}

/// 把网络能力提升到 ambient set，让 spawn 出的子进程继承。
///
/// 文件能力（`cap_net_admin,cap_net_bind_service,cap_net_raw+eip`）只作用于
/// 当前进程；`ip link` / `dnsmasq` 是 fork+exec 的子进程，默认拿不到能力。
/// ambient 是唯一能跨 execve 传给非特权子进程的集合，前提是当前进程
/// permitted + inheritable 都含该能力（+eip 满足）。
pub fn raise_ambient_caps() {
    // 文件能力只作用于 exec 后的进程，且不会填充进程的 inheritable set。
    // 先把 permitted 里的网络能力复制到 inheritable（capset 允许），
    // 之后 prctl ambient raise 才能成功，spawn 出的 ip/dnsmasq 才会继承。
    set_inheritable_from_permitted(&[CAP_NET_ADMIN, CAP_NET_BIND_SERVICE, CAP_NET_RAW]);

    for cap in [CAP_NET_ADMIN, CAP_NET_BIND_SERVICE, CAP_NET_RAW] {
        let rc = unsafe { prctl(PR_CAP_AMBIENT, PR_CAP_AMBIENT_RAISE, cap, 0, 0) };
        if rc != 0 {
            let err = std::io::Error::last_os_error()
                .raw_os_error()
                .unwrap_or(0);
            if cap == CAP_NET_ADMIN {
                warn!(
                    "[P2P] ambient 提升失败 errno={err}：文件能力缺少 inheritable（+i）。\
                     请在真实终端执行：sudo setcap cap_net_admin,cap_net_bind_service,cap_net_raw+eip ~/.local/bin/mta-rs \
                     然后完全退出应用重新启动。当前 ip/dnsmasq 子进程将无法获得网络权限。"
                );
            } else {
                info!(
                    "[P2P] ambient 能力 {cap} 提升失败 errno={err}（未授予文件能力时属正常）"
                );
            }
        } else {
            info!("[P2P] ambient 能力 {cap} 已提升，子进程可继承");
        }
    }
}

/// 当前进程是否能配置网络接口：root 或 CAP_NET_ADMIN（capability bit 12）。
fn has_net_admin() -> bool {
    let caps = std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|text| {
            text.lines()
                .find_map(|line| line.strip_prefix("CapEff:"))
                .and_then(|v| u64::from_str_radix(v.trim(), 16).ok())
        });
    let permitted = libc_geteuid() == 0 || caps.map(|c| c & (1u64 << 12) != 0).unwrap_or(false);
    info!(
        "[P2P] 权限诊断: uid={} CapEff={:016x} cap_net_admin={}",
        libc_geteuid(),
        caps.unwrap_or(0),
        permitted
    );
    permitted
}

/// 避免为一次 euid 判断引入 libc 依赖；直接调用系统 `id -u` 太慢，
/// 用 `std::os::unix` 没有 euid，因此这里用 `/proc/self/status` 的 `Uid:` 行兜底。
fn libc_geteuid() -> u32 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|text| {
            text.lines()
                .find_map(|line| line.strip_prefix("Uid:"))
                .and_then(|v| v.split_whitespace().nth(1))
                .and_then(|v| v.parse().ok())
        })
        .unwrap_or(1)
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
                can_configure_network: has_net_admin(),
            }
        }
        None => {
            info!("[P2P] 未找到无线网卡");
            P2pCapability {
                ifname: None,
                supports_p2p: None,
                can_configure_network: false,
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
            "wpa_cli {} 失败: stderr={} stdout={} exit={}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim(),
            text,
            out.status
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

/// 仅采集用：合成一个不真建热点的组，接收端连不上 → WSS 超时，正好作为采集终点。
fn synthetic_group_for_capture(ifname: &str) -> GroupInfo {
    GroupInfo {
        id: "0000000000000000".into(),
        ssid: "DIRECT-MTA-CAPTURE".into(),
        psk: "12345678".into(),
        mac: "00:11:22:33:44:55".into(),
        p2p_dev_addr: "00:11:22:33:44:55".into(),
        ip: "192.168.137.1".into(),
        ifname: format!("p2p-{ifname}-0"),
        freq: 2412,
    }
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
    // AP 兜底仍需要一个具体信道；P2P helper/本地建组会按频段重新选路并回读实际频率。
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
                // 本地路径无独立 P2P 地址，重发时两种 mac 一致（回退行为）。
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
        // 本地路径无独立 P2P 地址，重发时两种 mac 一致（回退行为）。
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

/// 真实 P2P GO 会话的清理状态（stop_group 使用）。
struct P2pSessionState {
    sta_ifname: String,
    group_ifname: String,
    network_id: Option<u32>,
    dhcp: Option<std::process::Child>,
}

static P2P_SESSION: Mutex<Option<P2pSessionState>> = Mutex::new(None);

/// 通过 wpa_supplicant D-Bus 建 P2P GO（不依赖 wpa_cli ctrl socket）。
fn band_fallback_frequency(band: u32) -> anyhow::Result<u32> {
    match band {
        2 => Ok(2412),
        5 => {
            let freq = channel_to_freq(ap_channel());
            if is_5g(freq) {
                Ok(freq)
            } else {
                anyhow::bail!("当前网卡没有可用的 5GHz 信道，无法用 D-Bus 指定频率")
            }
        }
        _ => anyhow::bail!("不支持的频段: {band}（只允许 2 或 5）"),
    }
}

async fn dbus_group_add(ifname: &str, frequency: u32) -> anyhow::Result<()> {
    use zbus::zvariant::OwnedObjectPath;
    let conn = zbus::Connection::system()
        .await
        .context("连接系统 D-Bus 失败")?;
    let root = zbus::Proxy::new(
        &conn,
        "fi.w1.wpa_supplicant1",
        "/fi/w1/wpa_supplicant1",
        "fi.w1.wpa_supplicant1",
    )
    .await?;
    let path: OwnedObjectPath = root
        .call("GetInterface", &(ifname,))
        .await
        .with_context(|| format!("D-Bus 找不到接口 {ifname}"))?;
    let p2p = zbus::Proxy::new(
        &conn,
        "fi.w1.wpa_supplicant1",
        path.as_str(),
        "fi.w1.wpa_supplicant1.Interface.P2PDevice",
    )
    .await?;
    let mut args = std::collections::HashMap::<String, zbus::zvariant::Value<'_>>::new();
    args.insert(
        "frequency".to_string(),
        zbus::zvariant::Value::from(frequency as i32),
    );
    let r: Result<(), zbus::Error> = p2p.call("GroupAdd", &(args,)).await;
    r.with_context(|| format!("D-Bus GroupAdd 失败（frequency={frequency}MHz）"))
}

/// 暂停 NetworkManager 对网卡的托管，防止建组后 NM 抢回接口切成 AP/station。
/// 等价于配置 unmanaged-devices，但运行时可切换，结束时必须 managed yes 恢复。
async fn set_nm_managed(ifname: &str, managed: bool) {
    let value = if managed { "yes" } else { "no" };
    let r = nmcli(
        &["device", "set", ifname, "managed", value],
        Duration::from_secs(15),
    )
    .await;
    match r {
        Ok(ref o) if o.status.success() => {
            info!("[P2P-GO] NM 托管 {ifname} = {value}")
        }
        Ok(o) => warn!(
            "[P2P-GO] 设置 NM managed={value} 失败: {}",
            String::from_utf8_lossy(&o.stderr).trim()
        ),
        Err(e) => warn!("[P2P-GO] 设置 NM managed={value} 失败: {e:#}"),
    }
}

/// 读取组对象：优先独立组接口 `p2p-<ifname>-N` 上的 wpa_cli status，
/// 没有控制 socket 时回退到主接口 status（主接口模式）。
async fn read_group_status(sta_ifname: &str, group_ifname: &str, group: &mut GroupInfo) -> bool {
    for candidate in [group_ifname, sta_ifname] {
        for attempt in 1..=20 {
            match cli(&["-i", candidate, "status"], Duration::from_secs(5)).await {
                Ok(status) => {
                    let mut mode_go = false;
                    let mut ssid = String::new();
                    let mut bssid = String::new();
                    let mut freq = 0u32;
                    for line in status.lines() {
                        if let Some(v) = line.strip_prefix("ssid=") {
                            ssid = v.trim().to_string();
                        } else if let Some(v) = line.strip_prefix("bssid=") {
                            bssid = v.trim().to_string();
                        } else if let Some(v) = line.strip_prefix("freq=") {
                            freq = v.trim().parse().unwrap_or(0);
                        } else if let Some(v) = line.strip_prefix("mode=") {
                            mode_go = v.trim().eq_ignore_ascii_case("P2P GO");
                        }
                    }
                    if mode_go && !ssid.is_empty() {
                        group.ssid = ssid;
                        if !bssid.is_empty() {
                            group.mac = bssid;
                        }
                        if freq != 0 {
                            group.freq = freq;
                        }
                        info!(
                            "[P2P-GO] 从 {candidate} 第 {attempt} 次读到 GO: ssid={} bssid={} freq={}MHz",
                            group.ssid, group.mac, group.freq
                        );
                        return true;
                    }
                }
                Err(e) => info!("[P2P-GO] {candidate} 第 {attempt} 次 status 不可用: {e:#}"),
            }
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
    }
    false
}

async fn read_group_passphrase(sta_ifname: &str, group_ifname: &str, group: &mut GroupInfo) -> bool {
    // 优先 D-Bus Group.Passphrase（GO 端始终可读，且不依赖 ctrl socket）。
    if let Some(psk) = dbus_group_passphrase().await {
        if !psk.is_empty() {
            group.psk = psk;
            return true;
        }
    }
    for candidate in [group_ifname, sta_ifname] {
        for _ in 0..10 {
            if let Ok(p) = cli(
                &["-i", candidate, "p2p_get_passphrase"],
                Duration::from_secs(5),
            )
            .await
            {
                if !p.trim().is_empty() {
                    group.psk = p.trim().to_string();
                    return true;
                }
            }
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
    }
    false
}

/// 从 wpa_supplicant D-Bus 找 Group 对象读 Passphrase。
/// 独立组接口模式下，Group 对象挂在另一个 Interface 对象下（不是主 ifname 那个），
/// 所以要遍历所有 Interfaces 找带 Groups 子对象的那个。
async fn dbus_group_passphrase() -> Option<String> {
    use zbus::zvariant::OwnedObjectPath;

    let conn = zbus::Connection::system().await.ok()?;
    let root = zbus::Proxy::new(
        &conn,
        "fi.w1.wpa_supplicant1",
        "/fi/w1/wpa_supplicant1",
        "fi.w1.wpa_supplicant1",
    )
    .await
    .ok()?;
    let ifaces: Vec<OwnedObjectPath> = root.get_property("Interfaces").await.ok()?;

    for _ in 0..20 {
        for ipath in &ifaces {
            let p2p = match zbus::Proxy::new(
                &conn,
                "fi.w1.wpa_supplicant1",
                ipath.as_str(),
                "fi.w1.wpa_supplicant1.Interface.P2PDevice",
            )
            .await
            {
                Ok(p) => p,
                Err(_) => continue,
            };
            let gpath: OwnedObjectPath = match p2p.get_property("Group").await {
                Ok(p) => p,
                Err(_) => continue,
            };
            if gpath.as_str() == "/" {
                continue;
            }
            if let Ok(g) = zbus::Proxy::new(
                &conn,
                "fi.w1.wpa_supplicant1",
                gpath.as_str(),
                "fi.w1.wpa_supplicant1.Group",
            )
            .await
            {
                if let Ok(pass) = g.get_property::<String>("Passphrase").await {
                    if !pass.is_empty() {
                        return Some(pass);
                    }
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    None
}

/// 启动真实 Wi-Fi Direct GO（wpa_supplicant P2P，主接口模式）。
///
/// 实测本机独立组接口(p2p-wlp2s0-N)的 GO 会被立刻拆掉（state DOWN、无
/// SSID/channel、密码读不到），只有主接口模式能稳定 beacon 且密码可读。
/// 主接口变 GO 会替换掉 station。注意：必须在建组完成后才暂停 NM 托管，
/// 否则 managed=no 会关掉 wpa_supplicant 实例导致建组失败；结束时恢复托管。
pub async fn start_p2p_group(ifname: &str, bands: &[u32]) -> anyhow::Result<GroupInfo> {
    let mut last_err = None;
    for (idx, &band) in bands.iter().enumerate() {
        match start_p2p_group_once(ifname, band).await {
            Ok(group) => return Ok(group),
            Err(e) => {
                if band == 5 && idx + 1 < bands.len() {
                    warn!("[P2P-GO] 本地 5GHz 建组失败，回退 2.4GHz: {e:#}");
                    last_err = Some(e);
                    continue;
                }
                return Err(e);
            }
        }
    }
    Err(last_err.unwrap_or_else(|| anyhow!("未尝试任何频段")))
}

async fn start_p2p_group_once(ifname: &str, band: u32) -> anyhow::Result<GroupInfo> {
    if band != 2 && band != 5 {
        anyhow::bail!("不支持的频段: {band}（只允许 2 或 5）");
    }
    info!("[P2P-GO] 启动 Wi-Fi Direct GO（{ifname}，主接口模式，band={band}GHz）…");
    let mut group = prepare_group(ifname).await;

    // 实测：本机独立组接口(p2p-wlp2s0-N)能建出接口但 GO 立刻被拆（state DOWN、
    // 无 SSID/channel，密码也读不到）；主接口模式稳定 beacon 且密码可读。
    // 注意：不能在这里暂停 NM —— managed=no 会关掉 wpa_supplicant，
    // 导致 D-Bus/wpa_cli 都连不上；要等 GO 建好、凭据读完后再暂停。

    let _ = cli(
        &["-i", ifname, "p2p_group_remove", ifname],
        Duration::from_secs(5),
    )
    .await;
    let _ = cli(&["-i", ifname, "disconnect"], Duration::from_secs(5)).await;
    let _ = cli(
        &["-i", ifname, "set", "p2p_no_group_iface", "1"],
        Duration::from_secs(5),
    )
    .await;
    tokio::time::sleep(Duration::from_millis(500)).await;

    // 频段交给 wpa_supplicant 选（freq=2/5）；D-Bus GroupAdd 只接受具体 MHz，
    // 仅作为 wpa_cli 不可用时的兼容回退。
    if let Err(e) = cli(
        &[
            "-i",
            ifname,
            "p2p_group_add",
            &format!("freq={band}"),
        ],
        Duration::from_secs(30),
    )
    .await
    {
        warn!("[P2P-GO] wpa_cli 带频段建组失败，回退 D-Bus: {e:#}");
        let fallback_freq = band_fallback_frequency(band)?;
        if let Err(e) = dbus_group_add(ifname, fallback_freq).await {
            let _ = cleanup_failed_group(ifname, ifname).await;
            set_nm_managed(ifname, true).await;
            return Err(e).context("启动 P2P GO 失败（wpa_cli 与 D-Bus 均失败）");
        }
    }
    tokio::time::sleep(Duration::from_secs(1)).await;
    let group_ifname = ifname.to_string();
    group.ifname = group_ifname.clone();

    // 主接口状态/密码轮询，读不到就失败。
    if !read_group_status(ifname, &group_ifname, &mut group).await {
        let _ = cleanup_failed_group(ifname, &group_ifname).await;
        set_nm_managed(ifname, true).await;
        anyhow::bail!("P2P 组已创建但未进入 GO 状态（读不到实际 SSID）");
    }
    if !read_group_passphrase(ifname, &group_ifname, &mut group).await {
        let _ = cleanup_failed_group(ifname, &group_ifname).await;
        set_nm_managed(ifname, true).await;
        anyhow::bail!("P2P GO 已启动但读不到实际密码");
    }
    info!(
        "[P2P-GO] 实际凭据: ssid={} psk={} bssid={} freq={}MHz",
        group.ssid, group.psk, group.mac, group.freq
    );

    // GO 已建好且凭据读完，此时才暂停 NM 托管，防止它把主接口抢回去切 Hotspot。
    // 不能在建组前做：那会关掉 wpa_supplicant 实例。
    set_nm_managed(ifname, false).await;

    group.ip = "192.168.49.1".into();
    if let Err(e) = configure_go_network(&group_ifname) {
        let _ = cleanup_failed_group(ifname, &group_ifname).await;
        set_nm_managed(ifname, true).await;
        return Err(e);
    }

    let stored = crate::p2p_group::StoredGroup {
        id: group.id.clone(),
        ssid: group.ssid.clone(),
        psk: group.psk.clone(),
        nic: crate::p2p_group::NicIdentity {
            mac: physical_mac(ifname),
            ifname: ifname.to_string(),
        },
    };
    let _ = crate::p2p_group::save(&stored);

    *P2P_SESSION.lock().unwrap() = Some(P2pSessionState {
        sta_ifname: ifname.to_string(),
        group_ifname: group_ifname.clone(),
        network_id: None,
        dhcp: DHCP_CHILD.lock().unwrap().take(),
    });

    info!(
        "[P2P-GO] 已启动: id={} ssid={} psk={} bssid={} freq={}MHz ip={}",
        group.id, group.ssid, group.psk, group.mac, group.freq, group.ip
    );
    Ok(group)
}

/// 清理建组失败的现场：拆组、复位主接口模式。
async fn cleanup_failed_group(ifname: &str, group_ifname: &str) -> anyhow::Result<()> {
    let _ = cli(
        &["-i", ifname, "p2p_group_remove", group_ifname],
        Duration::from_secs(10),
    )
    .await;
    let _ = cli(
        &["-i", ifname, "p2p_group_remove", ifname],
        Duration::from_secs(5),
    )
    .await;
    let _ = cli(
        &["-i", ifname, "set", "p2p_no_group_iface", "0"],
        Duration::from_secs(5),
    )
    .await;
    Ok(())
}

/// 给 P2P GO 组接口配置固定 IP，并启动 dnsmasq DHCP。
///
/// Android 的 P2P 客户端默认从 `192.168.49.1` 网关取地址；这些操作需要
/// root / `CAP_NET_ADMIN`。失败时把明确原因交给上层，不静默假装成功。
fn configure_go_network(group_ifname: &str) -> anyhow::Result<()> {
    let ip = "192.168.49.1";
    run_ip(&["link", "set", group_ifname, "up"])?;
    let cidr = format!("{ip}/24");
    run_ip(&["addr", "replace", cidr.as_str(), "dev", group_ifname]).map_err(|e| {
        anyhow!(
            "配置 P2P GO 地址 {ip}/24 失败: {e}。\n\
             P2P GO 需要 root 或 CAP_NET_ADMIN；没有权限时请在设置中开启\
             「用普通 AP 冒充 Wi-Fi Direct GO」，或让系统网络管理器接管该接口。"
        )
    })?;

    let (dnsmasq, args) = dnsmasq_command(group_ifname, ip)?;
    let mut child = std::process::Command::new(&dnsmasq)
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("启动 DHCP 服务 {dnsmasq} 失败"))?;
    std::thread::sleep(Duration::from_millis(250));
    if let Ok(Some(status)) = child.try_wait() {
        anyhow::bail!(
            "DHCP 服务 {dnsmasq} 启动后立即退出（{status}）。\
             P2P GO 绑定 DHCP 端口需要 root/CAP_NET_ADMIN；\
             没有权限时请开启「用普通 AP 冒充 Wi-Fi Direct GO」，\
             或以具备网络管理权限的方式运行本程序。"
        );
    }
    *DHCP_CHILD.lock().unwrap() = Some(child);
    info!(
        "[P2P-GO] 组接口 {group_ifname} 已配置 {ip}/24，dnsmasq DHCP 已启动（{dnsmasq}）"
    );
    Ok(())
}

static DHCP_CHILD: Mutex<Option<std::process::Child>> = Mutex::new(None);

fn dnsmasq_command(ifname: &str, ip: &str) -> anyhow::Result<(String, Vec<String>)> {
    // GUI 进程的 PATH 通常不含 /usr/sbin，必须用绝对路径，否则 spawn 报
    // "No such file or directory"。
    let bin = ["/usr/sbin/dnsmasq", "/usr/bin/dnsmasq", "/sbin/dnsmasq"]
        .iter()
        .find(|path| std::path::Path::new(path).exists())
        .map(|path| path.to_string())
        .ok_or_else(|| anyhow!("未找到 dnsmasq（/usr/sbin/dnsmasq），无法为 P2P GO 提供 DHCP"))?;
    let args = vec![
        "--no-daemon".to_string(),
        "--no-resolv".to_string(),
        "--no-hosts".to_string(),
        "--leasefile-ro".to_string(),
        "--port=0".to_string(),
        "--bind-interfaces".to_string(),
        format!("--interface={ifname}"),
        "--dhcp-range=192.168.49.2,192.168.49.254,255.255.255.0,12h".to_string(),
        format!("--dhcp-option=3,{ip}"),
        format!("--dhcp-option=6,{ip}"),
    ];
    Ok((bin, args))
}

fn run_ip(args: &[&str]) -> anyhow::Result<()> {
    let out = std::process::Command::new("ip")
        .args(args)
        .stdin(Stdio::null())
        .output()
        .context("调用 ip 失败")?;
    if !out.status.success() {
        anyhow::bail!(
            "ip {} 失败: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(())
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
    // 否则 hostapd 实际 BSSID 与我们写进 P2pInfo 的不一致，接收端连不上。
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
    // 否则接收端按错误 BSSID 关联，表现为"密码正确却连不上"。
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
                    // 身份用物理网卡 MAC，而不是 GO/AP 的实际 BSSID。
                    nic: crate::p2p_group::NicIdentity {
                        mac: physical_mac(&group.ifname),
                        ifname: group.ifname.clone(),
                    },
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
    // 必须用 permaddr（永久 MAC），不能用 /sys/class/net/*/address：
    // P2P GO 会把主接口 MAC 换成随机值，address 随之变化，导致每次发送
    // 都误判"物理 MAC 变化"而反复重建分组。
    if let Ok(out) = std::process::Command::new("ip")
        .args(["-o", "link", "show", ifname])
        .output()
    {
        let text = String::from_utf8_lossy(&out.stdout);
        // 注意：`ip -o` 用反斜杠分隔各段，紧跟 permaddr 的 token 可能带尾随 `\`，
        // 必须先剥掉再做 MAC 校验，否则会把 "c0:...:cf\" 当成 MAC 存盘，
        // 下次比较永不相等、每次发送都重建分组。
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

/// 结束会话：拆 P2P 组或 AP，恢复原 WiFi 自动连接。
pub async fn stop_group(_ifname: &str) {
    let p2p = P2P_SESSION.lock().unwrap().take();
    if let Some(mut st) = p2p {
        if let Some(mut child) = st.dhcp.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        let _ = cli(
            &[
                "-i",
                &st.sta_ifname,
                "p2p_group_remove",
                &st.group_ifname,
            ],
            Duration::from_secs(10),
        )
        .await;
        if let Some(id) = st.network_id {
            let _ = cli(
                &["-i", &st.sta_ifname, "remove_network", &id.to_string()],
                Duration::from_secs(5),
            )
            .await;
        }
        // 恢复主接口正常 station 模式，去掉 P2P 临时地址。
        let cidr = "192.168.49.1/24";
        let _ = run_ip(&["addr", "del", cidr, "dev", &st.group_ifname]);
        let _ = cli(
            &["-i", &st.sta_ifname, "set", "p2p_no_group_iface", "0"],
            Duration::from_secs(5),
        )
        .await;
        // 恢复 NM 托管，让 NetworkManager 自己处理 station 重连；
        // 不主动 nmcli connect，避免误选 Hotspot 配置。
        set_nm_managed(&st.sta_ifname, true).await;
        info!("[P2P-GO] 组 {} 已移除，NM 托管已恢复", st.group_ifname);
    }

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
