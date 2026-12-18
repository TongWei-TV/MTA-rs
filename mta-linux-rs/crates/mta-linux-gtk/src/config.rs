//! 用户配置：`~/.config/mta-linux/config.json`（旧目录 `mta-receive` 自动迁移）。

use std::fmt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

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
    /// 网卡不支持 P2P 时，是否允许用普通 AP 近似冒充 Wi-Fi Direct GO。
    ///
    /// 默认关闭：关闭时发送面板会拦截并说明原因；开启后才继续扫描并用热点 AP 发送。
    /// 网卡支持 P2P 时始终优先使用标准 P2P，与这个开关无关。
    pub ap_p2p_emulation: bool,
    /// 发送时本机主广播 ServiceData 的品牌 ID（低字节）。
    /// 默认 0 = 未知品牌，不冒用任何真机厂商；可在设置里改成映射表内的品牌。
    pub adv_brand: u8,
    /// 后台日志级别。默认 info；可切到 debug 抓细节或 warn 降噪。
    #[serde(default)]
    pub log_level: LogLevel,
}

/// 后台日志级别，持久化到配置并在设置窗口里切换。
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
    /// 返回 tracing `EnvFilter` directive。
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

impl Default for Config {
    fn default() -> Self {
        Self {
            download_dir: default_download_dir().to_string_lossy().to_string(),
            auto_accept: false,
            encrypt_receive: false,
            autostart: autostart_enabled(),
            device_name: String::new(),
            ap_p2p_emulation: false,
            adv_brand: 0,
            log_level: LogLevel::Info,
        }
    }
}

impl Config {
    pub fn download_dir(&self) -> PathBuf {
        PathBuf::from(&self.download_dir)
    }
}

pub fn config_path() -> PathBuf {
    glib::user_config_dir().join("mta-linux").join("config.json")
}

/// 旧版本（mta-receive）的配置目录：升级时迁移一次。
fn legacy_config_path() -> PathBuf {
    glib::user_config_dir().join("mta-receive").join("config.json")
}

/// 把旧配置文件搬到新路径；新路径已存在或旧文件不存在时不动。
fn migrate_legacy_config() {
    migrate_config_between(&legacy_config_path(), &config_path());
}

/// 可测试的迁移实现：给定新旧路径，做一次性复制。
fn migrate_config_between(old: &std::path::Path, new: &std::path::Path) {
    if new.exists() || !old.exists() {
        return;
    }
    if let Some(dir) = new.parent() {
        if let Err(e) = std::fs::create_dir_all(dir) {
            tracing::warn!("创建配置目录 {} 失败: {e}", dir.display());
            return;
        }
    }
    match std::fs::copy(old, new) {
        Ok(_) => tracing::info!("配置已从 {} 迁移到 {}", old.display(), new.display()),
        Err(e) => tracing::warn!("迁移旧配置 {} 失败: {e}", old.display()),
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
    tracing::debug!(
        "配置 {:?}: download_dir={} base={}",
        p,
        cfg.download_dir,
        base.display()
    );
    if let Some(new_dir) = migrated_download_dir(&cfg.download_dir, &base, &old_home) {
        cfg.download_dir = new_dir;
        if let Err(e) = save(&cfg) {
            tracing::warn!("写入迁移后的配置失败: {e}");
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

/// XDG 下载目录（本机是 ~/下载）；没有则退回 ~/Downloads。
pub fn default_download_base() -> PathBuf {
    glib::user_special_dir(glib::UserDirectory::Downloads).unwrap_or_else(|| {
        PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| ".".into())).join("Downloads")
    })
}

/// 默认放到下载目录下的 MTAShare 子目录。
pub fn default_download_dir() -> PathBuf {
    default_download_base().join("MTAShare")
}

/// 目录不存在就建；失败只警告。
pub fn ensure_download_dir(cfg: &Config) {
    let dir = cfg.download_dir();
    if let Err(e) = std::fs::create_dir_all(&dir) {
        tracing::warn!("创建下载目录 {} 失败: {e}", dir.display());
    }
}

pub fn autostart_path() -> PathBuf {
    glib::user_config_dir().join("autostart").join(format!("{}.desktop", crate::APP_ID))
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
    let legacy = glib::user_config_dir()
        .join("autostart")
        .join("io.github.mtalinux.MtaReceive.desktop");
    if legacy.exists() {
        let _ = std::fs::remove_file(&legacy);
    }
    let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("mta-linux"));
    let exec = format!("\"{}\"", exe.display());
    let body = format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=MTA 互传\n\
         Comment=开机自动启动互传服务（托盘）\n\
         Exec={exec}\n\
         Icon={}\n\
         Terminal=false\n\
         NoDisplay=true\n\
         X-GNOME-Autostart-enabled=true\n",
        crate::APP_ID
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
        let new_dir = root.join("mta-linux");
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
        // 目标已存在时不覆盖
        std::fs::write(&new, "KEEP").unwrap();
        migrate_config_between(&old, &new);
        assert_eq!(std::fs::read_to_string(&new).unwrap(), "KEEP");
        let _ = std::fs::remove_dir_all(&root);
    }
}
