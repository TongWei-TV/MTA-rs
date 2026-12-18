//! 本机设备 ID：对齐魅族互传 APK 逆向实证的规则。
//!
//! # 规则（来自 `设备id生成方法.md`，i3/c.smali 的 `a()`）
//!
//! ```java
//! public static UUID a() {
//!     if (e == null) {          // e 是静态字段
//!         e = UUID.randomUUID();   // 第一次调用才生成
//!     }
//!     return e;
//! }
//! ```
//!
//! - 设备标识就是一个 **UUID v4**，进程内静态缓存（首次调用生成）；
//! - **不持久化**：无 SharedPreferences / 文件 / android_id 读写；
//! - App 进程被杀、下次启动 → 全新 UUID。
//!
//! # 按同一规则切分出的两段广播数据
//!
//! - 主广播 6B 品牌帧 = `uuidHex[0..6)` 的 ASCII；
//! - 名字帧 27B 的 `[0:10]` = `arraycopy(uuidHex, 6, buf, 0, 10)`，
//!   即 `uuidHex[6..16)` 的 ASCII；
//! - 两段首尾相接，拼成完整 UUID 前 16 位 hex。
//!
//! # 本实现的 id 生命周期（与真机的刻意偏差）
//!
//! 真机 App 常驻，id 在「进程存活期」内恒定。桌面端 App 每次都是新进程，
//! 若严格照搬，**每次启动 App 都会换一个手机没见过的 id**，而手机对陌生 id
//! 首次可能零响应（见 §4.3 的 A/B 实证）。因此这里把 id 的作用域从
//! 「App 进程」放宽到「本次开机」：
//!
//! - id = `SHA1(machine-id + ":" + boot_id)` 前 16 字节，并改写为合法的 UUID v4 位；
//! - 同一开机内 App 反复重启 → id 不变；**电脑重启后自动换新**；
//! - 取值来源：`/etc/machine-id`（或 `/var/lib/dbus/machine-id`）+
//!   `/proc/sys/kernel/random/boot_id`（内核每次开机新生成，普通用户可读）；
//! - 两者不可读时回退到 `Uuid::new_v4()`（等价 `UUID.randomUUID()`，进程级）。
//!
//! 仍用 `OnceLock` 保证进程内静态；`MTA_FORCE_DEVICE_ID` 优先级最高（调试用）。

use std::sync::OnceLock;

use uuid::Uuid;

/// 进程内静态设备 UUID，首次访问时生成（对齐 `i3.c.a()`）。
static DEVICE_UUID: OnceLock<Uuid> = OnceLock::new();

/// 由 `machine-id` + `boot_id` 派生 UUID：同一开机内恒定，重启换新。
///
/// 用 SHA1 取前 16 字节，并把 version/variant 位改写成 UUID v4 的合法形态，
/// 使 `P2pInfo.id` 与真机捕获样本一样「看起来是 v4」。
fn uuid_from_boot_scope(machine_id: &str, boot_id: &str) -> Uuid {
    use sha1::{Digest, Sha1};
    let mut h = Sha1::new();
    h.update(machine_id.trim().as_bytes());
    h.update(b":");
    h.update(boot_id.trim().as_bytes());
    let digest = h.finalize();
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    bytes[6] = (bytes[6] & 0x0f) | 0x40; // version 4
    bytes[8] = (bytes[8] & 0x3f) | 0x80; // RFC 4122 variant
    Uuid::from_bytes(bytes)
}

/// 读取本机 `machine-id` + 内核 `boot_id`，派生「开机作用域」UUid。
fn boot_scoped_uuid() -> Option<(Uuid, String)> {
    let machine = std::fs::read_to_string("/etc/machine-id")
        .or_else(|_| std::fs::read_to_string("/var/lib/dbus/machine-id"))
        .ok()?;
    let boot = std::fs::read_to_string("/proc/sys/kernel/random/boot_id").ok()?;
    let machine = machine.trim();
    let boot = boot.trim();
    if machine.is_empty() || boot.is_empty() {
        return None;
    }
    Some((uuid_from_boot_scope(machine, boot), boot.to_string()))
}

fn parse_hex_uuid(hex: &str) -> Option<Uuid> {
    let hex: String = hex
        .chars()
        .filter(|c| c.is_ascii_hexdigit())
        .collect::<String>()
        .to_ascii_lowercase();
    if hex.len() < 16 {
        return None;
    }
    Uuid::parse_str(&format!("{}{}", &hex[..16], "0".repeat(16))).ok()
}

fn device_uuid() -> &'static Uuid {
    DEVICE_UUID.get_or_init(|| {
        // 调试开关：`MTA_FORCE_DEVICE_ID=<16 位 hex>` 固定设备 id，
        // 仅用于排查“手机是否因 id 变化而不接受连接”，不设置时对齐真机。
        if let Ok(v) = std::env::var("MTA_FORCE_DEVICE_ID") {
            if let Some(u) = parse_hex_uuid(&v) {
                eprintln!(
                    "[DEVICE-ID] 使用 MTA_FORCE_DEVICE_ID 强制设备 id={}",
                    &u.simple().to_string()[..16]
                );
                return u;
            }
        }
        if let Some((u, boot_id)) = boot_scoped_uuid() {
            eprintln!(
                "[DEVICE-ID] 使用开机作用域设备 id={} (boot_id={})",
                &u.simple().to_string()[..16],
                boot_id
            );
            return u;
        }
        eprintln!("[DEVICE-ID] 读不到 machine-id/boot_id，回退到进程级随机 id");
        Uuid::new_v4()
    })
}

/// 本机设备 ID：UUID 去掉 `-` 后**前 16 个 hex 字符**（小写），例如 `c67802bf15cf42e0`。
///
/// 真机抓包里 `P2pInfo.id` / WSS `senderId` 就是这个 16 字符值（不是完整 32 位 hex），
/// 主广播 6B 取其前 6 字符、名字帧取第 7–16 字符；两者拼接正好等于本值。
///
/// 作用域为「本次开机」：App 重启不变，电脑重启换新（见模块头说明）；手机对陌生 id
/// 首次可能不响应，发送端另有「写凭据后 2s×5 零接入即重写/超时」兜底，见 `service.rs`。
pub fn local_device_id() -> String {
    device_uuid().simple().to_string()[..16].to_string()
}

/// 主广播 6B value：UUID hex 的前 6 个字符的 ASCII。
pub fn device_id_prefix() -> [u8; 6] {
    let id = local_device_id();
    let mut out = [0u8; 6];
    for (i, b) in id.bytes().take(6).enumerate() {
        out[i] = b.to_ascii_lowercase();
    }
    out
}

/// 名字帧 27B 的 `[0:10]`：UUID hex 第 7–16 个字符的 ASCII
/// （`arraycopy(uuidHex, 6, buf, 0, 10)`）。
pub fn device_id_name_prefix() -> [u8; 10] {
    let id = local_device_id();
    let mut out = [0u8; 10];
    for (i, b) in id.bytes().skip(6).take(10).enumerate() {
        out[i] = b.to_ascii_lowercase();
    }
    out
}

/// 用指定的 UUID hex 生成两段切分（测试/离线校验用）。
#[cfg(test)]
fn split_for(id: &str) -> ([u8; 6], [u8; 10]) {
    let mut main = [0u8; 6];
    let mut name = [0u8; 10];
    for (i, b) in id.bytes().take(6).enumerate() {
        main[i] = b.to_ascii_lowercase();
    }
    for (i, b) in id.bytes().skip(6).take(10).enumerate() {
        name[i] = b.to_ascii_lowercase();
    }
    (main, name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_id_is_process_static_and_uuid_hex() {
        let a = local_device_id();
        assert_eq!(a, local_device_id(), "进程内应恒定");
        assert_eq!(a.len(), 16, "设备级 id 是 UUID hex 的前 16 字符");
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
        // UUID v4 的第 13 位必须是 '4'
        assert_eq!(a.as_bytes()[12], b'4');
    }

    #[test]
    fn boot_scope_is_deterministic_and_reboot_sensitive() {
        let m = "19da3af293404142aed4f9f89fbed931";
        let a = uuid_from_boot_scope(m, "85dba742-0dbc-4655-8ad1-50f361705a80");
        let b = uuid_from_boot_scope(m, "85dba742-0dbc-4655-8ad1-50f361705a80");
        let c = uuid_from_boot_scope(m, "00000000-0000-4000-8000-000000000000");
        assert_eq!(a, b, "同一 machine-id + boot_id 必须恒定");
        assert_ne!(a, c, "boot_id 变化（重启）必须换新 id");
        let hex = a.simple().to_string();
        assert_eq!(&hex[12..13], "4", "version 位改写为 v4");
        assert!(matches!(hex.as_bytes()[16], b'8' | b'9' | b'a' | b'b'), "variant 位合法");
    }

    #[test]
    fn split_matches_apk_rule() {
        // 拆包文档示例：品牌帧 "bf6111"，名字帧前缀 "bf61114b71"
        // → UUID hex 前 16 字符 = "bf6111" + "bf61114b71"，剩余随意补全 32 位。
        let id = "bf6111bf61114b710000000000000000";
        let (main, name) = split_for(id);
        assert_eq!(&main, b"bf6111");
        assert_eq!(&name, b"bf61114b71");
        assert_eq!([&main[..], &name[..]].concat(), id.as_bytes()[..16]);
    }

    #[test]
    fn runtime_helpers_use_process_uuid() {
        assert_eq!(device_id_prefix(), split_for(&local_device_id()).0);
        assert_eq!(device_id_name_prefix(), split_for(&local_device_id()).1);
    }
}
