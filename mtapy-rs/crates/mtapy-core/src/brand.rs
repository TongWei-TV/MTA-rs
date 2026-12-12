//! 互传联盟品牌 ID 映射（来自魅族互传 6.1.14 APK 逆向实证 + CatShare 交叉验证）。
//!
//! 主广播 ServiceData 的 16-bit UUID 结构：
//! ```text
//! 0000 XX YY - 0000 - 1000 - 8000 - 00805f9b34fb
//!        ↑  ↑
//!        │  └─ brand：厂商标识（低字节，自报）
//!        └─ flags：能力位（高字节低 2 位）
//!              bit0 = 支持 5GHz 直连
//!              bit1 = 支持 ECDH+AES/CTR 加密
//!              其余高位忽略（如 0x1B1E 的 0x18 无意义）
//! ```
//! 128-bit UUID 里的 `1000` 是蓝牙 Base UUID 固定段（16-bit UUID 扩展），
//! 与协议版本无关；v1 体现在服务 `3331` / GATT `9955`。
//!
//! 依据：docs/互传联盟品牌 ID 映射表（含魅族 APK 逆向实证）.md

/// 品牌 ID → 设备类型码（对齐魅族 `i3.f.b()` / CatShare）。
/// 返回 `None` 表示未命中任何已知段（显示"未知"）。
pub fn brand_to_type(brand: u8) -> Option<u8> {
    let b = brand as u16;
    match b {
        10..=19 => Some(if b == 11 { 6 } else { 3 }), // 11=realme，其余 OPPO
        20..=29 => Some(2),                           // vivo
        30..=39 => Some(if b == 31 { 7 } else { 1 }), // 31=Redmi，其余 Xiaomi
        41..=45 => Some(4),                           // OnePlus
        50..=59 => Some(0),                           // Meizu
        70..=75 => Some(8),                           // Samsung
        80..=89 => Some(10),                          // 未知归属，默认图标
        100..=109 => Some(11),                        // 未配图标
        110..=119 => Some(9),                         // 未配图标
        _ => None,
    }
}

/// 设备类型码 → 显示用品牌名（仅图标资源里存在的 9 个 + 默认）。
pub fn type_name(t: u8) -> &'static str {
    match t {
        0 => "魅族",
        1 => "小米",
        2 => "vivo",
        3 => "OPPO",
        4 => "一加",
        5 => "黑鲨",
        6 => "realme",
        7 => "Redmi",
        8 => "三星",
        _ => "未知",
    }
}

/// 品牌 ID → 显示名（未知段返回 "未知"）。
pub fn brand_name(brand: u8) -> &'static str {
    match brand_to_type(brand) {
        Some(t) => type_name(t),
        None => "未知",
    }
}

/// 品牌 ID → 图标文件名（对应 `data/icons/brands/device_*.png`）。
pub fn brand_icon_file(brand: u8) -> &'static str {
    match brand_to_type(brand) {
        Some(t) => match t {
            0 => "device_meizu.png",
            1 => "device_xiaomi.png",
            2 => "device_vivo.png",
            3 => "device_oppo.png",
            4 => "device_oneplus.png",
            5 => "device_heisai.png",
            6 => "device_realme.png",
            7 => "device_redmi.png",
            8 => "device_samsung.png",
            _ => "device_default.png",
        },
        None => "device_default.png",
    }
}

/// 从完整 128-bit UUID 字符串或 16-bit 值里提取 brand（低字节）。
/// 返回 `None` 表示不是可解析的 `0000XXXX-...` 格式。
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

/// 能力位 bit0：支持 5GHz 直连（蓝牙 ServiceData UUID 高字节）。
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

/// 选项列表：设置页品牌下拉用。
pub const BRAND_CHOICES: &[(u8, &str)] = &[
    (0x00, "未知品牌（00，默认）"),
    (0x32, "魅族（50）"),
    (0x1e, "小米（30）"),
    (0x1f, "Redmi（31）"),
    (0x0a, "OPPO（10）"),
    (0x0b, "realme（11）"),
    (0x14, "vivo（20）"),
    (0x29, "一加（41）"),
    (0x46, "三星（70）"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn brand_mapping_matches_meizu_apk() {
        assert_eq!(brand_to_type(50), Some(0)); // 魅族
        assert_eq!(brand_to_type(30), Some(1)); // 小米
        assert_eq!(brand_to_type(31), Some(7)); // Redmi 特判
        assert_eq!(brand_to_type(11), Some(6)); // realme 特判
        assert_eq!(brand_to_type(10), Some(3)); // OPPO
        assert_eq!(brand_to_type(65), None);    // 未分配段
        assert_eq!(brand_to_type(0), None);     // 未知
    }

    #[test]
    fn sd_uuid_encodes_flags_and_brand() {
        assert_eq!(sd_uuid(0x01, 50), 0x0132); // 魅族17: 5G + 魅族
        assert_eq!(sd_uuid(0x03, 50), 0x0332); // 魅族21: 5G+加密 + 魅族
        assert_eq!(sd_uuid(0x01, 0), 0x0100);  // 未知品牌
        assert_eq!(flags_from_u16(0x1b1e), 0x1b);
        assert_eq!(brand_from_u16(0x1b1e), 0x1e);
        assert_eq!(brand_from_uuid_str("00001b1e-0000-1000-8000-00805f9b34fb"), Some(0x1e));
        assert_eq!(brand_icon_file(30), "device_xiaomi.png");
        assert_eq!(brand_icon_file(0), "device_default.png");
    }
}
