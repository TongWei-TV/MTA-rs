//! 用户配置：`~/.config/mta-rs/config.json`（旧目录 `mta-receive` / `mta-linux` 自动迁移）。
//!
//! 纯 std 实现（无 glib 依赖）：路径按 XDG 规范解析，CLI 与 GTK 前端共用同一份配置。

use std::fmt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// 桌面/D-Bus 应用 ID（用于 autostart 文件名）。
pub const APP_ID: &str = "io.github.mta_rs.MtaRs";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub download_dir: String,
    pub auto_accept: bool,
    /// 开启后 CHAR_STATUS 输出 P-256 公钥，并对收到带 key 的 P2pInfo 解密。
    /// 真机默认不加密，关闭即可（当前真机未观察到主动加密的场景）。
    pub encrypt_receive: bool,
    pub autostart: bool,
    /// 发送时手机显示的本机名称；空 = 自动读取系统设备名。
    pub device_name: String,
    /// 写入 P2pInfo 后若接收端未接入 GO，是否每 2 秒自动重写一次（最多 5 次）。
    pub auto_resend_credentials: bool,
    /// P2P GO 选频策略："peer_wifi" 优先接收端 CHAR_STATUS 上报频率；
    /// "auto" 沿用原 [5,2] 自动选频。
    #[serde(default = "default_go_freq_policy")]
    pub go_freq_policy: String,
    /// 发送时本机主广播 ServiceData 的品牌 ID（低字节）。
    pub adv_brand: u8,
    /// 后台日志级别。
    #[serde(default)]
    pub log_level: LogLevel,
    /// 优雅关闭时前端等待会话收尾的最长秒数；None 或 0 = 不超时（后端默认不超时）。
    #[serde(default)]
    pub shutdown_timeout_secs: Option<u64>,
}

/// 后台日志级别，持久化到配置。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum LogLevel {
    Error,
    Warn,
    #[default]
    Info,
    Debug,
    Trace,
}

impl LogLevel {
    pub fn as_filter(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warn => "warn",
            Self::Info => "info",
            Self::Debug => "debug",
            Self::Trace => "trace",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Error => "错误 (error)",
            Self::Warn => "警告 (warn)",
            Self::Info => "信息 (info)",
            Self::Debug => "调试 (debug)",
            Self::Trace => "追踪 (trace)",
        }
    }

    pub const ALL: [Self; 5] = [Self::Error, Self::Warn, Self::Info, Self::Debug, Self::Trace];
}

impl fmt::Display for LogLevel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_filter())
    }
}

pub fn default_go_freq_policy() -> String {
    "auto".to_string()
}

impl Default for Config {
    fn default() -> Self {
        Self {
            download_dir: default_download_dir().to_string_lossy().to_string(),
            auto_accept: false,
            encrypt_receive: false,
            autostart: autostart_enabled(),
            device_name: String::new(),
            auto_resend_credentials: true,
            go_freq_policy: default_go_freq_policy(),
            adv_brand: 0,
            log_level: LogLevel::Info,
            shutdown_timeout_secs: None,
        }
    }
}

impl Config {
    pub fn download_dir(&self) -> PathBuf {
        PathBuf::from(&self.download_dir)
    }

    /// 前端传给后端的优雅关闭等待上限；配置为 0/未配置时返回 None（不超时）。
    pub fn shutdown_timeout(&self) -> Option<std::time::Duration> {
        self.shutdown_timeout_secs
            .filter(|secs| *secs > 0)
            .map(std::time::Duration::from_secs)
    }
}

/// XDG 配置根目录：`XDG_CONFIG_HOME`，缺省 `~/.config`。
pub fn user_config_dir() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| ".".into())).join(".config")
        })
}

pub fn config_path() -> PathBuf {
    user_config_dir().join("mta-rs").join("config.json")
}

/// 旧版本配置目录：mta-receive（最早）与 mta-linux（上一版），按链迁移。
fn legacy_config_paths() -> [PathBuf; 2] {
    [
        user_config_dir().join("mta-linux").join("config.json"),
        user_config_dir().join("mta-receive").join("config.json"),
    ]
}

/// 把旧配置文件搬到新路径（按 mta-linux → mta-receive 顺序，第一个存在的迁移）。
fn migrate_legacy_config() {
    for old in legacy_config_paths() {
        migrate_config_between(&old, &config_path());
    }
}

/// 可测试的迁移实现：给定新旧路径，做一次性复制。
fn migrate_config_between(old: &std::path::Path, new: &std::path::Path) {
    if new.exists() || !old.exists() {
        return;
    }
    if let Some(dir) = new.parent() {
        if let Err(e) = std::fs::create_dir_all(dir) {
            eprintln!("[config] 创建配置目录 {} 失败: {e}", dir.display());
            return;
        }
    }
    match std::fs::copy(old, new) {
        Ok(_) => eprintln!(
            "[config] 配置已从 {} 迁移到 {}",
            old.display(),
            new.display()
        ),
        Err(e) => eprintln!("[config] 迁移旧配置 {} 失败: {e}", old.display()),
    }
}

pub fn load() -> Config {
    migrate_legacy_config();
    let p = config_path();
    let mut cfg: Config = std::fs::read_to_string(&p)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    cfg.autostart = autostart_enabled();

    // 旧默认是下载目录本身（~/下载 或 ~/Downloads）；迁移到 MTAShare 子目录。
    let base = default_download_base();
    let old_home = PathBuf::from(std::env::var("HOME").unwrap_or_default()).join("Downloads");
    eprintln!(
        "[config] 配置 {:?}: download_dir={} base={}",
        p,
        cfg.download_dir,
        base.display()
    );
    if let Some(new_dir) = migrated_download_dir(&cfg.download_dir, &base, &old_home) {
        cfg.download_dir = new_dir;
        if let Err(e) = save(&cfg) {
            eprintln!("[config] 写入迁移后的配置失败: {e}");
        }
    }
    cfg
}

pub fn save(cfg: &Config) -> std::io::Result<()> {
    let p = config_path();
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let s = serde_json::to_string_pretty(cfg)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    std::fs::write(p, s)
}

/// 旧默认值 → 新的 `MTAShare` 子目录；自定义路径返回 None。
fn migrated_download_dir(current: &str, base: &PathBuf, old_home: &PathBuf) -> Option<String> {
    let cur = current.trim();
    let cur = normalize(Path::new(cur));
    let base = normalize(base);
    let old = normalize(old_home);
    if cur.as_os_str().is_empty() || cur == base || cur == old {
        Some(base.join("MTAShare").to_string_lossy().to_string())
    } else {
        None
    }
}

/// 词法归一化：消掉 `.` / `..`（不解析符号链接）。
fn normalize(path: &std::path::Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// XDG 下载目录：先读 `~/.config/user-dirs.dirs` 的 XDG_DOWNLOAD_DIR，
/// 再读环境变量 XDG_DOWNLOAD_DIR，最后退回 `~/Downloads`。
pub fn default_download_base() -> PathBuf {
    if let Ok(v) = std::env::var("XDG_DOWNLOAD_DIR") {
        if !v.is_empty() {
            return PathBuf::from(v);
        }
    }
    let home = PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| ".".into()));
    let dirs_file = user_config_dir().join("user-dirs.dirs");
    if let Ok(text) = std::fs::read_to_string(dirs_file) {
        for line in text.lines() {
            if let Some(v) = line.strip_prefix("XDG_DOWNLOAD_DIR=") {
                let v = v.trim().trim_matches('"');
                let expanded = v.replace("$HOME", &home.to_string_lossy());
                if !expanded.is_empty() && expanded.starts_with('/') {
                    return PathBuf::from(expanded);
                }
            }
        }
    }
    home.join("Downloads")
}

/// 默认放到下载目录下的 MTAShare 子目录。
pub fn default_download_dir() -> PathBuf {
    default_download_base().join("MTAShare")
}

/// 目录不存在就建；失败只警告。
pub fn ensure_download_dir(cfg: &Config) {
    let dir = cfg.download_dir();
    if let Err(e) = std::fs::create_dir_all(&dir) {
        eprintln!("[config] 创建下载目录 {} 失败: {e}", dir.display());
    }
}

pub fn autostart_path() -> PathBuf {
    user_config_dir().join("autostart").join(format!("{}.desktop", APP_ID))
}

pub fn autostart_enabled() -> bool {
    autostart_path().exists()
}

pub fn set_autostart(enabled: bool) -> std::io::Result<()> {
    let p = autostart_path();
    if !enabled {
        if p.exists() {
            std::fs::remove_file(p)?;
        }
        return Ok(());
    }
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir)?;
    }
    // 清理旧 app id 的自启项：新 id 启用时不能留两个托盘。
    for legacy_id in ["io.github.mta_rs.MtaRsReceive", "io.github.mtalinux.MtaReceive"] {
        let legacy = user_config_dir().join("autostart").join(format!("{}.desktop", legacy_id));
        if legacy.exists() {
            let _ = std::fs::remove_file(&legacy);
        }
    }
    let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("mta-rs"));
    let exec = format!("\"{}\"", exe.display());
    let body = format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=MTA 互传\n\
         Comment=开机自动启动互传服务\n\
         Exec={exec}\n\
         Icon={APP_ID}\n\
         Terminal=false\n\
         NoDisplay=true\n\
         X-GNOME-Autostart-enabled=true\n",
    );
    std::fs::write(p, body)
}

#[cfg(test)]
mod tests {
    use super::{migrate_config_between, migrated_download_dir};
    use std::path::PathBuf;

    fn base() -> PathBuf {
        PathBuf::from("/home/u/下载")
    }
    fn old() -> PathBuf {
        PathBuf::from("/home/u/Downloads")
    }

    #[test]
    fn migrates_xdg_downloads_root() {
        assert_eq!(
            migrated_download_dir("/home/u/下载", &base(), &old()).as_deref(),
            Some("/home/u/下载/MTAShare")
        );
    }

    #[test]
    fn migrates_literal_downloads() {
        assert_eq!(
            migrated_download_dir("/home/u/Downloads", &base(), &old()).as_deref(),
            Some("/home/u/下载/MTAShare")
        );
    }

    #[test]
    fn migrates_empty() {
        assert_eq!(
            migrated_download_dir("  ", &base(), &old()).as_deref(),
            Some("/home/u/下载/MTAShare")
        );
    }

    #[test]
    fn keeps_custom_dir() {
        assert_eq!(migrated_download_dir("/data/share", &base(), &old()), None);
    }

    #[test]
    fn migrates_legacy_config_once() {
        let root = std::env::temp_dir().join(format!("mta-cfg-test-{}", std::process::id()));
        let old_dir = root.join("mta-receive");
        let new_dir = root.join("mta-rs");
        let old = old_dir.join("config.json");
        let new = new_dir.join("config.json");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&old_dir).unwrap();
        std::fs::write(&old, r#"{"download_dir":"/data/save","auto_accept":true}"#).unwrap();

        migrate_config_between(&old, &new);
        assert_eq!(
            std::fs::read_to_string(&new).unwrap(),
            r#"{"download_dir":"/data/save","auto_accept":true}"#
        );
        std::fs::write(&new, "KEEP").unwrap();
        migrate_config_between(&old, &new);
        assert_eq!(std::fs::read_to_string(&new).unwrap(), "KEEP");
        let _ = std::fs::remove_dir_all(&root);
    }
}
