//! GTK 品牌图标映射（数据来源：`icons/brands/icon-map.json`）。
//!
//! 品牌身份/显示名由 `mta-rs-core` 从 `brands.json` 解析；
//! 本模块只把显示名映射到 PNG 文件名，再交给发送面板按资源根加载。

use serde::Deserialize;
use std::sync::OnceLock;

#[derive(Debug, Deserialize)]
struct IconMap {
    #[serde(default = "default_icon")]
    default: String,
    #[serde(default)]
    icons: std::collections::HashMap<String, String>,
}

static ICON_MAP: OnceLock<IconMap> = OnceLock::new();

fn default_icon() -> String {
    "device_default.png".to_string()
}

fn icon_map() -> &'static IconMap {
    ICON_MAP.get_or_init(|| {
        let path = mta_rs_core::resources::resource("icons/brands/icon-map.json");
        match std::fs::read_to_string(&path) {
            Ok(s) => match serde_json::from_str::<IconMap>(&s) {
                Ok(v) => v,
                Err(e) => {
                    eprintln!("[brand-icons] 图标映射解析失败({e})，使用默认图标: {}", path.display());
                    IconMap { default: default_icon(), icons: Default::default() }
                }
            },
            Err(e) => {
                eprintln!("[brand-icons] 图标映射读取失败({e})，使用默认图标: {}", path.display());
                IconMap { default: default_icon(), icons: Default::default() }
            }
        }
    })
}

/// 品牌 ID → 图标 PNG 文件名（未知品牌或映射缺失返回 default）。
pub fn brand_icon_file(brand: Option<u8>) -> String {
    let name = match brand {
        Some(b) => mta_rs_core::brand::brand_name(b),
        None => return icon_map().default.clone(),
    };
    icon_map()
        .icons
        .get(&name)
        .cloned()
        .unwrap_or_else(|| icon_map().default.clone())
}
