//! MTA 协议常量（与 mtapy 上游一致，真机实测校准）

use uuid::Uuid;

/// 广播主服务 UUID：手机据此识别 MTA 设备
pub const ADV_SERVICE_UUID: Uuid = Uuid::from_u128(0x00003331_0000_1000_8000_008123456789);

/// GATT 服务 UUID
pub const SERVICE_UUID: Uuid = Uuid::from_u128(0x00009955_0000_1000_8000_00805f9b34fb);

/// CHAR_STATUS：手机读取，返回 DeviceInfo JSON
pub const CHAR_STATUS_UUID: Uuid = Uuid::from_u128(0x00009954_0000_1000_8000_00805f9b34fb);

/// CHAR_P2P：手机写入 P2pInfo JSON
pub const CHAR_P2P_UUID: Uuid = Uuid::from_u128(0x00009953_0000_1000_8000_00805f9b34fb);

/// 主广播里的 6 字节设备标识（真机实测为 ASCII hex，如 "137898"）
pub const SD_MAIN_UUID: Uuid = Uuid::from_u128(0x00000132_0000_1000_8000_00805f9b34fb);

/// 扫描响应里的 27 字节数据（10B 前缀 + 15B 名称 + 2B 标志）
pub const SD_SCAN_UUID: Uuid = Uuid::from_u128(0x00000100_0000_1000_8000_00805f9b34fb);

/// 默认的 `MTA-<发行版>` 名称，用于 AP SSID、CLI 和探针。
///
/// GUI 的 BLE 广播名/发送方名称来自设置里的「设备名称」，
/// 留空时才回退到 [`system_device_name`]，不再固定用这个值。
/// 从 `/etc/os-release` 的 `ID` 推导，例如 Debian → `MTA-Debian`。
/// 可用 `MTA_DEVICE_NAME` 环境变量覆盖（调试/测试用）。
pub fn device_name() -> &'static str {
    static NAME: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    NAME.get_or_init(|| {
        if let Ok(v) = std::env::var("MTA_DEVICE_NAME") {
            let v = v.trim();
            if !v.is_empty() {
                return truncate_utf8(&format!("MTA-{}", v.trim_start_matches("MTA-")), 15);
            }
        }
        truncate_utf8(&format!("MTA-{}", os_display_name()), 15)
    })
    .as_str()
}

/// 系统里设置的设备名：优先 GNOME/`hostnamectl --pretty` 的
/// `/etc/machine-info` `PRETTY_HOSTNAME`，其次 `/etc/hostname`。
pub fn system_device_name() -> String {
    std::fs::read_to_string("/etc/machine-info")
        .ok()
        .and_then(|text| {
            text.lines().find_map(|line| {
                line.strip_prefix("PRETTY_HOSTNAME=")
                    .map(|v| v.trim().trim_matches('"').trim_matches('\'').to_string())
            })
        })
        .filter(|s| !s.is_empty())
        .or_else(|| {
            std::fs::read_to_string("/etc/hostname")
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        })
        .or_else(|| {
            std::env::var("HOSTNAME")
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_else(|| "MTA-PC".to_string())
}

/// 从 `/etc/os-release` 的 `ID` 得到适合显示的名字。
fn os_display_name() -> String {
    let id = std::fs::read_to_string("/etc/os-release")
        .ok()
        .and_then(|text| {
            text.lines().find_map(|line| {
                line.strip_prefix("ID=")
                    .map(|v| v.trim().trim_matches('"').trim_matches('\'').to_string())
            })
        })
        .filter(|v| !v.is_empty());
    match id.as_deref() {
        Some("debian") => "Debian".into(),
        Some("ubuntu") => "Ubuntu".into(),
        Some("linuxmint") => "Mint".into(),
        Some("fedora") => "Fedora".into(),
        Some("arch") => "Arch".into(),
        Some("manjaro") => "Manjaro".into(),
        Some("opensuse") | Some("opensuse-tumbleweed") | Some("opensuse-leap") => {
            "openSUSE".into()
        }
        Some("rhel") => "RHEL".into(),
        Some("centos") => "CentOS".into(),
        Some("kali") => "Kali".into(),
        Some("raspbian") => "Raspbian".into(),
        Some("nixos") => "NixOS".into(),
        Some(other) => capitalize_ascii(other),
        None => "Linux".into(),
    }
}

fn capitalize_ascii(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => "Linux".into(),
    }
}

/// BLE 广播名上限 15 字节，按 UTF-8 边界截断。
pub fn truncate_device_name(name: &str) -> String {
    truncate_utf8(name, 15)
}

/// 按 UTF-8 字符边界截断，避免 BLE 15 字节名称被截成半个汉字。
fn truncate_utf8(s: &str, max_bytes: usize) -> String {
    let mut end = 0;
    for (i, ch) in s.char_indices() {
        if i + ch.len_utf8() > max_bytes {
            break;
        }
        end = i + ch.len_utf8();
    }
    s[..end].to_string()
}

// ---- 广播 profile（抓包复刻，用于 A/B 测试品牌识别）----
//
// 真机抓包发现：各家互传虽然共用主服务 UUID `00003331`，但 service data 的
// UUID 和载荷格式不同，而且真机把三段 UUID 都放进 ServiceUUIDs 列表。
// 这几组 profile 逐一复刻抓到的格式，用环境变量 `MTA_ADV_PROFILE` 切换，
// 便于观察手机列表里品牌 logo / 名称的变化。
//
// 默认 `fixed`：主广播 ServiceData UUID 完全按实证结构固定构造
// `0000 (flags)(brand) - 0000-1000-8000-00805f9b34fb`，
// 不再从本机 MAC 派生。品牌位来自设置（默认 0x00 未知），能力位由本机
// 网卡/驱动探测得出（5GHz/加密），首次启动记录、后续比对变化自动更新；
// `MTA_ADV_FLAGS` 可显式覆盖（默认 0x02 = 仅加密、不声明 5G）。
//
// 扫描响应 27B 布局按格式分两种：
//   魅族格式：10B ASCII hex 前缀 + 15B 名称(UTF-8 补零) + 2B 标志
//   小米格式：8B 零 + 2B 魔数 + 15B 名称(UTF-8 补零) + 2B 标志
// 主广播 6B：魅族格式是 ASCII hex 设备标识；小米格式是 2B 魔数 + 4B 零。

/// 广播 profile：一组抓包复刻的 UUID + service data 生成规则。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdvProfile {
    /// 默认：主广播 UUID 按 `flags + brand` 固定构造（见 [`effective_sd_uuids`]）。
    Fixed,
    /// 魅族 17（抓包复刻，A/B 用）
    Meizu17,
    /// 魅族 21（抓包复刻，A/B 用）
    Meizu21,
    /// 小米 5 / catshare（抓包复刻，A/B 用）
    Xiaomi5,
    /// 红米 Note 11 Pro+ 的 app 通道（抓包复刻，A/B 用）
    RedmiNote11,
    /// 通用/无厂商：保留魅族 UUID 族（验证过可发现、可显示名称），
    /// 但用中性魔数，目标是让接收方 app 的映射表查不到 → 显示"未识别的设备"。
    Generic,
}

/// 扫描响应的布局类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanLayout {
    /// 10B hex 前缀 + 15B 名称 + 2B 标志（魅族）。
    Meizu,
    /// 8B 零 + 2B 魔数 + 15B 名称 + 2B 标志（小米/catshare）。
    Xiaomi,
}

impl AdvProfile {
    /// 从环境变量 `MTA_ADV_PROFILE` 解析；未知值回退到默认 `fixed` 并给出提示。
    pub fn from_env_or_default() -> (Self, Option<String>) {
        match std::env::var("MTA_ADV_PROFILE") {
            Ok(v) => match Self::parse(&v) {
                Some(p) => (p, None),
                None => (Self::Fixed, Some(v)),
            },
            Err(_) => (Self::Fixed, None),
        }
    }

    /// 解析 profile 名字（大小写不敏感，`default` = 默认 fixed）。
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "default" | "fixed" | "brand" | "品牌" => Some(Self::Fixed),
            // 兼容旧配置：derived 已废弃，映射到 fixed。
            "derived" | "mac" | "派生" => Some(Self::Fixed),
            "meizu17" | "魅族17" => Some(Self::Meizu17),
            "meizu21" | "魅族21" => Some(Self::Meizu21),
            "xiaomi5" | "小米5" | "catshare" => Some(Self::Xiaomi5),
            "redmi" | "redmi11" | "redminote11" | "红米" => Some(Self::RedmiNote11),
            "generic" | "unknown" | "linux" | "debian" | "通用" | "未识别" => Some(Self::Generic),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Fixed => "fixed (按 flags+brand 构造, default)",
            Self::Meizu17 => "meizu17",
            Self::Meizu21 => "meizu21",
            Self::Xiaomi5 => "xiaomi5 (catshare)",
            Self::RedmiNote11 => "redmi-note11 (app)",
            Self::Generic => "generic (无厂商魔数)",
        }
    }

    /// 主广播 ServiceUUIDs 列表。
    ///
    /// 只放主服务 `00003331` 一个：128-bit UUID 占 18 字节，
    /// 加上 6B ServiceData（10 字节）= 28 字节，刚好在 31 字节上限内。
    /// 若把 service data 的两段 16-bit UUID 也放进去（+6 字节）会到 34 字节，
    /// BlueZ 会直接拒绝注册（`Failed to register advertisement`）。
    /// 真机抓包里看到的三段 UUID 是**扫描响应**里的，不是主广播。
    pub fn service_uuids(self) -> Vec<String> {
        vec![effective_service_uuid().to_string()]
    }

    /// ServiceData 的两段 UUID（静态厂商值；fixed 见 effective_sd_uuids）。
    pub fn sd_uuids(self) -> (u32, u32) {
        match self {
            // fixed 的实际值由 effective_sd_uuids 按 flags+brand 构造；
            // 这里给中性占位，仅用于未走 effective 的旧路径。
            Self::Fixed => (0x0000, 0x0100),
            Self::Meizu17 => (0x0132, 0x0100),
            Self::Meizu21 => (0x0332, 0x0100),
            Self::Xiaomi5 => (0x01ff, 0xffff),
            Self::RedmiNote11 => (0x1b1e, 0xffff),
            // 中性 UUID：不在任何已知厂商抓包里，期望 app 映射表查不到 → 未识别。
            Self::Generic => (0x4242, 0x4200),
        }
    }

    /// 实际使用的 ServiceData UUID。
    ///
    /// - fixed（默认）：主广播 UUID 按实证结构 `0000 (flags)(brand) - ...` 固定构造，
    ///   brand 来自 `MTA_ADV_BRAND`（设置里的品牌，默认 0x00 未知），
    ///   flags 来自本机能力探测（见 [`adv_flags`]）：
    ///   默认 0x02（支持加密、不声明 5G），`MTA_ADV_FLAGS` 可覆盖。
    ///   不再从本机 MAC 派生。
    /// - generic：静态中性值，可用 `MTA_ADV_MAIN_UUID`/`MTA_ADV_SCAN_UUID` 覆盖。
    /// - 其余抓包复刻 profile：沿用抓包值，仅用于 A/B 实验。
    pub fn effective_sd_uuids(self, _local_addr: &str) -> (Uuid, Uuid) {
        const BASE: u128 = 0x0000_0000_0000_1000_8000_00805f9b34fb;

        // fixed：完全按 flags + brand 构造。
        if matches!(self, Self::Fixed) {
            let brand = parse_u8_env("MTA_ADV_BRAND").unwrap_or(0x00);
            let flags = adv_flags();
            let m = crate::brand::sd_uuid(flags, brand);
            // 扫描响应用魅族格式的名字帧 UUID（0x0100，与实证一致）。
            let s = parse_u16_env("MTA_ADV_SCAN_UUID").unwrap_or(0x0100);
            info_or_eprintln(&format!(
                "[ADV] fixed 主广播 UUID = 0x{m:04x}（flags=0x{flags:02x}, brand=0x{brand:02x} {}）",
                crate::brand::brand_name(brand)
            ));
            return (
                Uuid::from_u128(BASE | ((m as u128) << 96)),
                Uuid::from_u128(BASE | ((s as u128) << 96)),
            );
        }

        let (m, s) = if matches!(self, Self::Generic) {
            (
                parse_u16_env("MTA_ADV_MAIN_UUID").unwrap_or(self.sd_uuids().0),
                parse_u16_env("MTA_ADV_SCAN_UUID").unwrap_or(self.sd_uuids().1),
            )
        } else {
            self.sd_uuids()
        };

        (
            Uuid::from_u128(BASE | ((m as u128) << 96)),
            Uuid::from_u128(BASE | ((s as u128) << 96)),
        )
    }

    pub fn scan_layout(self) -> ScanLayout {
        match self {
            Self::Fixed | Self::Meizu17 | Self::Meizu21 | Self::Generic => ScanLayout::Meizu,
            Self::Xiaomi5 | Self::RedmiNote11 => ScanLayout::Xiaomi,
        }
    }

    /// 扫描响应的前缀/魔数（未补零前）。
    pub fn magic(self) -> &'static str {
        match self {
            Self::Meizu17 => "2ec757c4ed",
            Self::Meizu21 => "bf61114b71",
            Self::Xiaomi5 => "2d3b",
            Self::RedmiNote11 => "2920",
            // 中性魔数：不是任何已知厂商的抓包值，期望接收方 app 映射表查不到。
            // 10 个 ASCII hex 字符（魅族前缀长度），用 "deadbeef" 这种明显非厂商值。
            Self::Fixed => "deadbeef00",
            Self::Generic => "deadbeef00",
        }
    }

    /// 是否允许用环境变量 `MTA_ADV_MAGIC` 覆盖魔数（A/B 实验用）。
    pub fn magic_overridable(self) -> bool {
        matches!(self, Self::Fixed | Self::Generic)
    }
}

/// 返回实际使用的魔数：generic profile 允许 `MTA_ADV_MAGIC` 覆盖。
/// 覆盖值会被截断/补齐到该 profile 期望的 hex 长度（魅族 10 字节 ASCII = 20 hex 字符）。
pub fn effective_magic(profile: AdvProfile) -> String {
    let default = profile.magic();
    if !profile.magic_overridable() {
        return default.to_string();
    }
    match std::env::var("MTA_ADV_MAGIC") {
        Ok(v) if !v.is_empty() => {
            let expected = default.len();
            let mut s: String = v.chars().filter(|c| c.is_ascii_hexdigit()).collect();
            if s.len() < expected {
                while s.len() < expected {
                    s.push('0');
                }
            } else {
                s.truncate(expected);
            }
            info_or_eprintln(&format!("[ADV] MTA_ADV_MAGIC 覆盖魔数 = {s}"));
            s
        }
        _ => default.to_string(),
    }
}

/// 实际使用的广播主服务 UUID。
///
/// 默认 `00003331-0000-1000-8000-008123456789`（互传联盟，抓包确认）。
/// 可用 `MTA_ADV_SERVICE_UUID` 覆盖，支持两种写法：
/// - 16-bit hex（如 `0x1234` 或 `1234`）→ 拼到 Bluetooth 基 UUID；
/// - 完整 128-bit UUID 字符串。
/// 警告：改掉后手机可能不再把本机列为互传设备、也不显示 `MTA-Debian`。
pub fn effective_service_uuid() -> Uuid {
    match std::env::var("MTA_ADV_SERVICE_UUID") {
        Ok(v) if !v.is_empty() => {
            let s = v.trim();
            let parsed = if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
                if hex.len() <= 4 {
                    u32::from_str_radix(hex, 16).ok().map(|n| {
                        Uuid::from_u128(0x0000_0000_0000_1000_8000_00805f9b34fb | ((n as u128) << 96))
                    })
                } else {
                    None
                }
            } else {
                Uuid::parse_str(s).ok()
            };
            match parsed {
                Some(u) => {
                    eprintln!("[ADV] MTA_ADV_SERVICE_UUID 覆盖主服务 UUID = {u}");
                    u
                }
                None => {
                    eprintln!("[ADV] MTA_ADV_SERVICE_UUID={s:?} 解析失败，使用默认");
                    ADV_SERVICE_UUID
                }
            }
        }
        _ => ADV_SERVICE_UUID,
    }
}

/// 从环境变量解析一个 16-bit UUID（4~6 位 hex，支持 0x 前缀）。
fn parse_u16_env(name: &str) -> Option<u32> {
    let v = std::env::var(name).ok()?;
    let s = v.trim().trim_start_matches("0x").trim_start_matches("0X");
    if s.is_empty() {
        return None;
    }
    match u32::from_str_radix(s, 16) {
        Ok(n) if n <= 0xffff => {
            eprintln!("[ADV] {name} 覆盖 UUID = 0x{n:04x}");
            Some(n)
        }
        _ => None,
    }
}

/// 从环境变量解析一个 8-bit 值（品牌位 / 能力位，2 位 hex，支持 0x 前缀）。
fn parse_u8_env(name: &str) -> Option<u8> {
    let v = std::env::var(name).ok()?;
    let s = v.trim().trim_start_matches("0x").trim_start_matches("0X");
    if s.is_empty() {
        return None;
    }
    u8::from_str_radix(s, 16).ok()
}

/// 检测到的能力位缓存。
///
/// 应用启动时由 `mtapy-io::capability` 探测本机网卡/驱动后写入。
/// 未探测时回退到保守默认 `0x02`（仅支持加密，不声明 5GHz）。
/// `MTA_ADV_FLAGS` 环境变量始终优先（调试/A-B 实验用）。
static DETECTED_ADV_FLAGS: std::sync::OnceLock<u8> = std::sync::OnceLock::new();

/// 主广播能力位：显式环境变量 > 检测结果 > 保守默认 0x02。
pub fn adv_flags() -> u8 {
    if let Some(f) = parse_u8_env("MTA_ADV_FLAGS") {
        return f;
    }
    *DETECTED_ADV_FLAGS.get_or_init(|| crate::brand::ADV_FLAG_CRYPT)
}

/// 由能力检测模块写入检测结果（首次写入生效）。
pub fn set_detected_adv_flags(flags: u8) {
    let _ = DETECTED_ADV_FLAGS.set(flags);
}

fn info_or_eprintln(msg: &str) {
    // mtapy-core 不依赖 tracing，用 eprintln 保证提示可见
    eprintln!("{msg}");
}

/// 协议版本
pub const PROTOCOL_VERSION: u32 = 1;
/// 版本协商 ACK 中的线程数上限
pub const THREAD_LIMIT: u8 = 5;

/// 状态码
pub const STATUS_OK: u8 = 1;
pub const STATUS_ERROR: u8 = 2;
pub const STATUS_USER_REFUSE: u8 = 3;

#[cfg(test)]
mod name_tests {
    use super::*;

    #[test]
    fn device_name_has_mta_prefix_and_fits_ble() {
        let name = device_name();
        assert!(name.starts_with("MTA-"), "name={name}");
        assert!(name.len() <= 15, "BLE 名称上限 15 字节，实际 {name}");
    }

    #[test]
    fn system_device_name_is_not_empty() {
        assert!(!system_device_name().trim().is_empty());
    }

    #[test]
    fn truncate_keeps_utf8_boundary() {
        assert_eq!(truncate_utf8("MTA-中文名称", 8), "MTA-中");
        assert_eq!(truncate_utf8("abc", 10), "abc");
    }
}
