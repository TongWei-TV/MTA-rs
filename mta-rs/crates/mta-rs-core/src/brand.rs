//! 互传联盟品牌 ID 映射（数据来源：`resources/brands.json`）。
//!
//! 主广播 ServiceData 的 16-bit UUID 结构：
//! ```text
//! 0000 XX YY - 0000 - 1000 - 8000 - 00805f9b34fb
//!        ↑  ↑
//!        │  └─ brand：厂商标识（低字节，自报）
//!        └─ flags：能力位（高字节低 2 位）
//!              bit0 = 支持 5GHz 直连
//!              bit1 = 支持 ECDH+AES/CTR 加密
//! ```
//!
//! 品牌清单与识别规则全部来自运行时 JSON：`resources/brands.json`（见 [`crate::resources`]），
//! 可被 `~/.config/mta-rs/brands.json` 覆盖。新增品牌只需改 JSON，无需改代码/重编译。
//!
//! 查找规则：先按各条目的 `ids` 精确匹配（如 31 → Redmi），未命中再按 `ranges` 段匹配。

use serde::Deserialize;
use std::sync::{Arc, OnceLock};

#[derive(Debug, Clone, Deserialize)]
struct BrandEntry {
    name: String,
    icon: String,
    #[serde(default)]
    ids: Vec<u8>,
    #[serde(default)]
    ranges: Vec<(u8, u8)>,
    #[serde(default)]
    selectable: bool,
}

#[derive(Debug, Deserialize)]
struct BrandsFile {
    brands: Vec<BrandEntry>,
}

static BRANDS: OnceLock<Arc<BrandsFile>> = OnceLock::new();

fn brands() -> &'static Arc<BrandsFile> {
    BRANDS.get_or_init(|| {
        // 1) 用户覆盖清单：~/.config/mta-rs/brands.json
        let external = crate::config::user_config_dir().join("mta-rs").join("brands.json");
        let loaded = std::fs::read_to_string(&external).ok().and_then(|s| {
            match serde_json::from_str::<BrandsFile>(&s) {
                Ok(v) if !v.brands.is_empty() => {
                    eprintln!("[brand] 使用外部品牌清单: {}", external.display());
                    Some(v)
                }
                Ok(_) => {
                    eprintln!("[brand] 外部清单为空，改用资源目录");
                    None
                }
                Err(e) => {
                    eprintln!("[brand] 外部清单解析失败({e})，改用资源目录");
                    None
                }
            }
        });
        // 2) 运行时资源清单：<数据目录>/brands.json
        let parsed = loaded.unwrap_or_else(|| {
            let res = crate::resources::resource("brands.json");
            match std::fs::read_to_string(&res) {
                Ok(s) => match serde_json::from_str::<BrandsFile>(&s) {
                    Ok(v) => v,
                    Err(e) => {
                        eprintln!("[brand] 资源 brands.json 解析失败({e})，品牌映射为空: {}", res.display());
                        BrandsFile { brands: vec![] }
                    }
                },
                Err(e) => {
                    eprintln!("[brand] 资源 brands.json 读取失败({e})，品牌映射为空: {}", res.display());
                    BrandsFile { brands: vec![] }
                }
            }
        });
        Arc::new(parsed)
    })
}

/// 按 brand ID 找到对应条目：先精确 ids，再 ranges。
fn find_brand(brand: u8) -> Option<&'static BrandEntry> {
    let bs = brands();
    // 1. 精确 ids（优先）
    if let Some(e) = bs.brands.iter().find(|e| e.ids.contains(&brand)) {
        return Some(e);
    }
    // 2. ranges 段
    bs.brands
        .iter()
        .find(|e| e.ranges.iter().any(|(lo, hi)| brand >= *lo && brand <= *hi))
}

/// 品牌 ID → 显示名（未知段返回"未知"）。
pub fn brand_name(brand: u8) -> String {
    find_brand(brand)
        .map(|e| e.name.clone())
        .unwrap_or_else(|| "未知".to_string())
}

/// 品牌 ID → 图标文件名（未知段返回 device_default.svg）。
pub fn brand_icon_file(brand: u8) -> String {
    find_brand(brand)
        .map(|e| e.icon.clone())
        .unwrap_or_else(|| "device_default.svg".to_string())
}

/// 可选品牌清单（adv_brand 交互列表 / GUI 下拉）：(写回值, 显示名)。
/// 写回值 = 条目的 ids[0]；ids 为空但 selectable 的条目回退到 ranges[0].0。
pub fn brand_choices() -> Vec<(u8, String)> {
    brands()
        .brands
        .iter()
        .filter(|e| e.selectable)
        .filter_map(|e| {
            let id = e
                .ids
                .first()
                .copied()
                .or_else(|| e.ranges.first().map(|(lo, _)| *lo))?;
            Some((id, e.name.clone()))
        })
        .collect()
}

/// 兼容旧接口：品牌 ID → 序号（按 JSON 中的声明顺序，从 0 起；未找到 None）。
pub fn brand_to_type(brand: u8) -> Option<u8> {
    let entry = find_brand(brand)?;
    brands()
        .brands
        .iter()
        .position(|e| std::ptr::eq(e, entry))
        .map(|n| n as u8)
}

/// 从完整 128-bit UUID 字符串或 16-bit 值里提取 brand（低字节）。
pub fn brand_from_uuid_str(u: &str) -> Option<u8> {
    let first = u.split('-').next()?;
    if first.len() != 8 || !first.starts_with("0000") {
        return None;
    }
    u8::from_str_radix(&first[6..8], 16).ok()
}

/// 从 16-bit UUID 提取 brand。
pub fn brand_from_u16(u: u16) -> u8 {
    (u & 0xff) as u8
}

/// 从 16-bit UUID 提取能力 flags（高字节，调用方按 bit0/bit1 解释）。
pub fn flags_from_u16(u: u16) -> u8 {
    (u >> 8) as u8
}

/// 能力位 bit0：支持 5GHz 直连。
pub const ADV_FLAG_5G: u8 = 1 << 0;
/// 能力位 bit1：支持 ECDH + AES-CTR 加密（本实现始终支持）。
pub const ADV_FLAG_CRYPT: u8 = 1 << 1;

/// 构造 16-bit ServiceData UUID：`flags << 8 | brand`。
pub const fn sd_uuid(flags: u8, brand: u8) -> u16 {
    ((flags as u16) << 8) | brand as u16
}

/// 由 5GHz / 加密能力拼出能力位（仅低两位有效）。
pub const fn adv_flags(supports_5g: bool, supports_crypto: bool) -> u8 {
    let mut flags = 0u8;
    if supports_5g {
        flags |= ADV_FLAG_5G;
    }
    if supports_crypto {
        flags |= ADV_FLAG_CRYPT;
    }
    flags
}

/// 构造完整 128-bit ServiceData UUID（蓝牙 Base UUID，含 `1000` 段）。
pub fn sd_uuid_full(flags: u8, brand: u8) -> uuid::Uuid {
    uuid::Uuid::from_u128(
        0x0000_0000_0000_1000_8000_00805f9b34fb | ((sd_uuid(flags, brand) as u128) << 96),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn brand_name_from_json() {
        assert_eq!(brand_name(50), "魅族");
        assert_eq!(brand_name(30), "小米");
        // 31 精确命中 Redmi，而不是落进小米的 30-39 段
        assert_eq!(brand_name(31), "Redmi");
        assert_eq!(brand_name(11), "realme");
        // 35 只在 ranges 内
        assert_eq!(brand_name(35), "小米");
        assert_eq!(brand_name(65), "未知");
    }

    #[test]
    fn brand_icon_from_json() {
        assert_eq!(brand_icon_file(30), "device_xiaomi.svg");
        assert_eq!(brand_icon_file(31), "device_redmi.svg");
        assert_eq!(brand_icon_file(0), "device_default.svg");
    }

    #[test]
    fn brand_choices_are_selectable_with_write_ids() {
        let choices = brand_choices();
        assert!(choices.contains(&(30, "小米".to_string())));
        assert!(choices.contains(&(31, "Redmi".to_string())));
        assert!(choices.contains(&(11, "realme".to_string())));
        assert!(!choices.iter().any(|(id, _)| *id == 80)); // 未知品牌1 不可选
    }

    #[test]
    fn sd_uuid_encodes_flags_and_brand() {
        assert_eq!(sd_uuid(0x01, 50), 0x0132); // 魅族17
        assert_eq!(sd_uuid(0x03, 50), 0x0332); // 魅族21
        assert_eq!(flags_from_u16(0x1b1e), 0x1b);
        assert_eq!(brand_from_u16(0x1b1e), 0x1e);
        assert_eq!(
            brand_from_uuid_str("00001b1e-0000-1000-8000-00805f9b34fb"),
            Some(0x1e)
        );
    }
}
