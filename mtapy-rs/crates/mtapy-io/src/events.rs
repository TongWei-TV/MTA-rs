//! 传输会话事件：`wss` 向装配层/UI 上报请求、进度与结果。
//!
//! 用 `async_channel` 而不是 tokio mpsc：GTK 主线程侧可以 `recv().await`
//! 配合 `glib::spawn_future_local`，CLI 侧也能 `recv_blocking()`。

use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;

use async_channel::Sender;

/// sendRequest 里声明的文件（名字已去掉路径前缀）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileMeta {
    pub name: String,
    pub size: u64,
}

/// 一次传输会话内发生的事。
#[derive(Debug, Clone)]
pub enum SessionEvent {
    /// 手机发来 sendRequest，等待用户决定。
    Request {
        task_id: String,
        files: Vec<FileMeta>,
        total_size: u64,
    },
    /// 下载进度（按字节；`total` 可能为 0 表示未知）。
    Progress {
        task_id: String,
        transferred: u64,
        total: u64,
    },
    /// 下载 + 解压完成。
    Saved {
        task_id: String,
        files: Vec<PathBuf>,
    },
    /// 传输失败（WiFi / WSS / 下载 / 解压的最终错误）。
    Failed {
        task_id: String,
        reason: String,
    },
    /// 用户拒绝接收。
    Rejected { task_id: String },
    /// 文本分享（`catShareText`）。
    Text { task_id: String, text: String },
}

/// 询问用户是否接收。
pub type AskFn =
    Arc<dyn Fn(String) -> Pin<Box<dyn Future<Output = bool> + Send>> + Send + Sync>;

/// 会话的外部回调集合。
#[derive(Clone)]
pub struct SessionCtl {
    pub events: Option<Sender<SessionEvent>>,
    /// `None` = 自动接收（CLI/无 UI）。
    pub ask: Option<AskFn>,
}

impl SessionCtl {
    pub fn none() -> Self {
        Self {
            events: None,
            ask: None,
        }
    }

    pub fn emit(&self, ev: SessionEvent) {
        if let Some(tx) = &self.events {
            let _ = tx.try_send(ev);
        }
    }

    /// 返回是否接收。无询问器视为接收。
    pub async fn decide(&self, task_id: &str) -> bool {
        match &self.ask {
            Some(f) => f(task_id.to_string()).await,
            None => true,
        }
    }
}
