//! root 特权 P2P helper：以独立 wpa_supplicant 建 Wi-Fi Direct GO。
//!
//! 背景：系统 wpa_supplicant 以 `-u -s`（D-Bus 按需）模式运行，`managed no`
//! 会关掉它的接口 socket，导致建组命令连不上；而独立组接口在本机 GO 会立刻
//! 被拆。唯一稳定路径是：暂时 unmanaged → 停 systemd 实例 → 启独立
//! wpa_supplicant（有稳定 ctrl socket）→ persistent network 建 GO → 读组接口。
//!
//! 全程只有本服务以 root 运行；GUI 走 D-Bus 调 CreateGroup/DestroyGroup，
//! 凭据由 GUI 从 p2p_group.json 传入并复用，GO 的 SSID/PSK 就是传入值，
//! 不再需要读随机密码。
//!
//! 调用方授权由系统 D-Bus 策略完成：仅允许指定用户（安装时生成的
//! `/etc/dbus-1/system.d/io.github.mta_rs.P2PHelper.conf` 的 `<policy user="...">`）
//! 发送本服务消息，其余用户由 dbus-daemon 直接拒绝；因此 helper 内不再调用 polkit，
//! 发送方发文件时无需每次输入管理员密码。
//!
//! D-Bus：
//!   name=io.github.mta_rs.P2PHelper
//!   path=/io/github/mta_rs/P2PHelper
//!   iface=io.github.mta_rs.P2PHelper
//!     CreateGroup(ifname, ssid, psk, band, target_freq) -> (bssid, p2p_dev_addr, actual_freq)
//!       band=2/5 表示只要求 2.4GHz/5GHz 频段，具体信道由 wpa_supplicant 选；
//!       target_freq>0 时强制 p2p_group_add 在该 MHz 信道建组，0 表示沿用自动选频；
//!       actual_freq 是从 wpa_cli status 的 freq= 读出的实际 MHz。
//!     DestroyGroup() -> ()
//!     Active() -> bool

use std::sync::Mutex;
use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use tracing::{info, warn};
use zbus::interface;

const DBUS_NAME: &str = "io.github.mta_rs.P2PHelper";
const DBUS_PATH: &str = "/io/github/mta_rs/P2PHelper";
/// systemd `RuntimeDirectory=mta-rs-p2p-helper` 提供（root 可写，服务停止自动清理）。
/// 运行态文件避免放在全局 /tmp，防止普通用户预创建/符号链接攻击。
const RUNTIME_DIR: &str = "/run/mta-rs-p2p-helper";
const CONF_PATH: &str = "/run/mta-rs-p2p-helper/wpa.conf";
const WPA_LOG: &str = "/run/mta-rs-p2p-helper/wpa.log";
const WPA_ERR: &str = "/run/mta-rs-p2p-helper/wpa.err";
const DNSMASQ_ERR: &str = "/run/mta-rs-p2p-helper/dnsmasq.err";
const GO_IP: &str = "192.168.49.1";

/// 按候选顺序找外部可执行文件：优先 PATH，再补 Debian/usrmerge 的 /usr/sbin、/sbin。
fn find_bin(name: &str) -> Option<String> {
    for p in [
        name,
        &format!("/usr/sbin/{name}"),
        &format!("/sbin/{name}"),
        &format!("/usr/bin/{name}"),
    ] {
        if std::path::Path::new(p).is_file() {
            return Some(p.to_string());
        }
    }
    None
}

fn require_bin(name: &str) -> Result<String> {
    find_bin(name).ok_or_else(|| anyhow!("未找到外部命令 {name}"))
}

/// helper 持有的会话状态。
#[derive(Default)]
struct Session {
    ifname: String,
    group_ifname: String,
    supplicant_pid: Option<u32>,
    dnsmasq_pid: Option<u32>,
    nm_managed_no: bool,
}

struct P2pHelper {
    state: Mutex<Session>,
}

#[interface(name = "io.github.mta_rs.P2PHelper")]
impl P2pHelper {
    /// 建组：unmanaged → 独立 supplicant → persistent 建 GO → 配 IP/DHCP。
    /// 返回 (bssid, p2p_dev_addr, actual_freq)；SSID/PSK 就是传入值。
    /// bssid 用于普通 Wi-Fi 按 BSSID 精确连接；p2p_dev_addr 用于 Android
    /// P2P fast-connect（WifiP2pManager.connect(deviceAddress) 认主接口 P2P 地址）。
    async fn create_group(
        &self,
        ifname: String,
        ssid: String,
        psk: String,
        band: u32,
        target_freq: u32,
    ) -> zbus::fdo::Result<(String, String, u32)> {
        let s = self
            .create_group_inner(&ifname, &ssid, &psk, band, target_freq)
            .await
            .map_err(|e| zbus::fdo::Error::Failed(format!("{e:#}")))?;
        Ok(s)
    }

    /// 拆组并恢复环境。
    async fn destroy_group(&self) -> zbus::fdo::Result<()> {
        self.destroy_group_inner()
            .await
            .map_err(|e| zbus::fdo::Error::Failed(format!("{e:#}")))
    }

    async fn active(&self) -> zbus::fdo::Result<bool> {
        Ok(self.state.lock().unwrap().supplicant_pid.is_some())
    }
}

impl P2pHelper {
    async fn create_group_inner(
        &self,
        ifname: &str,
        ssid: &str,
        psk: &str,
        band: u32,
        target_freq: u32,
    ) -> Result<(String, String, u32)> {
        let r = self
            .create_group_body(ifname, ssid, psk, band, target_freq)
            .await;
        if r.is_err() {
            // 5GHz 失败后发送端会立刻以 2.4GHz 重试；先完整拆掉半成品，
            // 避免残留 supplicant/组接口让下一次建组也失败。
            let _ = self.destroy_group_inner().await;
            // 建组任何阶段失败都要恢复 NM 托管，不能让网卡卡在 unmanaged。
            let _ = run("nmcli", &["device", "set", ifname, "managed", "yes"]);
        }
        r
    }

    async fn create_group_body(
        &self,
        ifname: &str,
        ssid: &str,
        psk: &str,
        band: u32,
        target_freq: u32,
    ) -> Result<(String, String, u32)> {
        // 自愈：发现残留会话先清理（上次发送异常/应用崩溃可能没调 DestroyGroup）
        if self.state.lock().unwrap().supplicant_pid.is_some() {
            warn!("[HELPER] 发现残留 P2P GO 会话，先自动清理");
            let _ = self.destroy_group_inner().await;
        }
        if !is_root() {
            return Err(anyhow!("helper 必须以 root 运行"));
        }
        if band != 2 && band != 5 {
            return Err(anyhow!("不支持的频段: {band}（只允许 2 或 5）"));
        }

        info!("[HELPER] CreateGroup ifname={ifname} ssid={ssid} band={band}GHz target_freq={target_freq}MHz");

        // 清僵尸 dnsmasq：旧版本留下的进程按 `dnsmasq.*mta-rs-wpa` 根本匹配不到，
        // 一直占着 192.168.49.1:67，新 dnsmasq 绑不上就静默退出 → 接收端拿到 OFFER
        // 却没有 ACK（真机 23:51 那次就是这样）。按 DHCP 网段特征精确清理。
        kill_stale_dnsmasq();

        // 1. 暂停 NM 托管并停 systemd supplicant（否则它占着接口/D-Bus 名）
        run("nmcli", &["device", "set", ifname, "managed", "no"])?;
        {
            let mut st = self.state.lock().unwrap();
            st.ifname = ifname.to_string();
            st.nm_managed_no = true;
        }
        // 不碰 systemctl：managed no 已让 NM 停掉该设备的 -u 实例并删除 socket。

        // 2. 写临时配置并起独立 supplicant
        std::fs::create_dir_all(RUNTIME_DIR).context("创建运行态目录失败")?;
        let conf = format!(
            "ctrl_interface=DIR=/run/wpa_supplicant GROUP=netdev\n\
             update_config=1\n\
             ap_scan=1\n\
             p2p_no_group_iface=0\n"
        );
        std::fs::write(CONF_PATH, conf).context("写临时 wpa 配置失败")?;
        // 用 spawn 而非 -B：能拿到 PID，并检查进程是否立刻退出（失败原因可能在 stdout）。
        // stderr 写日志文件，失败时能拿到真实原因。
        let _ = std::fs::write(WPA_ERR, b"");
        let err_file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(WPA_ERR)
            .ok();
        // 等 NM 停掉 -u 实例、删掉旧 socket，否则独立实例起不来。
        for _ in 0..40 {
            let sock = format!("/run/wpa_supplicant/{ifname}");
            if !std::path::Path::new(&sock).exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        let mut cmd = std::process::Command::new(require_bin("wpa_supplicant")?);
        // -f：把 wpa_supplicant 自己的事件日志（含 AP-STA-CONNECTED /
        // 4-way handshake 失败 / deauth 原因）落到文件，排查"接收端没连上热点"用。
        let _ = std::fs::write(WPA_LOG, b"");
        cmd.args([
            "-i",
            ifname,
            "-c",
            CONF_PATH,
            "-D",
            "nl80211",
            "-f",
            WPA_LOG,
            // -d：debug 级别，记录关联/四次握手细节与被踢下线的原因，
            // 用于排查"接收端连上又秒断"。
            "-d",
            "-B",
        ])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null());
        if let Some(f) = err_file {
            cmd.stderr(f);
        } else {
            cmd.stderr(std::process::Stdio::null());
        }
        // -B 模式：spawn 的父进程会立刻 fork 出 daemon 后退出，child 退出是正常的。
        let mut child = cmd.spawn().context("启动独立 wpa_supplicant 失败")?;
        let _ = child.wait();
        wait_ctrl_socket(ifname)?;
        // daemon 化后的真实 PID 用 pgrep 找（按控制接口配置路径唯一标识）。
        let pid = std::process::Command::new("pgrep")
            .args(["-f", &format!("wpa_supplicant -i {ifname} -c {CONF_PATH}")])
            .output()
            .ok()
            .and_then(|o| String::from_utf8_lossy(&o.stdout).trim().parse::<u32>().ok());
        if pid.is_none() {
            let detail = std::fs::read_to_string(WPA_ERR)
                .unwrap_or_default()
                .lines()
                .rev()
                .take(15)
                .collect::<Vec<_>>()
                .join("\n");
            return Err(anyhow!("独立 wpa_supplicant daemon 未存活:\n{detail}"));
        }
        let pid = pid.unwrap();
        self.state.lock().unwrap().supplicant_pid = Some(pid);

        // 3. persistent network（凭据由调用方传入，复用 p2p_group.json）
        let id = wpa_cli(ifname, &["add_network"])?.trim().to_string();
        for (k, v) in [
            ("ssid", format!("\"{ssid}\"")),
            ("psk", format!("\"{psk}\"")),
            ("key_mgmt", "WPA-PSK".into()),
            ("mode", "3".into()),
            ("disabled", "2".into()),
        ] {
            wpa_cli(ifname, &["set_network", &id, k, &v])?;
        }
        // freq=2/5 让 wpa_supplicant 自动选该频段最佳信道；target_freq>0 强制指定 MHz。
        let freq_arg = if target_freq > 0 {
            target_freq.to_string()
        } else {
            band.to_string()
        };
        let add = wpa_cli(
            ifname,
            &[
                "p2p_group_add",
                &format!("persistent={id}"),
                &format!("freq={freq_arg}"),
            ],
        );
        add?;

        // 4. 找组接口，读实际 BSSID/频率（SSID/PSK 已知，不读密码）
        let group_ifname = wait_group_iface(ifname)?;
        self.state.lock().unwrap().group_ifname = group_ifname.clone();
        let status = wpa_cli_ok(&group_ifname, &["status"])?;
        let bssid = status
            .lines()
            .find_map(|l| l.strip_prefix("bssid="))
            .unwrap_or("")
            .trim()
            .to_string();
        // Android P2P fast-connect（小米/红米接收端）用 WifiP2pManager.connect(deviceAddress)
        // 找 peer，认的是主接口的 p2p_device_address，不是 group interface 的 BSSID。
        // 二者相差 +2（如 c0:.. vs c2:..）；原先把 bssid 当 mac 写进 P2pInfo 导致红米
        // p2p_connect 找不到 peer、82ms 就 group=null。这里回退读取 p2p_device_address，
        // 读不到时仍回退 bssid（兼容老 supplicant / 非 P2P 路径）。
        let p2p_dev_addr = status
            .lines()
            .find_map(|l| l.strip_prefix("p2p_device_address="))
            .map(|v| v.trim().to_string())
            .filter(|v| v.len() == 17 && v.chars().filter(|c| *c == ':').count() == 5)
            .unwrap_or_else(|| bssid.clone());
        // 凭据里必须写实际频率；不能把频段值 2/5 当成 MHz 兜底。
        let actual_freq: u32 = status
            .lines()
            .find_map(|l| l.strip_prefix("freq="))
            .and_then(|v| v.trim().parse().ok())
            .filter(|f| *f > 0)
            .ok_or_else(|| anyhow!("GO status 缺少有效 freq=，无法确定实际频率"))?;

        // 5. 配 GO 地址 + dnsmasq DHCP
        run("ip", &["link", "set", &group_ifname, "up"])?;
        let cidr = format!("{GO_IP}/24");
        run("ip", &["addr", "replace", &cidr, "dev", &group_ifname])?;
        // dnsmasq 必须真正存活：绑不上 67 端口时旧代码 `&` 后静默退出，
        // 表现就是"接收端连上热点却拿不到 IP，永远等不到 TCP"。
        let _ = std::fs::write(DNSMASQ_ERR, b"");
        let mut dc = std::process::Command::new(require_bin("dnsmasq")?);
        dc.args([
            "--no-daemon",
            "--no-resolv",
            "--no-hosts",
            "--leasefile-ro",
            "--port=0",
            "--log-dhcp",
        ])
        .arg(format!("--interface={group_ifname}"))
        .args([
            "--dhcp-range=192.168.49.2,192.168.49.254,255.255.255.0,12h",
            "--dhcp-option=3,192.168.49.1",
            "--dhcp-option=6,192.168.49.1",
        ])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null());
        match std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(DNSMASQ_ERR)
        {
            Ok(f) => {
                dc.stderr(f);
            }
            Err(_) => {
                dc.stderr(std::process::Stdio::null());
            }
        }
        let dns_child = dc.spawn().context("启动 dnsmasq 失败")?;
        let dns_pid = dns_child.id();
        std::thread::sleep(Duration::from_millis(400));
        let alive = std::process::Command::new(require_bin("kill")?)
            .args(["-0", &dns_pid.to_string()])
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if !alive {
            let detail = std::fs::read_to_string(DNSMASQ_ERR)
                .unwrap_or_default()
                .lines()
                .rev()
                .take(5)
                .collect::<Vec<_>>()
                .join("\n");
            anyhow::bail!("dnsmasq 启动失败（接收端将拿不到 DHCP 地址）: {detail}");
        }
        self.state.lock().unwrap().dnsmasq_pid = Some(dns_pid);
        info!("[HELPER] dnsmasq 已就绪 pid={dns_pid} iface={group_ifname}");

        {
            let mut st = self.state.lock().unwrap();
            st.group_ifname = group_ifname.clone();
            st.supplicant_pid = Some(pid);
        }

        info!(
            "[HELPER] GO 就绪: {group_ifname} ssid={ssid} psk={psk} bssid={bssid} p2p_dev_addr={p2p_dev_addr} freq={actual_freq}"
        );
        spawn_station_monitor(group_ifname.clone());
        // 同时返回 BSSID 与 p2p_device_address，供发送端按"先 BSSID、失败后
        // p2p_dev_addr"策略重发凭据：魅族17 用 BSSID 连、红米用 P2P 地址连。
        Ok((bssid, p2p_dev_addr, actual_freq))
    }

    async fn destroy_group_inner(&self) -> Result<()> {
        let st = std::mem::take(&mut *self.state.lock().unwrap());
        if st.ifname.is_empty() {
            return Ok(());
        }
        info!("[HELPER] DestroyGroup ifname={}", st.ifname);
        if let Some(pid) = st.dnsmasq_pid {
            let _ = run_sh(&format!("kill {pid} 2>/dev/null || true"));
        }
        kill_stale_dnsmasq();
        if !st.group_ifname.is_empty() {
            let _ = run(
                &require_bin("wpa_cli")?,
                &["-i", &st.ifname, "p2p_group_remove", &st.group_ifname],
            );
            let cidr = format!("{GO_IP}/24");
            let _ = run("ip", &["addr", "del", &cidr, "dev", &st.group_ifname]);
        }
        if let Some(pid) = st.supplicant_pid {
            let _ = run_sh(&format!("kill {pid} 2>/dev/null || true"));
        }
        if st.nm_managed_no {
            let _ = run("nmcli", &["device", "set", &st.ifname, "managed", "yes"]);
        }
        // 不碰 systemctl、不 device connect：managed yes 会让 NM 自己重新拉起
        // wpa_supplicant -u 实例、重建 socket，并按 autoconnect 恢复 station。
        // 等 socket 就绪，便于下一次发送立刻可用。
        for _ in 0..40 {
            let sock = format!("/run/wpa_supplicant/{}", st.ifname);
            if std::path::Path::new(&sock).exists() {
                info!("[HELPER] NM 已恢复 {} 的 wpa socket", st.ifname);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
        info!("[HELPER] 环境已恢复（NM 自行恢复 supplicant + station）");
        Ok(())
    }
}

/// 按我们自己的 DHCP 网段特征清理残留 dnsmasq（跨会话、跨版本都有效）。
/// 轮询 GO 接口的关联设备数：接收端到底有没有连上热点，journal 里一眼能看到。
fn spawn_station_monitor(ifname: String) {
    std::thread::spawn(move || {
        let mut last: Option<usize> = None;
        loop {
            if !std::path::Path::new(&format!("/sys/class/net/{ifname}")).exists() {
                break;
            }
            let stations: Vec<String> = find_bin("iw")
                .map(|bin| {
                    std::process::Command::new(bin)
                        .args(["dev", &ifname, "station", "dump"])
                        .output()
                        .map(|o| {
                            String::from_utf8_lossy(&o.stdout)
                                .lines()
                                .filter_map(|l| l.strip_prefix("Station ").map(|a| a.trim().to_string()))
                                .collect()
                        })
                        .unwrap_or_default()
                })
                .unwrap_or_default();
            let n = stations.len();
            if last != Some(n) {
                if n == 0 {
                    info!("[HELPER] GO 接口 {ifname} 当前无设备接入");
                } else {
                    info!("[HELPER] GO 接口 {ifname} 已接入 {n} 台设备: {stations:?}");
                }
                last = Some(n);
            }
            std::thread::sleep(Duration::from_millis(1500));
        }
    });
}

fn kill_stale_dnsmasq() {
    let _ = run_sh("pkill -f 'dnsmasq.*dhcp-range=192.168.49' 2>/dev/null || true");
}

fn is_root() -> bool {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|t| {
            t.lines()
                .find_map(|l| l.strip_prefix("Uid:"))
                .and_then(|v| v.split_whitespace().nth(1))
                .and_then(|v| v.parse::<u32>().ok())
        })
        == Some(0)
}

fn run(prog: &str, args: &[&str]) -> Result<std::process::Output> {
    let out = std::process::Command::new(prog)
        .args(args)
        .stdin(std::process::Stdio::null())
        .output()
        .with_context(|| format!("执行 {prog} {} 失败", args.join(" ")))?;
    if !out.status.success() {
        anyhow::bail!(
            "{} {} 失败: {}",
            prog,
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(out)
}

fn run_sh(cmd: &str) -> Result<std::process::Output> {
    std::process::Command::new("/bin/sh")
        .arg("-c")
        .arg(cmd)
        .stdin(std::process::Stdio::null())
        .output()
        .context("执行 shell 失败")
}

fn wpa_cli(ifname: &str, args: &[&str]) -> Result<String> {
    let mut full = vec!["-i", ifname];
    full.extend_from_slice(args);
    let out = run(&require_bin("wpa_cli")?, &full)?;
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if text.eq_ignore_ascii_case("FAIL") {
        anyhow::bail!("wpa_cli {} 返回 FAIL", args.join(" "));
    }
    Ok(text)
}

fn wpa_cli_ok(ifname: &str, args: &[&str]) -> Result<String> {
    wpa_cli(ifname, args)
}

fn wait_ctrl_socket(ifname: &str) -> Result<()> {
    let path = format!("/run/wpa_supplicant/{ifname}");
    for _ in 0..40 {
        if std::path::Path::new(&path).exists() {
            // 等 supplicant 真正响应
            if let Ok(out) = run(&require_bin("wpa_cli")?, &["-i", ifname, "ping"]) {
                if String::from_utf8_lossy(&out.stdout).trim() == "PONG" {
                    return Ok(());
                }
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    anyhow::bail!("wpa_supplicant 控制接口未就绪: {path}")
}

fn wait_group_iface(ifname: &str) -> Result<String> {
    for _ in 0..60 {
        let entries = std::fs::read_dir("/sys/class/net").ok();
        if let Some(entries) = entries {
            let mut names: Vec<String> = entries
                .flatten()
                .map(|e| e.file_name().to_string_lossy().to_string())
                .filter(|n| {
                    n.starts_with("p2p-")
                        && !n.starts_with("p2p-dev")
                        && n.starts_with(&format!("p2p-{ifname}-"))
                })
                .collect();
            names.sort();
            if let Some(n) = names.first() {
                return Ok(n.clone());
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    anyhow::bail!("P2P 组接口未出现")
}

#[tokio::main]
async fn main() -> Result<()> {
    // systemd ExecStop 调 --internal-destroy：简短调用 D-Bus DestroyGroup 后退出。
    // 用户态调用已由 D-Bus 系统策略限定到安装用户（见本文件头注释）。
    if std::env::args().any(|a| a == "--internal-destroy") {
        let conn = zbus::Connection::system().await?;
        let p = zbus::Proxy::new(
            &conn,
            DBUS_NAME,
            DBUS_PATH,
            DBUS_NAME,
        )
        .await?;
        let _: Result<(), zbus::Error> = p.call("DestroyGroup", &()).await;
        return Ok(());
    }

    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .with_target(false)
        .init();

    if !is_root() {
        anyhow::bail!("mta-rs-p2p-helper 必须以 root 运行");
    }

    let _conn = zbus::Connection::system()
        .await
        .context("连接系统 D-Bus 失败")?;
    let helper = P2pHelper {
        state: Mutex::new(Session::default()),
    };
    _conn.object_server()
        .at(DBUS_PATH, helper)
        .await
        .context("导出 P2PHelper 对象失败")?;
    _conn.request_name(DBUS_NAME).await?;
    info!("[HELPER] {DBUS_NAME} 就绪");

    // 服务运行期间保持连接；收到 SIGTERM 时用 drop 兜底清理不够，
    // 由 systemd ExecStop 调 DestroyGroup。
    tokio::signal::ctrl_c().await?;
    Ok(())
}
