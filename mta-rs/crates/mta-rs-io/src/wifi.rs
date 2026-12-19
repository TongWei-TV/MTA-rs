//! 连接手机 P2P 热点（DIRECT-*），GO 地址固定 192.168.49.1。
//!
//! 复用 Python 原型踩过的坑：
//! - 手机刚建热点时 NetworkManager 扫不到 → 先 rescan、等 3s、失败重试 8 次
//! - `nmcli dev wifi connect` 对 DIRECT-* 可能报 key-mgmt 缺失 → 手动 add/modify/up

use std::process::Stdio;
use std::time::Duration;
use tokio::process::Command;
use tracing::{info, warn};

/// 从 `nmcli -t -f BSSID,SSID` 输出里按 BSSID 找真实 SSID。
///
/// 手机写在 P2pInfo 里的 `ssid` 可能和热点实际广播的 SSID 不一致
/// （真机实测：P2pInfo 是 `DIRECT-hY-童炜的魅族 21`，实际是
/// `DIRECT-5p-MEIZU 21`），但 BSSID 一定一致，所以按 BSSID 匹配。
fn ssid_for_bssid(text: &str, mac: &str) -> Option<String> {
    let want = mac.replace(':', "").to_ascii_uppercase();
    for line in text.lines() {
        let Some((sep, _)) = line
            .char_indices()
            .find(|(i, c)| *c == ':' && (*i == 0 || !line[..*i].ends_with('\\')))
        else {
            continue;
        };
        let bssid = line[..sep].replace("\\:", "");
        if bssid.replace(':', "").to_ascii_uppercase() != want {
            continue;
        }
        let ssid = line[sep + 1..].to_string();
        if !ssid.is_empty() {
            return Some(ssid);
        }
    }
    None
}

async fn scan_ssids() -> String {
    match run(
        "nmcli",
        &["-t", "-f", "BSSID,SSID", "dev", "wifi", "list", "--rescan", "yes"],
        Duration::from_secs(30),
    )
    .await
    {
        Ok(out) => String::from_utf8_lossy(&out.stdout).to_string(),
        Err(_) => String::new(),
    }
}

async fn run(cmd: &str, args: &[&str], timeout: Duration) -> std::io::Result<std::process::Output> {
    let mut command = Command::new(cmd);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    // 放到独立进程组：终端 Ctrl-C 只通知本进程，由后端决定何时优雅关闭；
    // 否则 nmcli 会被 SIGINT 直接杀掉，连接/注销做到一半，关闭流程也拿不到 WSS 状态。
    #[cfg(unix)]
    command.process_group(0);
    let fut = command.output();
    match tokio::time::timeout(timeout, fut).await {
        Ok(r) => r,
        Err(_) => Err(std::io::Error::new(
            std::io::ErrorKind::TimedOut,
            format!("{cmd} 超时"),
        )),
    }
}

fn short_err(out: &std::process::Output) -> String {
    let s = if out.stderr.is_empty() {
        String::from_utf8_lossy(&out.stdout).to_string()
    } else {
        String::from_utf8_lossy(&out.stderr).to_string()
    };
    s.replace('\n', " ").chars().take(160).collect()
}

/// 连接 P2P 热点。
///
/// 关键点（真机校准）：
/// - `nmcli dev wifi connect "<ssid>"` 会报“未发现 SSID 的网络”，
///   但预先建好连接配置再 `connection up` 可以连上；
/// - 手机热点存活时间有限，所以第一轮不扫描，直接用 P2pInfo 的
///   SSID/BSSID 建配置激活，失败后再按 BSSID 扫描纠正 SSID；
/// - 配置加 `802-11-wireless.hidden yes`，让 NM 发定向 probe，激活更快。
pub async fn connect_p2p(ssid: &str, psk: &str, mac: &str) -> Option<String> {
    let t0 = std::time::Instant::now();
    info!("[WIFI] 目标热点: {ssid}（BSSID {mac}）");

    let _ = run("nmcli", &["radio", "wifi", "on"], Duration::from_secs(20)).await;
    let ifname = wifi_ifname().await;
    if let Some(dev) = &ifname {
        info!("[WIFI] 无线接口: {dev}");
    }

    // 第一轮：直接用 P2pInfo 的 SSID，不扫描（省 3~5 秒）
    if let Some(ip) = profile_up(ifname.as_deref(), ssid, psk, mac).await {
        info!("[WIFI] 直连成功，耗时 {:.1}s", t0.elapsed().as_secs_f32());
        return Some(ip);
    }

    // 后续：按 BSSID 从扫描结果里纠正 SSID 再试
    for attempt in 1..=5 {
        let list = scan_ssids().await;
        let target = ssid_for_bssid(&list, mac).unwrap_or_else(|| ssid.to_string());
        info!(
            "[WIFI] 重试 {attempt}/5：SSID = {target}（扫到 {} 个网络）",
            list.lines().count()
        );
        if let Some(ip) = profile_up(ifname.as_deref(), &target, psk, mac).await {
            info!("[WIFI] 连接成功，耗时 {:.1}s", t0.elapsed().as_secs_f32());
            return Some(ip);
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }

    warn!(
        "[WIFI] 连接失败（总耗时 {:.1}s）",
        t0.elapsed().as_secs_f32()
    );
    None
}

async fn wifi_ifname() -> Option<String> {
    let out = run(
        "nmcli",
        &["-t", "-f", "DEVICE,TYPE", "dev", "status"],
        Duration::from_secs(15),
    )
    .await
    .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    text.lines().find_map(|l| {
        let (dev, ty) = l.split_once(':')?;
        (ty == "wifi").then(|| dev.to_string())
    })
}

/// 建一份 `mta-p2p` 配置并激活。DIRECT-* 热点对 nmcli 的 SSID 匹配有问题，
/// 直接给配置写死 SSID/BSSID/PSK 最稳。
async fn profile_up(
    ifname: Option<&str>,
    ssid: &str,
    psk: &str,
    mac: &str,
) -> Option<String> {
    let _ = run(
        "nmcli",
        &["connection", "delete", "mta-p2p"],
        Duration::from_secs(15),
    )
    .await;

    let mut add: Vec<String> = vec![
        "connection".into(), "add".into(), "type".into(), "wifi".into(),
        "con-name".into(), "mta-p2p".into(),
    ];
    if let Some(dev) = ifname {
        add.push("ifname".into());
        add.push(dev.to_string());
    }
    add.push("ssid".into());
    add.push(ssid.to_string());
    let add_refs: Vec<&str> = add.iter().map(|s| s.as_str()).collect();
    match run("nmcli", &add_refs, Duration::from_secs(20)).await {
        Ok(out) if out.status.success() => {}
        Ok(out) => {
            warn!("[WIFI] 建配置失败: {}", short_err(&out));
            return None;
        }
        Err(e) => {
            warn!("[WIFI] 建配置异常: {e}");
            return None;
        }
    }

    let mut modify: Vec<String> = vec![
        "connection".into(), "modify".into(), "mta-p2p".into(),
        "connection.autoconnect".into(), "no".into(),
        "802-11-wireless.hidden".into(), "yes".into(),
    ];
    if !mac.is_empty() {
        modify.push("802-11-wireless.bssid".into());
        modify.push(mac.to_string());
    }
    if !psk.is_empty() {
        modify.push("wifi-sec.key-mgmt".into());
        modify.push("wpa-psk".into());
        modify.push("wifi-sec.psk".into());
        modify.push(psk.to_string());
    }
    let mod_refs: Vec<&str> = modify.iter().map(|s| s.as_str()).collect();
    if let Ok(out) = run("nmcli", &mod_refs, Duration::from_secs(20)).await {
        if !out.status.success() {
            warn!("[WIFI] 配置 modify 失败: {}", short_err(&out));
        }
    }

    match run(
        "nmcli",
        &["connection", "up", "mta-p2p"],
        Duration::from_secs(30),
    )
    .await
    {
        Ok(out) if out.status.success() => {
            // `connection up` 返回时 DHCP 可能还没回来，等 P2P 网段地址
            let ip = match ifname {
                Some(dev) => wait_for_ip(dev).await,
                None => None,
            };
            // GO 地址 = DHCP 默认网关（真机实测是 192.168.185.129，不是 .1）
            if let Some(dev) = ifname {
                if let Some(gw) = gateway_of(dev).await {
                    info!("[WIFI] GO 网关 = {gw}");
                    return Some(gw);
                }
            }
            // 打一下 DHCP 网关/路由，方便对照 GO 地址
            if let Ok(o) = run(
                "nmcli",
                &["-g", "DHCP4.OPTION", "connection", "show", "mta-p2p"],
                Duration::from_secs(10),
            )
            .await
            {
                for line in String::from_utf8_lossy(&o.stdout).lines() {
                    if line.contains("routers") || line.contains("dhcp_server_identifier") {
                        info!("[WIFI] {line}");
                    }
                }
            }
            if let Ok(o) = run("ip", &["route", "show"], Duration::from_secs(10)).await {
                for line in String::from_utf8_lossy(&o.stdout).lines() {
                    if line.contains("wlp") || line.contains("192.168.") {
                        info!("[WIFI] route: {line}");
                    }
                }
            }
            // 没有默认路由就退回同网段 .1
            ip.map(|addr| go_host(&addr))
        }
        Ok(out) => {
            warn!("[WIFI] connection up 失败: {}", short_err(&out));
            None
        }
        Err(e) => {
            warn!("[WIFI] connection up 超时/异常: {e}");
            None
        }
    }
}

async fn wait_for_ip(dev: &str) -> Option<String> {
    for _ in 0..60 {
        if let Ok(ip) = run(
            "ip",
            &["-4", "-o", "addr", "show", "dev", dev],
            Duration::from_secs(10),
        )
        .await
        {
            let text = String::from_utf8_lossy(&ip.stdout);
            if let Some(addr) = parse_ipv4(&text) {
                info!("[WIFI] 拿到地址: {addr}");
                return Some(addr);
            }
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    if let Ok(ip) = run("ip", &["-4", "-o", "addr", "show"], Duration::from_secs(10)).await {
        warn!(
            "[WIFI] 等 DHCP 超时，当前地址: {}",
            String::from_utf8_lossy(&ip.stdout).replace('\n', " ")
        );
    }
    None
}

/// 从 `ip route show dev <dev>` 里取默认网关。
async fn gateway_of(dev: &str) -> Option<String> {
    let out = run("ip", &["route", "show", "dev", dev], Duration::from_secs(10))
        .await
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    for line in text.lines() {
        let mut it = line.split_whitespace();
        if it.next() == Some("default") && it.next() == Some("via") {
            if let Some(gw) = it.next() {
                return Some(gw.to_string());
            }
        }
    }
    None
}

/// 从 `ip -4 -o addr` 输出里取第一个 IPv4（不带掩码）。
fn parse_ipv4(text: &str) -> Option<String> {
    let pos = text.find(" inet ")?;
    let cidr = text[pos + 6..].split_whitespace().next()?;
    cidr.split('/').next().map(|s| s.to_string())
}

/// GO 地址：取同网段的第一个主机（Android P2P GO 就是 DHCP 网关）。
/// 真机实测网段不是固定的 192.168.49.x，而是 192.168.164.x。
fn go_host(ip: &str) -> String {
    let addr: std::net::Ipv4Addr = match ip.parse() {
        Ok(a) => a,
        Err(_) => return "192.168.49.1".to_string(),
    };
    let n = u32::from(addr);
    // 默认 /24 网段取 x.x.x.1；若 DHCP 分配的第三段是 0 就退回固定值
    format!(
        "{}.{}.{}.1",
        (n >> 24) & 0xff,
        (n >> 16) & 0xff,
        (n >> 8) & 0xff
    )
}

/// 启动检查用：返回当前处于活动状态的 `mta-p2p` 连接所在设备。
///
/// 只查询，不断开；用于发现上次退出遗留的 P2P 连接。没有活动连接时返回 `Ok(None)`。
pub async fn p2p_active_device() -> std::io::Result<Option<String>> {
    let out = run(
        "nmcli",
        &[
            "-t",
            "-f",
            "NAME,DEVICE",
            "connection",
            "show",
            "--active",
        ],
        Duration::from_secs(10),
    )
    .await?;
    if !out.status.success() {
        return Err(std::io::Error::other(format!(
            "nmcli 查询活动连接失败: {}",
            short_err(&out)
        )));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    for line in text.lines() {
        let Some((name, device)) = line.split_once(':') else {
            continue;
        };
        if name == "mta-p2p" {
            let device = device.trim();
            return Ok(Some(if device.is_empty() {
                "未知设备".to_string()
            } else {
                device.to_string()
            }));
        }
    }
    Ok(None)
}

/// 传输结束后断开 P2P 连接，恢复原来的网络。
pub async fn disconnect_p2p() {
    let _ = run(
        "nmcli",
        &["connection", "down", "mta-p2p"],
        Duration::from_secs(20),
    )
    .await;
    info!("[WIFI] 已断开 mta-p2p");
}

#[cfg(test)]
mod tests {
    use super::ssid_for_bssid;

    #[test]
    fn derives_go_host_from_dhcp_lease() {
        assert_eq!(super::go_host("192.168.164.131"), "192.168.164.1");
        assert_eq!(super::go_host("192.168.49.57"), "192.168.49.1");
    }

    #[test]
    fn parses_ipv4_from_ip_output() {
        let text = "3: wlp2s0    inet 192.168.164.131/24 brd 192.168.164.255 scope global dynamic\n";
        assert_eq!(super::parse_ipv4(text).as_deref(), Some("192.168.164.131"));
    }

    #[test]
    fn parses_terse_bssid_line() {
        let text = concat!(
            "16\\:52\\:34\\:74\\:FB\\:23:DIRECT-5p-MEIZU 21\n",
            "AA\\:BB\\:CC\\:DD\\:EE\\:FF:other\n"
        );
        assert_eq!(
            ssid_for_bssid(text, "16:52:34:74:fb:23").as_deref(),
            Some("DIRECT-5p-MEIZU 21")
        );
        assert_eq!(ssid_for_bssid(text, "AA:BB:CC:DD:EE:FF").as_deref(), Some("other"));
        assert_eq!(ssid_for_bssid(text, "00:00:00:00:00:00"), None);
    }
}
