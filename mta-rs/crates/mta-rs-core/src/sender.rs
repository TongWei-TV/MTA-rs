//! 发送方 sans-io 状态机（与 mtapy 上游 SenderState 对齐）。
//!
//! 状态推进完全由外部驱动：收到 ACK/action 后调用 [`SenderState::on_msg`]，
//! 得到下一步动作 [`Step`]；I/O 层只负责执行 Step，不持有协议状态。

use crate::protocol::{ack, next_frame_id, parse_msg, status_of, version_action, Msg, SendRequest};
use crate::{PROTOCOL_VERSION, STATUS_OK};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Initial,
    SentVersion,
    SentRequest,
    WaitingDownload,
    Transferring,
    Completed,
    Rejected,
    /// 传输结束但文件未收齐（type=2，不是错误码）。
    Incomplete,
    Failed,
}

impl State {
    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Completed | Self::Rejected | Self::Incomplete | Self::Failed
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// 发送 `versionNegotiation` 并等待 ACK。
    SendVersion { id: u32, raw: String },
    /// 发送 `sendRequest` 并等待 ACK。
    SendRequest { id: u32, raw: String },
    /// 版本协商完成：可以发 sendRequest。
    ReadyForRequest,
    /// 对端已 ACK 请求，可以开始等待下载/提供下载服务。
    WaitForDownload,
    /// 收到 status：传输完成/被拒绝/失败。
    Done { state: State, reason: String },
    /// 对端发来未知 action：回 ACK，状态不变。
    AckUnknown { id: u32, name: String },
    /// 无关消息（ACK  mismatched / 解析失败），忽略。
    Ignore,
}

#[derive(Debug, Clone)]
pub struct SenderProtocol {
    pub state: State,
    msg_id: u32,
    request: Option<SendRequest>,
}

impl Default for SenderProtocol {
    fn default() -> Self {
        Self::new()
    }
}

impl SenderProtocol {
    pub fn new() -> Self {
        Self {
            state: State::Initial,
            msg_id: next_frame_id(),
            request: None,
        }
    }

    /// 从 Initial 推进到 SentVersion，产出 versionNegotiation 消息。
    pub fn start(&mut self) -> Step {
        if self.state != State::Initial {
            return Step::Ignore;
        }
        let id = self.msg_id;
        self.state = State::SentVersion;
        Step::SendVersion {
            id,
            raw: version_action(id),
        }
    }

    /// 请求已 ACK 后调用，产出 sendRequest 消息。
    pub fn send_request(&mut self, req: SendRequest) -> Step {
        if self.state != State::SentVersion {
            return Step::Ignore;
        }
        let id = next_frame_id();
        self.msg_id = id;
        let raw = crate::protocol::send_request_action(id, &req);
        self.request = Some(req);
        self.state = State::SentRequest;
        Step::SendRequest { id, raw }
    }

    /// 收到 WSS 文本后的状态推进。
    pub fn on_msg(&mut self, raw: &str) -> Step {
        let Some(msg) = parse_msg(raw) else {
            return Step::Ignore;
        };
        self.on_parsed(&msg)
    }

    /// 收到已解析消息后的状态推进。
    pub fn on_parsed(&mut self, msg: &Msg) -> Step {
        match (self.state, msg.kind.as_str(), msg.name.as_str()) {
            (State::SentVersion, "ack", "versionNegotiation") => {
                // ACK 的 id/name 必须与原消息一致；版本以对端 ACK 为准（向上取整不超过本地）。
                let version = msg
                    .payload
                    .as_ref()
                    .and_then(|p| p.get("version"))
                    .and_then(|v| v.as_u64())
                    .unwrap_or(PROTOCOL_VERSION as u64)
                    .min(PROTOCOL_VERSION as u64) as u32;
                if version == 0 {
                    self.state = State::Failed;
                    return Step::Done {
                        state: State::Failed,
                        reason: "对端versionNegotiation返回版本0".into(),
                    };
                }
                self.state = State::SentVersion;
                Step::ReadyForRequest
            }
            (State::SentRequest, "ack", "sendRequest") => {
                self.state = State::WaitingDownload;
                Step::WaitForDownload
            }
            (_, "action", "status") => {
                let Some((type_, reason)) = status_of(msg) else {
                    return Step::Ignore;
                };
                // 与真机一致：taskId 必须逐字匹配本会话，避免旧任务/串包 status 翻案。
                let status_task_id = msg
                    .payload
                    .as_ref()
                    .and_then(|p| p.get("taskId").or_else(|| p.get("id")))
                    .and_then(|v| v.as_str());
                if self
                    .request
                    .as_ref()
                    .is_some_and(|r| status_task_id != Some(r.task_id.as_str()))
                {
                    return Step::Ignore;
                }
                let (next, reason) = if type_ == STATUS_OK {
                    (State::Completed, reason)
                } else if type_ == 2 {
                    // type=2 不是错误码：传输结束但文件数没收齐，无 reason 键。
                    (State::Incomplete, "对方未收齐文件".to_string())
                } else if type_ == 3 {
                    (State::Rejected, reason)
                } else {
                    (State::Failed, reason)
                };
                self.state = next;
                Step::Done {
                    state: next,
                    reason,
                }
            }
            (_, "action", name) => Step::AckUnknown {
                id: msg.id,
                name: name.to_string(),
            },
            _ => Step::Ignore,
        }
    }

    /// 收到 ACK 后构造对应回包（发送方一般只回 ACK 给未知 action）。
    pub fn ack_for(&self, id: u32, name: &str) -> String {
        ack(id, name, None)
    }

    /// 生成本地 status 消息（等待对端确认时用）。
    ///
    /// `type=1/2` 按拆包规则不写 reason 键，传 `None`；`type=3` 传 `Some(reason)`。
    pub fn make_status(&mut self, task_id: &str, type_: u8, reason: Option<&str>) -> String {
        crate::protocol::status_msg_typed(next_frame_id(), task_id, type_, reason)
    }

    pub fn task_id(&self) -> Option<&str> {
        self.request.as_ref().map(|r| r.task_id.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{parse_msg, FileEntry};

    fn request() -> SendRequest {
        SendRequest {
            task_id: "t1".into(),
            id: "t1".into(),
            sender_id: "s1".into(),
            sender_name: "test-host".into(),
            file_name: "a.txt".into(),
            mime_type: "*/*".into(),
            file_count: 1,
            total_size: 3,
            file: vec![FileEntry {
                name: "a.txt".into(),
                size: 3,
                mime_type: "*/*".into(),
            }],
        }
    }

    #[test]
    fn walks_happy_path() {
        let mut p = SenderProtocol::new();
        let Step::SendVersion { id, raw } = p.start() else {
            panic!("expected version")
        };
        assert!((1..=9999).contains(&id));
        assert_eq!(raw, version_action(id));
        assert_eq!(
            p.on_msg(&format!(
                "ack:{id}:versionNegotiation?{{\"version\":1,\"threadLimit\":5}}"
            )),
            Step::ReadyForRequest
        );
        let Step::SendRequest { id, raw } = p.send_request(request()) else {
            panic!("expected send request")
        };
        assert!((1..=9999).contains(&id));
        assert!(parse_msg(&raw).unwrap().payload.is_some());
        assert_eq!(
            p.on_msg(&format!("ack:{id}:sendRequest")),
            Step::WaitForDownload
        );
        assert_eq!(p.state, State::WaitingDownload);
        assert_eq!(
            p.on_msg(r#"action:101:status?{"taskId":"t1","type":1,"reason":"ok"}"#),
            Step::Done {
                state: State::Completed,
                reason: "ok".into()
            }
        );
        assert!(p.state.is_terminal());
    }

    #[test]
    fn rejection_is_terminal() {
        let mut p = SenderProtocol::new();
        let Step::SendVersion { id, .. } = p.start() else {
            panic!("expected version")
        };
        p.on_msg(&format!("ack:{id}:versionNegotiation?{{\"version\":1}}"));
        let Step::SendRequest { id, .. } = p.send_request(request()) else {
            panic!("expected request")
        };
        p.on_msg(&format!("ack:{id}:sendRequest"));
        assert_eq!(
            p.on_msg(r#"action:101:status?{"taskId":"t1","type":3,"reason":"user refuse"}"#),
            Step::Done {
                state: State::Rejected,
                reason: "user refuse".into()
            }
        );
        assert_eq!(p.state, State::Rejected);
    }

    #[test]
    fn incomplete_type2_is_terminal_and_not_an_error() {
        let mut p = SenderProtocol::new();
        let Step::SendVersion { id, .. } = p.start() else {
            panic!("expected version")
        };
        p.on_msg(&format!("ack:{id}:versionNegotiation?{{\"version\":1}}"));
        let Step::SendRequest { id, .. } = p.send_request(request()) else {
            panic!("expected request")
        };
        p.on_msg(&format!("ack:{id}:sendRequest"));
        assert_eq!(
            p.on_msg(r#"action:101:status?{"taskId":"t1","type":2}"#),
            Step::Done {
                state: State::Incomplete,
                reason: "对方未收齐文件".into()
            }
        );
        assert!(p.state.is_terminal());
    }

    #[test]
    fn status_with_mismatched_task_id_is_ignored() {
        let mut p = SenderProtocol::new();
        let Step::SendVersion { id, .. } = p.start() else {
            panic!("expected version")
        };
        p.on_msg(&format!("ack:{id}:versionNegotiation?{{\"version\":1}}"));
        let Step::SendRequest { id, .. } = p.send_request(request()) else {
            panic!("expected request")
        };
        p.on_msg(&format!("ack:{id}:sendRequest"));
        assert_eq!(
            p.on_msg(r#"action:101:status?{"taskId":"other","type":1}"#),
            Step::Ignore
        );
        assert_eq!(p.state, State::WaitingDownload);
        assert_eq!(
            p.on_msg(r#"action:102:status?{"taskId":"t1","type":1}"#),
            Step::Done {
                state: State::Completed,
                reason: String::new()
            }
        );
    }

    #[test]
    fn unknown_action_is_acked_without_state_change() {
        let mut p = SenderProtocol::new();
        let Step::SendVersion { id, .. } = p.start() else {
            panic!("expected version")
        };
        p.on_msg(&format!("ack:{id}:versionNegotiation?{{\"version\":1}}"));
        assert_eq!(
            p.on_msg("action:7:ping"),
            Step::AckUnknown {
                id: 7,
                name: "ping".into()
            }
        );
        assert_eq!(p.state, State::SentVersion);
        assert_eq!(p.ack_for(7, "ping"), "ack:7:ping");
    }
}
