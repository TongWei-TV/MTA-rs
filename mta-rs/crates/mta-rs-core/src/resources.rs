//! 运行时资源定位（brands.json / 品牌图标等）。
//!
//! 资源不编进二进制，装在 XDG 数据目录 `$XDG_DATA_HOME/mta-rs`
//! （缺省 `~/.local/share/mta-rs`）。deb 等系统安装会放到
//! `/usr/share/mta-rs`；两者都通过 `MTA_RS_DATA_DIR` 环境变量覆盖，
//! 便于打包、测试与自定义安装前缀。
//!
//! 查找顺序：
//! 1. `MTA_RS_DATA_DIR` 环境变量（若设置）
//! 2. `$XDG_DATA_HOME/mta-rs`（缺省 `~/.local/share/mta-rs`）
//! 3. `/usr/share/mta-rs`（系统级安装，deb）
//!
//! 这样既支持用户级 `install-user.sh` / `install-gtk.sh`，也支持系统级 deb，
//! 且用户可把自己的资源放到 `~/.local/share/mta-rs` 覆盖系统默认。

use std::path::PathBuf;

/// 返回资源根目录（第一个实际存在的候选目录），都不存在时返回用户级默认路径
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
    candidates.push(PathBuf::from("/usr/share/mta-rs"));
    // 开发态兜底：源码树里的 resources/（只在二进制里存路径字符串，不存文件内容），
    // 让未安装的构建产物从仓库直接运行时也能找到资源。
    candidates.push(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../resources"));

    for dir in &candidates {
        if dir.is_dir() {
            return dir.clone();
        }
    }
    // 资源尚未安装：返回用户级路径，让写入方有明确的落点。
    candidates
        .into_iter()
        .find(|p| !p.starts_with("/usr/share"))
        .unwrap_or_else(|| PathBuf::from("/usr/share/mta-rs"))
}

/// 资源文件路径：`data_dir().join(rel)`。
pub fn resource(rel: &str) -> PathBuf {
    data_dir().join(rel)
}
