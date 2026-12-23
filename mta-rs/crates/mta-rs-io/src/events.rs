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
    /// 尚未进入 WSS 会话就失败（如连接发送端热点失败），此时还没弹出「收到文件」接收提醒。
    /// 仅用于日志/托盘状态，不弹「接收失败」结果通知。
    PreSessionFailed {
        task_id: String,
        reason: String,
    },
    /// 用户拒绝接收。
    Rejected { task_id: String },
    /// 文件未收齐（type=2）：接收端发出前/发送端收到后的增强通知。
    Incomplete {
        task_id: String,
        /// 已收文件数 / 期望文件数（接收端可统计；发送端收到 type=2 时为 None）
        received: Option<usize>,
        expected: usize,
    },
    /// 对端以 type=3 终止传输（含 reason），接收端做增强显示、不报"接收完成"。
    PeerTerminated { task_id: String, reason: String },
    /// 本机用户主动取消接收（进度通知里的"取消传输"按钮）。
    CancelledByUser { task_id: String },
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
    /// 当前任务被用户取消接收（进度通知的"取消传输"按钮）。
    /// `wss.rs` 在下载循环中检查它，置位后发 `user interrupt` 并停止下载。
    cancelled: Arc<std::sync::atomic::AtomicBool>,
    /// 当前共享的 WSS 活跃会话数；接收线程用于判断强制清理时是否已进入 WSS 阶段。
    wss_active: Option<Arc<std::sync::atomic::AtomicUsize>>,
}

impl SessionCtl {
    pub fn none() -> Self {
        Self {
            events: None,
            ask: None,
            cancelled: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            wss_active: None,
        }
    }

    /// 用外部共享的取消标志构造（接收服务把 Command::CancelTransfer 连到这里）。
    pub fn with_cancel(events: Option<Sender<SessionEvent>>, ask: Option<AskFn>, cancelled: Arc<std::sync::atomic::AtomicBool>) -> Self {
        Self {
            events,
            ask,
            cancelled,
            wss_active: None,
        }
    }

    /// 接入共享的 WSS 活跃计数（由接收服务持有并检查）。
    pub fn with_wss_counter(mut self, wss_active: Arc<std::sync::atomic::AtomicUsize>) -> Self {
        self.wss_active = Some(wss_active);
        self
    }

    /// WSS 连接建立后调用；返回的 guard 在会话退出时递减活跃计数。
    pub(crate) fn enter_wss(&self) -> WssEnteredGuard {
        if let Some(counter) = &self.wss_active {
            counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
        WssEnteredGuard {
            counter: self.wss_active.clone(),
        }
    }

    /// 由 UI 调用：标记当前传输被用户取消。
    pub fn cancel(&self) {
        self.cancelled
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    /// 下载循环检查：是否已被用户取消。
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// 开始新会话时清除上一次的取消标记。
    pub fn reset_cancel(&self) {
        self.cancelled
            .store(false, std::sync::atomic::Ordering::SeqCst);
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

pub(crate) struct WssEnteredGuard {
    counter: Option<Arc<std::sync::atomic::AtomicUsize>>,
}

impl Drop for WssEnteredGuard {
    fn drop(&mut self) {
        if let Some(counter) = &self.counter {
            counter.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
        }
    }
}
