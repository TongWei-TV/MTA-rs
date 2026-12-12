//! WSS 消息格式：`type:id:name?json`，以及 P2pInfo / DeviceInfo 模型。

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::constants::{STATUS_OK, THREAD_LIMIT};

/// `action:1:versionNegotiation?{...}` 这类消息。
#[derive(Debug, Clone)]
pub struct Msg {
    pub kind: String,
    pub id: u32,
    pub name: String,
    pub payload: Option<Value>,
}

/// 解析 `type:id:name?json`；非法返回 `None`。
pub fn parse_msg(raw: &str) -> Option<Msg> {
    let (kind, rest) = raw.split_once(':')?;
    let (id_s, rest) = rest.split_once(':')?;
    let (name, payload) = match rest.split_once('?') {
        Some((n, p)) => (n, Some(serde_json::from_str::<Value>(p).ok()?)),
        None => (rest, None),
    };
    Some(Msg {
        kind: kind.to_string(),
        id: id_s.parse().ok()?,
        name: name.to_string(),
        payload,
    })
}

/// `ack:<id>:<name>[?json]`
pub fn ack(id: u32, name: &str, payload: Option<Value>) -> String {
    match payload {
        Some(p) => format!(
            "ack:{id}:{name}?{}",
            serde_json::to_string(&p).unwrap_or_default()
        ),
        None => format!("ack:{id}:{name}"),
    }
}

/// versionNegotiation 的应答体。
pub fn version_ack(id: u32, version: u32) -> String {
    ack(
        id,
        "versionNegotiation",
        Some(json!({
            "version": version,
            "threadLimit": THREAD_LIMIT,
        })),
    )
}

/// 传输成功（文件数收齐）的 `action:<n>:status?{...}`。
///
/// 对齐魅族 APK 拆包：`type=1` 由两参构造 `StatusExtra(taskId,1)` 生成，
/// **不写 reason 键**（不是 `"ok"`）。
pub fn status_msg(counter: u32, task_id: &str) -> String {
    status_msg_typed(counter, task_id, STATUS_OK, None)
}

/// 传输结束但文件数不足：`type=2`，同样**不写 reason 键**。
pub fn status_msg_incomplete(counter: u32, task_id: &str) -> String {
    status_msg_typed(counter, task_id, 2, None)
}

/// 通用 status 构造器。
///
/// - `type=1/2`：拆包实证无 reason 键，故 `reason=None` 时不序列化该键；
/// - `type=3`：必须有 reason（`user interrupt` / `user refuse` / `no response`）。
pub fn status_msg_typed(counter: u32, task_id: &str, type_: u8, reason: Option<&str>) -> String {
    let mut body = json!({
        "taskId": task_id,
        "id": task_id,
        "type": type_,
    });
    if let Some(r) = reason {
        body["reason"] = json!(r);
    }
    format!("action:{counter}:status?{body}")
}

/// 手机通过 CHAR_P2P 下发的 P2P 凭据。
#[derive(Debug, Clone, Deserialize)]
pub struct P2pInfo {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub mac: String,
    pub port: u16,
    #[serde(default)]
    pub freq: u32,
    #[serde(default)]
    pub ssid: String,
    #[serde(default)]
    pub psk: String,
}

/// 发送方发起的 sendRequest 载荷（对齐 mtapy 源码字段）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SendRequest {
    pub task_id: String,
    #[serde(default)]
    pub id: String,
    #[serde(rename = "senderId", default)]
    pub sender_id: String,
    #[serde(rename = "senderName", default)]
    pub sender_name: String,
    #[serde(rename = "fileName", default)]
    pub file_name: String,
    #[serde(rename = "mimeType", default)]
    pub mime_type: String,
    #[serde(rename = "fileCount", default)]
    pub file_count: u32,
    #[serde(rename = "totalSize", default)]
    pub total_size: u64,
    /// 单个文件列表（`file` 字段，接收方 `files_of` 读它）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub file: Vec<FileEntry>,
}

/// `action:0:versionNegotiation?{...}`（发送方主动发）。
pub fn version_action(id: u32) -> String {
    format!(
        "action:{id}:versionNegotiation?{}",
        json!({"version": crate::PROTOCOL_VERSION, "versions": [crate::PROTOCOL_VERSION]})
    )
}

/// `action:1:sendRequest?{...}`（发送方主动发）。
pub fn send_request_action(id: u32, req: &SendRequest) -> String {
    format!(
        "action:{id}:sendRequest?{}",
        serde_json::to_string(req).unwrap_or_default()
    )
}

pub fn status_of(msg: &Msg) -> Option<(u8, String)> {
    let p = msg.payload.as_ref()?;
    Some((
        p.get("type")?.as_u64()? as u8,
        p.get("reason")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
    ))
}

/// CHAR_STATUS 返回的 DeviceInfo（真机默认无 `key`，即不加密）。
#[derive(Debug, Clone)]
pub struct DeviceInfo {
    pub state: u8,
    pub mac: String,
}

impl DeviceInfo {
    pub fn new(mac: &str) -> Self {
        Self {
            state: 0,
            mac: mac.to_string(),
        }
    }

    pub fn to_json(&self) -> String {
        json!({ "state": self.state, "mac": self.mac }).to_string()
    }
}

/// sendRequest 里声明的单个文件。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FileEntry {
    pub name: String,
    #[serde(default)]
    pub size: u64,
    #[serde(rename = "mimeType", default)]
    pub mime_type: String,
}

/// 从 sendRequest payload 里取 taskId（兼容 `id`）。
pub fn task_id_of(payload: &Value) -> String {
    payload
        .get("taskId")
        .or_else(|| payload.get("id"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string()
}

/// 从 sendRequest payload 里取文件列表（可能为空）。
pub fn files_of(payload: &Value) -> Vec<FileEntry> {
    payload
        .get("file")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|f| serde_json::from_value(f.clone()).ok())
                .collect()
        })
        .unwrap_or_default()
}

/// 文本分享内容（有则不是文件传输）。
pub fn cat_share_text_of(payload: &Value) -> Option<String> {
    payload
        .get("catShareText")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_action_message() {
        let raw = r#"action:1:versionNegotiation?{"version":1,"versions":[1]}"#;
        let m = parse_msg(raw).unwrap();
        assert_eq!(m.kind, "action");
        assert_eq!(m.id, 1);
        assert_eq!(m.name, "versionNegotiation");
        assert_eq!(m.payload.unwrap()["version"], 1);
    }

    #[test]
    fn parses_message_without_payload() {
        let m = parse_msg("action:2:sendRequest").unwrap();
        assert_eq!(m.name, "sendRequest");
        assert!(m.payload.is_none());
    }

    #[test]
    fn rejects_garbage() {
        assert!(parse_msg("hello").is_none());
        assert!(parse_msg("action:x:foo").is_none());
    }

    #[test]
    fn builds_ack_and_status() {
        assert_eq!(ack(5, "sendRequest", None), "ack:5:sendRequest");
        let s = status_msg(100, "task1");
        let (_, rest) = s.split_once("action:").unwrap();
        let (id, rest) = rest.split_once(":status?").unwrap();
        assert_eq!(id, "100");
        assert!(rest.contains("\"taskId\":\"task1\""));
        assert!(rest.contains("\"type\":1"));
        // type=1/2 按拆包规则不带 reason 键
        assert!(!rest.contains("reason"), "type=1 不应带 reason: {s}");
        let s2 = status_msg_incomplete(101, "task1");
        assert!(s2.contains("\"type\":2"));
        assert!(!s2.contains("reason"), "type=2 不应带 reason: {s2}");
        let s3 = status_msg_typed(102, "task1", 3, Some("no response"));
        assert!(s3.contains("\"reason\":\"no response\""));
    }

    #[test]
    fn parses_real_p2p_info() {
        let raw = r#"{"id":"b8e14ebf6114b7","mac":"16:52:34:74:fb:23","port":46535,
                        "freq":5220,"ssid":"DIRECT-hY-x","psk":"abc"}"#;
        let info: P2pInfo = serde_json::from_str(raw).unwrap();
        assert_eq!(info.port, 46535);
        assert_eq!(info.freq, 5220);
        assert_eq!(info.ssid, "DIRECT-hY-x");
    }

    #[test]
    fn sender_version_action_round_trips() {
        let raw = version_action(0);
        let m = parse_msg(&raw).unwrap();
        assert_eq!(m.kind, "action");
        assert_eq!(m.id, 0);
        assert_eq!(m.name, "versionNegotiation");
        assert_eq!(m.payload.unwrap()["version"], 1);
        assert_eq!(version_ack(0, 1), "ack:0:versionNegotiation?{\"threadLimit\":5,\"version\":1}");
    }

    #[test]
    fn sender_request_action_round_trips() {
        let req = SendRequest {
            task_id: "task-1".into(),
            id: "task-1".into(),
            sender_id: "sender-1".into(),
            sender_name: "test-host".into(),
            file_name: "a.txt".into(),
            mime_type: "*/*".into(),
            file_count: 1,
            total_size: 5,
            file: vec![FileEntry {
                name: "a.txt".into(),
                size: 5,
                mime_type: "*/*".into(),
            }],
        };
        let raw = send_request_action(1, &req);
        let m = parse_msg(&raw).unwrap();
        assert_eq!(m.name, "sendRequest");
        let p = m.payload.unwrap();
        assert_eq!(task_id_of(&p), "task-1");
        assert_eq!(files_of(&p).len(), 1);
        let decoded: SendRequest = serde_json::from_value(p).unwrap();
        assert_eq!(decoded, req);
    }

    #[test]
    fn status_of_reads_type_and_reason() {
        let m = parse_msg(r#"action:101:status?{"taskId":"t","type":3,"reason":"user refuse"}"#).unwrap();
        assert_eq!(status_of(&m), Some((3, "user refuse".to_string())));
    }

    #[test]
    fn device_info_json_matches_real_capture() {
        let d = DeviceInfo::new("C0:B5:D7:59:0F:D0");
        let v: Value = serde_json::from_str(&d.to_json()).unwrap();
        assert_eq!(v["state"], 0);
        assert_eq!(v["mac"], "C0:B5:D7:59:0F:D0");
        assert!(v.get("key").is_none());
    }
}
