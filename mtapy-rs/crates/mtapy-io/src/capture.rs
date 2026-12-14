//! 通信采集辅助：把原始字节渲染成可读形式，便于真机抓日志分析。
//!
//! 所有函数都是纯函数，不影响协议行为，只用于 `info!` 日志输出。

/// 把字节渲染成连续小写 hex（如 `7b 22 73...` → `7b2273...`）。
pub fn hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

/// 把字节渲染成 `xx:xx:...` 形式（便于和 hexdump / wireshark 对照）。
pub fn hex_spaced(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(" ")
}

/// 把字节尽量渲染成 UTF-8；不可打印字符用 `.` 代替，同时保留原始长度。
pub fn printable(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes)
        .chars()
        .map(|c| if c.is_control() { '.' } else { c })
        .collect()
}

/// 带偏移/hex/ASCII 三列的 hexdump（像 `xxd`），用于大块数据（ZIP/帧）。
/// `max_lines` 限制最多输出多少行，避免日志爆炸；超出部分只报总长度。
pub fn hexdump(bytes: &[u8], max_lines: usize) -> String {
    let mut out = String::new();
    let total_lines = (bytes.len() + 15) / 16;
    let lines = total_lines.min(max_lines);
    for i in 0..lines {
        let chunk = &bytes[i * 16..(i * 16 + 16).min(bytes.len())];
        let hex_part = chunk
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<Vec<_>>()
            .join(" ");
        // 补齐到 16 字节宽度
        let pad = (16 - chunk.len()) * 3;
        let ascii: String = chunk
            .iter()
            .map(|b| if (0x20..0x7f).contains(b) { *b as char } else { '.' })
            .collect();
        out.push_str(&format!(
            "  {:04x}  {}{}  |{}|\n",
            i * 16,
            hex_part,
            " ".repeat(pad),
            ascii
        ));
    }
    if total_lines > lines {
        out.push_str(&format!(
            "  ... (共 {} 字节 / {} 行，其余 {} 行省略)\n",
            bytes.len(),
            total_lines,
            total_lines - lines
        ));
    }
    out
}

/// 把一个 serde_json::Value 的全部字段（含未知字段）拍平成日志行。
/// 已知字段放前面，未知字段按 key 排序放后面。
pub fn json_fields(value: &serde_json::Value) -> String {
    let obj = match value.as_object() {
        Some(o) => o,
        None => return format!("(非对象: {value})"),
    };
    let known = [
        // P2pInfo / DeviceInfo
        "id", "mac", "port", "freq", "ssid", "psk", "key", "state",
        // SendRequest：协议线上同时存在 snake_case 与 camelCase，都要认
        "task_id", "taskId", "sender_id", "senderId", "sender_name",
        "senderName", "file_name", "fileName", "file_count", "fileCount",
        "total_size", "totalSize", "mime_type", "mimeType",
        // status / version
        "type", "reason", "version", "versions", "threadLimit",
        // 扩展
        "catShare", "catShareText", "file", "thumbnail",
    ];
    let mut lines = Vec::new();
    for k in known {
        if let Some(v) = obj.get(k) {
            lines.push(format!("    {k} = {v}"));
        }
    }
    let mut unknown: Vec<_> = obj
        .iter()
        .filter(|(k, _)| !known.contains(&k.as_str()))
        .collect();
    unknown.sort_by_key(|(k, _)| *k);
    for (k, v) in unknown {
        lines.push(format!("    [未知字段] {k} = {v}"));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_works() {
        assert_eq!(hex(&[0x7b, 0x22, 0xff]), "7b22ff");
    }

    #[test]
    fn hexdump_shows_offset_and_ascii() {
        let d = hexdump(b"hello", 2);
        assert!(d.contains("0000"));
        assert!(d.contains("hello"));
    }

    #[test]
    fn json_fields_marks_unknown() {
        let v = serde_json::json!({"ssid": "x", "weirdField": 42});
        let s = json_fields(&v);
        assert!(s.contains("ssid"));
        assert!(s.contains("[未知字段] weirdField"));
    }
}
