//! 运行时资源定位：
//! - `brands.json`（品牌身份映射）：
//!   1. `$XDG_CONFIG_HOME/mta-rs/brands.json`（缺省 `~/.config/mta-rs/brands.json`）用户覆盖；
//!   2. `brands_file()`：`MTA_RS_DATA_DIR` → `/usr/share/mta-rs`（deb common 包）
//!      → 开发态相对可执行文件的源码树 `mta-rs/resources/` 兜底；
//!   **不读** `$XDG_DATA_HOME/mta-rs`（用户图标根）。
//! - GTK 图标（`icon-map.json`、品牌 PNG、托盘 ARGB）由 [`resource`] 按文件依次查
//!   用户图标根 `$XDG_DATA_HOME/mta-rs`（缺省 `~/.local/share/mta-rs`）、
//!   系统根 `/usr/share/mta-rs`、开发态源码树；用户只需放自定义文件即可覆盖；
//!   这些图标均由 deb `mta-rs-gtk` 携带，common/纯 CLI 不部署。

use std::path::PathBuf;

/// 返回 GTK 图标用户根（第一个实际存在的候选目录），都不存在时返回用户级默认路径
/// （便于安装脚本直接写入）。
pub fn data_dir() -> PathBuf {
    let mut candidates = Vec::new();
    if let Some(dir) = std::env::var_os("MTA_RS_DATA_DIR").filter(|v| !v.is_empty()) {
        candidates.push(PathBuf::from(dir));
    }
    if let Some(xdg) = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
        candidates.push(PathBuf::from(xdg).join("mta-rs"));
    } else {
        let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
        candidates.push(PathBuf::from(home).join(".local/share/mta-rs"));
    }
    for dir in &candidates {
        if dir.is_dir() {
            return dir.clone();
        }
    }
    // 资源尚未安装：返回用户级路径，让写入方有明确的落点。
    candidates
        .into_iter()
        .next()
        .unwrap_or_else(|| PathBuf::from("/usr/share/mta-rs"))
}

/// 返回品牌身份清单 `brands.json` 的候选目录列表（按优先级排序）。
fn brand_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(dir) = std::env::var_os("MTA_RS_DATA_DIR").filter(|v| !v.is_empty()) {
        dirs.push(PathBuf::from(dir));
    }
    dirs.push(PathBuf::from("/usr/share/mta-rs"));
    // 开发态兜底：相对当前可执行文件定位源码树 resources/（不把构建机绝对路径编进二进制），
    // 让未安装的构建产物（mta-rs/target/<profile>/mta-rs）从仓库直接运行时也能找到资源。
    // 候选同时覆盖 mta-rs/ 与工作区根目录下自带 resources/ 的布局。
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            dirs.push(dir.join("../../../mta-rs/resources"));
            dirs.push(dir.join("../../resources"));
        }
    }
    dirs
}

/// 品牌身份清单路径（`brands.json`）：按目录优先级返回第一个存在的文件，
/// 都不存在时返回系统根路径（错误日志的落点）。
/// 用户自定义品牌清单 `~/.config/mta-rs/brands.json` 由 `brand.rs` 优先读取；
/// 本函数**不读** `$XDG_DATA_HOME/mta-rs`（该目录专供 GTK 图标覆盖）。
pub fn brands_file() -> PathBuf {
    for dir in brand_dirs() {
        let file = dir.join("brands.json");
        if file.is_file() {
            return file;
        }
    }
    PathBuf::from("/usr/share/mta-rs/brands.json")
}

/// 返回 GTK 图标资源的候选根目录列表（按优先级排序）。
fn icon_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(dir) = std::env::var_os("MTA_RS_DATA_DIR").filter(|v| !v.is_empty()) {
        dirs.push(PathBuf::from(dir));
    }
    if let Some(xdg) = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
        dirs.push(PathBuf::from(xdg).join("mta-rs"));
    } else {
        let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
        dirs.push(PathBuf::from(home).join(".local/share/mta-rs"));
    }
    dirs.push(PathBuf::from("/usr/share/mta-rs"));
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            dirs.push(dir.join("../../../mta-rs/resources"));
            dirs.push(dir.join("../../resources"));
        }
    }
    dirs
}

/// GTK 图标资源文件路径：按候选目录逐文件查找，未命中时返回用户图标根路径
/// （便于自定义与日志定位）。
pub fn resource(rel: &str) -> PathBuf {
    for dir in icon_dirs() {
        let path = dir.join(rel);
        if path.is_file() {
            return path;
        }
    }
    data_dir().join(rel)
}
