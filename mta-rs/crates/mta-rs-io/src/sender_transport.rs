//! 发送方传输层：自签 TLS + WSS `/websocket` + HTTPS `/download`。
//!
//! 流程（与 mtapy 上游序列图一致）：
//! 1. 本机生成自签证书，监听随机端口；
//! 2. 接收端连上 P2P 热点后连 `wss://<本机IP>:<port>/websocket`；
//! 3. 本机主动发 `action:0:versionNegotiation`、`action:1:sendRequest`；
//! 4. 接收端 ACK 后发 `GET /download?taskId=X`，本机流式回 ZIP_STORED；
//! 5. 接收端发 `action:<n>:status`，本机回 ACK 并结束会话。

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use anyhow::{anyhow, Context, Result};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer};
use tokio_rustls::rustls::ServerConfig;
use tokio_rustls::TlsAcceptor;
use tracing::{info, warn};

use mta_rs_core::sender::{SenderProtocol, State, Step};
use mta_rs_core::SendRequest;

use crate::capture::{hex, hexdump};
use crate::wsframe::{make_frame, read_frame};

/// 会话配置。
#[derive(Debug, Clone)]
pub struct SenderConfig {
    /// 业务任务 ID（`new Random(now ms).nextLong()` 十进制串，可为负数）。
    pub task_id: String,
    /// 发送方设备级id（生成规则：进程内静态 UUID v4），写入 sendRequest.senderId。
    pub sender_id: String,
    pub files: Vec<PathBuf>,
    pub sender_name: String,
    /// 监听地址（P2P GO 的本机 IP），如 `192.168.137.1`；`0.0.0.0` 表示全部。
    pub bind: String,
    /// 监听端口（必须和写进 P2pInfo 给接收端的端口一致）。
    pub port: u16,
    /// 用户取消发送：置位后先发 `status type=3 reason="user refuse"`，确认写出再收尾。
    pub cancel: Arc<std::sync::atomic::AtomicBool>,
}

/// WSS 清理命令：由发送服务在取消/收尾时发给活动 WS 会话。
pub enum WsCleanupCommand {
    UserRefuse { ack: tokio::sync::oneshot::Sender<()> },
}

/// 发送服务经 `SendControl::cleanup` 调用的 WSS 清理句柄。
#[derive(Clone)]
pub struct WsCleanup {
    tx: async_channel::Sender<WsCleanupCommand>,
    active: Arc<AtomicBool>,
}

/// 交给 `run_session_with_cleanup` / `handle_ws` 的接收端。
#[derive(Clone)]
pub struct WsCleanupReceiver {
    rx: async_channel::Receiver<WsCleanupCommand>,
    active: Arc<AtomicBool>,
}

struct WsCleanupActive(Arc<AtomicBool>);
impl Drop for WsCleanupActive {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

impl WsCleanupReceiver {
    fn activate(&self) -> WsCleanupActive {
        self.active.store(true, Ordering::SeqCst);
        WsCleanupActive(self.active.clone())
    }

    async fn recv(&self) -> Result<WsCleanupCommand, async_channel::RecvError> {
        self.rx.recv().await
    }
}

/// 建立 WSS 清理通道：服务持有发送端，传输层持有接收端。
pub fn cleanup_channel() -> (WsCleanup, WsCleanupReceiver) {
    let (tx, rx) = async_channel::unbounded();
    let active = Arc::new(AtomicBool::new(false));
    (
        WsCleanup {
            tx,
            active: active.clone(),
        },
        WsCleanupReceiver { rx, active },
    )
}

impl WsCleanup {
    /// WSS 会话是否已开始（握手完成并进入收发循环）。
    pub fn is_active(&self) -> bool {
        self.active.load(Ordering::SeqCst)
    }

    /// 让活动 WS 会话发送 `status type=3 reason="user refuse"` 并等待写出完成。
    pub async fn send_user_refuse(&self) {
        if !self.active.load(Ordering::SeqCst) {
            return;
        }
        let (ack_tx, ack_rx) = tokio::sync::oneshot::channel();
        if self
            .tx
            .send(WsCleanupCommand::UserRefuse { ack: ack_tx })
            .await
            .is_err()
        {
            return;
        }
        if tokio::time::timeout(std::time::Duration::from_secs(2), ack_rx)
            .await
            .is_err()
        {
            warn!("[SEND] 等待 WS 写出 user refuse 超时，继续清理");
        }
    }
}

/// 会话事件：上报 UI（进度/完成/失败）。
#[derive(Debug, Clone)]
pub enum SenderEvent {
    Started { port: u16 },
    RequestSent,
    Progress { transferred: u64, total: u64 },
    Completed,
    Rejected { reason: String },
    /// 对端报告文件未收齐（type=2，无 reason）。
    Incomplete,
    /// 用户主动取消发送（已发出 user refuse）。
    Cancelled,
    Failed { reason: String },
}

// ==================== 自签证书 ====================

fn tls_config() -> Result<ServerConfig> {
    let cert = rcgen::generate_simple_self_signed(vec![
        "mta-rs".to_string(),
        "localhost".to_string(),
    ])
    .context("生成自签证书失败")?;
    let cert_der = CertificateDer::from(cert.cert.der().to_vec());
    let key_der = PrivateKeyDer::try_from(cert.signing_key.serialize_der())
        .map_err(|e| anyhow!("自签私钥 DER 解析失败: {e}"))?;
    ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(vec![cert_der], key_der)
        .context("构造 rustls ServerConfig 失败")
}

// ==================== ZIP_STORED 打包 ====================

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

/// ZIP 通用标志位 bit 11：文件名为 UTF-8。接收端端解压库严格按此位选字符集，
/// 不置位时中文名会被按 CP437/GBK 解码成乱码（真机自发 ZIP 的 flags=0x0808 亦含此位）。
const ZIP_FLAG_UTF8: u16 = 0x0800;

/// 把文件打成 ZIP_STORED（不压缩），条目名 `{index}/{文件名}`。
/// 与 mtapy 源码一致：接收方按 basename 落盘。
pub fn zip_store(files: &[PathBuf]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (i, path) in files.iter().enumerate() {
        let name = path
            .file_name()
            .ok_or_else(|| anyhow!("文件无名称: {}", path.display()))?
            .to_string_lossy()
            .to_string();
        let data = std::fs::read(path)
            .with_context(|| format!("读取 {} 失败", path.display()))?;
        let entry_name = format!("{}/{}", i + 1, name);
        let name_bytes = entry_name.as_bytes();
        let crc = crc32(&data);
        let offset = out.len() as u32;

        // local file header
        out.extend_from_slice(b"PK\x03\x04");
        out.extend_from_slice(&20u16.to_le_bytes()); // version needed
        out.extend_from_slice(&ZIP_FLAG_UTF8.to_le_bytes()); // flags: bit11 = 文件名为 UTF-8
        out.extend_from_slice(&0u16.to_le_bytes()); // method = stored
        out.extend_from_slice(&0u16.to_le_bytes()); // time
        out.extend_from_slice(&0u16.to_le_bytes()); // date
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // extra
        out.extend_from_slice(name_bytes);
        out.extend_from_slice(&data);

        // central directory header
        central.extend_from_slice(b"PK\x01\x02");
        central.extend_from_slice(&20u16.to_le_bytes()); // version made by
        central.extend_from_slice(&20u16.to_le_bytes()); // version needed
        central.extend_from_slice(&ZIP_FLAG_UTF8.to_le_bytes()); // flags: 同上
        central.extend_from_slice(&0u16.to_le_bytes()); // method
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&(data.len() as u32).to_le_bytes());
        central.extend_from_slice(&(data.len() as u32).to_le_bytes());
        central.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes()); // extra
        central.extend_from_slice(&0u16.to_le_bytes()); // comment
        central.extend_from_slice(&0u16.to_le_bytes()); // disk
        central.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
        central.extend_from_slice(&0u32.to_le_bytes()); // external attrs
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name_bytes);
    }
    let cd_offset = out.len() as u32;
    let cd_size = central.len() as u32;
    out.extend_from_slice(&central);
    out.extend_from_slice(b"PK\x05\x06");
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&(files.len() as u16).to_le_bytes());
    out.extend_from_slice(&(files.len() as u16).to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    Ok(out)
}

// ==================== HTTP / WS 辅助 ====================

async fn read_http_request(stream: &mut TlsStream) -> Result<String> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 1024];
    loop {
        let n = stream.read(&mut chunk).await?;
        if n == 0 {
            return Err(anyhow!("HTTP 请求头未读完即断开"));
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            return Ok(String::from_utf8_lossy(&buf[..pos]).to_string());
        }
        if buf.len() > 32 * 1024 {
            return Err(anyhow!("HTTP 请求头过大"));
        }
    }
}

type TlsStream = tokio_rustls::server::TlsStream<TcpStream>;

async fn ws_handshake(stream: &mut TlsStream, request: &str) -> Result<()> {
    // HTTP 头大小写不敏感：接收端实际发的是小写 sec-websocket-key。
    let key = request
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            if name.trim().eq_ignore_ascii_case("sec-websocket-key") {
                let v = value.trim();
                if v.is_empty() { None } else { Some(v.to_string()) }
            } else {
                None
            }
        })
        .ok_or_else(|| anyhow!("缺少 Sec-WebSocket-Key"))?;
    // RFC6455 规定 accept = base64(sha1(key + GUID))，接收端端多数不校验，
    // 但正确实现更稳。这里用固定 GUID 计算。
    let accept = ws_accept(&key);
    let response = format!(
        "HTTP/1.1 101 Switching Protocols\r\n\
         Upgrade: websocket\r\n\
         Connection: Upgrade\r\n\
         Sec-WebSocket-Accept: {accept}\r\n\r\n"
    );
    // ===== [CAP] 采集点：本机作为 WSS server 发出的握手响应 =====
    info!("[CAP][SEND-WS-HANDSHAKE] 本机发出响应头:\n{}", response);
    stream.write_all(response.as_bytes()).await?;
    stream.flush().await?;
    Ok(())
}

fn ws_accept(key: &str) -> String {
    use sha1::{Digest, Sha1};
    const GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
    let mut h = Sha1::new();
    h.update(key.as_bytes());
    h.update(GUID.as_bytes());
    base64::Engine::encode(&base64::engine::general_purpose::STANDARD, h.finalize())
}

fn now_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// 与小米互传发送端对齐：`ChunkedStream` 的 chunk 帧大小 =
/// clamp(wmem_max, 1MB, 5MB) / 8，即 128KB ~ 640KB。
/// 读不到 / 解析失败时回退到下限 128KB。
fn download_chunk_size() -> (usize, Option<u64>) {
    const MIN_WMEM: u64 = 1024 * 1024;
    const MAX_WMEM: u64 = 5 * 1024 * 1024;
    let wmem = std::fs::read_to_string("/proc/sys/net/core/wmem_max")
        .ok()
        .and_then(|s| s.trim().parse::<u64>().ok());
    let clamped = wmem.unwrap_or(MIN_WMEM).clamp(MIN_WMEM, MAX_WMEM);
    ((clamped / 8) as usize, wmem)
}

async fn serve_download(
    stream: &mut TlsStream,
    zip_data: &[u8],
    events: &async_channel::Sender<SenderEvent>,
    cancel: &Arc<std::sync::atomic::AtomicBool>,
    last_activity: &Arc<std::sync::atomic::AtomicU64>,
) -> Result<()> {
    let total = zip_data.len();
    // 与真机发送端一致：只设 chunked + content-type，不发 Content-Length / Connection: close。
    // 真机写完 LastHttpContent 后不主动关连接，由接收端 OkHttp 空闲 10s 后关闭；
    // 若这里提前 close，对端解码/收尾时可能还没读完最后一段数据就遇到 Socket closed/timeout。
    let header =
        "HTTP/1.1 200 OK\r\n\
         transfer-encoding: chunked\r\n\
         content-type: application/octet-stream\r\n\r\n";
    // ===== [CAP] 采集点：本机发出的 HTTP 下载响应头 + ZIP 字节 =====
    info!("[CAP][SEND-HTTP-HEAD] 本机发出下载响应头:\n{}", header);
    info!("[CAP][SEND-ZIP] 打包 ZIP 共 {} 字节，前 512 字节 hexdump:\n{}", total, hexdump(&zip_data[..total.min(512)], 32));
    stream.write_all(header.as_bytes()).await?;
    last_activity.store(now_millis(), Ordering::SeqCst);
    let mut sent = 0usize;
    // 与真机 ChunkedStream 对齐：chunk 正文大小 = clamp(wmem_max, 1MB, 5MB) / 8
    // （128KB ~ 640KB）；HTTP chunk 帧不再凑 16KB TLS 记录，TLS 层自行分片。
    let (body_chunk, wmem) = download_chunk_size();
    info!(
        "[SEND] HTTP chunked 分帧: wmem_max={:?} → body_chunk={} 字节",
        wmem, body_chunk
    );
    let mut frame = Vec::with_capacity(body_chunk + 32);
    let mut last_report = std::time::Instant::now();
    for chunk in zip_data.chunks(body_chunk) {
        if cancel.load(std::sync::atomic::Ordering::SeqCst) {
            info!("[SEND] 下载发送被取消，已发送 {}/{} 字节", sent, total);
            return Ok(());
        }
        frame.clear();
        use std::io::Write as _;
        let _ = write!(frame, "{:x}\r\n", chunk.len());
        frame.extend_from_slice(chunk);
        frame.extend_from_slice(b"\r\n");
        stream.write_all(&frame).await?;
        last_activity.store(now_millis(), Ordering::SeqCst);
        sent += chunk.len();
        let _ = events.try_send(SenderEvent::Progress {
            transferred: sent as u64,
            total: total as u64,
        });
        if last_report.elapsed() >= std::time::Duration::from_secs(5) {
            info!("[SEND] ZIP 下载进度 {}/{} 字节 ({:.1}%)", sent, total, sent as f64 * 100.0 / total as f64);
            last_report = std::time::Instant::now();
        }
    }
    stream.write_all(b"0\r\n\r\n").await?;
    stream.flush().await?;
    last_activity.store(now_millis(), Ordering::SeqCst);
    // 与真机一致：写完 LastHttpContent 后不主动 shutdown，HTTP 连接留给接收端
    // 在读完并发出 status 后按空闲策略关闭；WSS 是独立连接，不依赖此连接。
    info!("[SEND] ZIP 下载完成，chunked 已发送 {} 字节（等待接收端 status）", total);
    Ok(())
}

// ==================== 会话主流程 ====================

/// 一次发送会话的最终结果（由 WS 任务回报给监听循环）。
#[derive(Debug, Clone)]
enum SessionOutcome {
    Completed,
    Rejected(String),
    Incomplete,
    Cancelled,
    Failed(String),
}

fn emit_outcome(events: &async_channel::Sender<SenderEvent>, outcome: SessionOutcome) {
    let ev = match outcome {
        SessionOutcome::Completed => SenderEvent::Completed,
        SessionOutcome::Rejected(reason) => SenderEvent::Rejected {
            reason: if reason.trim().is_empty() {
                "user refuse".into()
            } else {
                reason
            },
        },
        SessionOutcome::Incomplete => SenderEvent::Incomplete,
        SessionOutcome::Cancelled => SenderEvent::Cancelled,
        SessionOutcome::Failed(reason) => SenderEvent::Failed { reason },
    };
    let _ = events.try_send(ev);
}

/// 预先准备好的发送服务：ZIP 已打包、端口已监听、TLS 已就绪。
///
/// 拆出来的原因：接收端拿到 P2pInfo 后可能**立刻**连接，服务必须已经处于监听状态。
/// 打包大文件（`zip_store`）耗时不可忽略，所以要在写凭据之前把服务准备好。
pub struct PreparedSession {
    listener: TcpListener,
    acceptor: Arc<TlsAcceptor>,
    zip_data: Arc<Vec<u8>>,
    port: u16,
}

impl PreparedSession {
    /// 实际监听端口（写进 P2pInfo 的 `port` 必须是它）。
    pub fn port(&self) -> u16 {
        self.port
    }
}

/// 打包 + 监听 + 准备 TLS，但不开始等待连接。
pub async fn prepare_session(config: &SenderConfig) -> Result<PreparedSession> {
    let zip_data = Arc::new(zip_store(&config.files)?);
    // 监听所有接口，避免接收端连到热点后拿到 10.42.0.x 地址却连不上绑定在单一 IP 的端口。
    let listener = TcpListener::bind(format!("0.0.0.0:{}", config.port))
        .await
        .context(format!("监听 P2P 端口 0.0.0.0:{} 失败", config.port))?;
    let port = listener.local_addr()?.port();
    let acceptor = Arc::new(TlsAcceptor::from(Arc::new(tls_config()?)));
    info!(
        "[SEND] 已监听 0.0.0.0:{}（P2P 网卡 {}），等待接收端连接",
        port, config.bind
    );
    Ok(PreparedSession {
        listener,
        acceptor,
        zip_data,
        port,
    })
}

/// 用已准备好的服务跑完一次发送会话：多连接（WS + HTTPS 下载）→ 协议握手 → 收 status。
pub async fn run_session(
    prepared: PreparedSession,
    config: SenderConfig,
    events: async_channel::Sender<SenderEvent>,
) -> Result<()> {
    run_session_with_signal(prepared, config, events, None).await
}

/// 与 [`run_session`] 相同；可选在接收端发起 `/websocket` 请求时发出一次通知，
/// 供发送服务提前释放已无用的 BLE/GATT 连接。
pub async fn run_session_with_signal(
    prepared: PreparedSession,
    config: SenderConfig,
    events: async_channel::Sender<SenderEvent>,
    ws_connected: Option<tokio::sync::watch::Sender<bool>>,
) -> Result<()> {
    run_session_with_cleanup(prepared, config, events, ws_connected, None).await
}

/// 与 `run_session_with_signal` 相同，并允许由发送服务的 `SendControl::cleanup`
/// 发送 `user refuse` 清理帧。
pub async fn run_session_with_cleanup(
    prepared: PreparedSession,
    config: SenderConfig,
    events: async_channel::Sender<SenderEvent>,
    ws_connected: Option<tokio::sync::watch::Sender<bool>>,
    ws_cleanup: Option<WsCleanupReceiver>,
) -> Result<()> {
    let PreparedSession {
        listener,
        acceptor,
        zip_data,
        port,
    } = prepared;
    let _ = events.try_send(SenderEvent::Started { port });
    // WS 任务通过这个通道回报最终结果；监听循环据此结束，而不是傻等首连接上限。
    let (done_tx, done_rx) = async_channel::bounded::<SessionOutcome>(4);
    // 下载任务完成信号：HTTP 写完即开启 10s status 等待窗口。
    let (dl_tx, dl_rx) = async_channel::bounded::<()>(1);
    // 传输阶段静默检测：真机在“开始拉文件→收到 status”期间没有计时器，
    // 这里在 HTTP 写出进展之外补一个 60s 无进展看门狗，防止对端假死永久挂起。
    const SILENT_TIMEOUT_MS: u64 = 60_000;
    // 下载写完后等待接收端 status type=1 的上限。
    const STATUS_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);
    let last_activity = Arc::new(std::sync::atomic::AtomicU64::new(now_millis()));
    let ws_active = Arc::new(AtomicBool::new(false));
    // 等待首连接的超时：一旦 WS 建立，后续由 handle_ws 自己管理超时和取消。
    let accept_deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(60);
    // 接收端是否已发起 GET /download（下载真正开始）：handle_ws 据此判定 30s 超时。
    let download_started = Arc::new(AtomicBool::new(false));
    let mut status_deadline: Option<tokio::time::Instant> = None;
    let mut ws_tasks: Vec<tokio::task::JoinHandle<()>> = Vec::new();
    let final_outcome: Option<SessionOutcome>;

    loop {
        if config.cancel.load(std::sync::atomic::Ordering::SeqCst)
            && !ws_active.load(std::sync::atomic::Ordering::SeqCst)
        {
            final_outcome = Some(SessionOutcome::Cancelled);
            break;
        }
        if let Some(deadline) = status_deadline {
            if tokio::time::Instant::now() >= deadline {
                final_outcome = Some(SessionOutcome::Failed(
                    "等待接收端接收完成确认超时（10s 内未收到 status type=1）".into(),
                ));
                break;
            }
        }
        if download_started.load(Ordering::SeqCst)
            && now_millis().saturating_sub(last_activity.load(Ordering::SeqCst)) >= SILENT_TIMEOUT_MS
        {
            final_outcome = Some(SessionOutcome::Failed(
                "传输静默超时：连续 60s 无 HTTP 写出进展且未收到接收端 status".into(),
            ));
            break;
        }
        if tokio::time::Instant::now() >= accept_deadline
            && !ws_active.load(std::sync::atomic::Ordering::SeqCst)
        {
            final_outcome = Some(SessionOutcome::Failed(
                "等待接收端连接超时：接收端需连上热点后由互传 App 连接本机 WSS，\
                 手动连 WiFi 不会自动触发（请确认互传 App 处于接收界面）"
                    .into(),
            ));
            break;
        }

        tokio::select! {
            biased;
            done = done_rx.recv() => {
                final_outcome = Some(done.unwrap_or_else(|_| {
                    SessionOutcome::Failed("会话通道意外关闭".into())
                }));
                break;
            }
            _ = dl_rx.recv() => {
                status_deadline = Some(tokio::time::Instant::now() + STATUS_TIMEOUT);
                info!("[SEND] 下载已写完，等待接收端通过 WSS 回复 status（最多 10s）");
            }
            accepted = listener.accept() => {
                let (tcp, peer) = match accepted {
                    Ok((tcp, peer)) => {
                        // 关闭 Nagle：与接收端 wss.rs 一致，避免小 chunk 头/尾与 delayed ACK
                        // 相互等待造成吞吐骤降或停顿。
                        let _ = tcp.set_nodelay(true);
                        info!("[SEND] 收到 TCP 连接来自 {}", peer);
                        (tcp, peer)
                    }
                    Err(e) => return Err(e).context("accept 失败"),
                };
                let acceptor = acceptor.clone();
                let zip_data = zip_data.clone();
                let events = events.clone();
                let config = config.clone();
                let done_tx = done_tx.clone();
                let dl_tx = dl_tx.clone();
                let download_activity = last_activity.clone();
                let ws_activity = last_activity.clone();
                let ws_active = ws_active.clone();
                let ws_connected = ws_connected.clone();
                let ws_cleanup = ws_cleanup.clone();
                let download_started = download_started.clone();
                ws_tasks.push(tokio::spawn(async move {
                    let mut stream = match acceptor.accept(tcp).await {
                        Ok(s) => s,
                        Err(e) => {
                            warn!("[SEND] TLS 握手失败 ({peer}): {e}");
                            return;
                        }
                    };
                    let request = match read_http_request(&mut stream).await {
                        Ok(v) => v,
                        Err(e) => {
                            warn!("[SEND] HTTP 请求头读取失败: {e}");
                            return;
                        }
                    };
                    // ===== [CAP] 采集点：本机收到的 HTTP 请求头（接收端 WS 握手 / 下载请求）=====
                    info!("[CAP][SEND-HTTP-RECV] 接收端发来请求头:\n{}", request);
                    let first_line = request.lines().next().unwrap_or("");
                    info!("[SEND] HTTP {first_line}");
                    if first_line.starts_with("GET /websocket") {
                        ws_active.store(true, std::sync::atomic::Ordering::SeqCst);
                        ws_activity.store(now_millis(), Ordering::SeqCst);
                        if let Some(tx) = &ws_connected {
                            if !*tx.borrow() {
                                let _ = tx.send(true);
                            }
                        }
                        let outcome = match handle_ws(
                            &mut stream,
                            &request,
                            &config,
                            &events,
                            ws_cleanup,
                            download_started,
                            &ws_activity,
                        )
                        .await
                        {
                            Ok(o) => o,
                            Err(e) => {
                                warn!("[SEND] WS 会话失败: {e:#}");
                                SessionOutcome::Failed(format!("{e:#}"))
                            }
                        };
                        ws_active.store(false, std::sync::atomic::Ordering::SeqCst);
                        let _ = done_tx.send(outcome).await;
                    } else if first_line.contains("/download") {
                        download_started.store(true, std::sync::atomic::Ordering::SeqCst);
                        info!("[SEND] 接收端已发起下载（GET /download），30s 超时解除");
                        if let Err(e) = serve_download(
                            &mut stream,
                            &zip_data,
                            &events,
                            &config.cancel,
                            &download_activity,
                        )
                        .await
                        {
                            warn!("[SEND] 下载失败: {e:#}");
                            let _ = done_tx.send(SessionOutcome::Failed(format!("下载失败: {e:#}"))).await;
                        } else {
                            // HTTP 写完不代表接收完成，只开启 status 等待窗口；
                            // 不主动 shutdown，连接留给接收端按空闲策略关闭。
                            let _ = dl_tx.try_send(());
                        }
                    } else {
                        let resp = "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n";
                        let _ = stream.write_all(resp.as_bytes()).await;
                    }
                }));
            }
            _ = tokio::time::sleep(std::time::Duration::from_millis(250)) => {
                // 轮询取消标志（AtomicBool 不能直接 select）。
            }
        }
    }

    // 主循环已得出终态：中止所有残留的 WS 任务，避免终态后继续发送业务帧。
    for task in ws_tasks {
        task.abort();
    }
    if let Some(outcome) = final_outcome {
        emit_outcome(&events, outcome);
    }
    Ok(())
}

/// 一次性跑完整个发送会话（等价于 `prepare_session` + `run_session`）。
pub async fn serve_session(
    config: SenderConfig,
    events: async_channel::Sender<SenderEvent>,
) -> Result<()> {
    let prepared = prepare_session(&config).await?;
    run_session(prepared, config, events).await
}

/// 处理一条 WSS 连接：握手 + 状态机消息往返。
///
/// 返回最终结果；监听循环负责转换成对 UI 的事件。
async fn handle_ws(
    stream: &mut TlsStream,
    request: &str,
    config: &SenderConfig,
    events: &async_channel::Sender<SenderEvent>,
    cleanup_rx: Option<WsCleanupReceiver>,
    download_started: Arc<AtomicBool>,
    last_activity: &Arc<std::sync::atomic::AtomicU64>,
) -> Result<SessionOutcome> {
    ws_handshake(stream, request).await?;
    let _cleanup_active = cleanup_rx.as_ref().map(|c| c.activate());
    let mut protocol = SenderProtocol::new();
    if let Step::SendVersion { raw, .. } = protocol.start() {
        // ===== [CAP] 采集点：本机主动发出的第一条 WS 消息 =====
        info!("[CAP][SEND-WS-MSG] 本机发出: {raw}");
        info!("[CAP][SEND-WS-MSG] HEX={}", hex(raw.as_bytes()));
        write_text(stream, &raw).await?;
    }

    // 接收端并非 ACK sendRequest 就表示已确认下载：真正开始下载是发 GET /download。
    // 因此以 sendRequest 发出后 30s 内是否开始下载作为「对方无响应」的判定条件。
    const DOWNLOAD_START_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);
    let mut task_id: Option<String> = None;
    let mut request_sent_at: Option<tokio::time::Instant> = None;

    loop {
        // 兼容未接入 SendControl 的调用方：无清理通道时仍由 WS 任务自行发取消帧；
        // 发送服务路径由 SendControl::cleanup 发 UserRefuse 命令统一处理。
        if cleanup_rx.is_none() && config.cancel.load(Ordering::SeqCst) {
            if let Some(tid) = task_id.as_deref() {
                let raw = protocol.make_status(tid, 3, Some("user refuse"));
                info!("[CAP][SEND-WS-MSG] 用户取消，本机发出 status: {raw}");
                write_text(stream, &raw).await?;
            }
            let _ = stream.shutdown().await;
            return Ok(SessionOutcome::Cancelled);
        }

        if let Some(sent) = request_sent_at {
            if !download_started.load(Ordering::SeqCst)
                && sent.elapsed() >= DOWNLOAD_START_TIMEOUT
            {
                if let Some(tid) = task_id.as_deref() {
                    let raw = protocol.make_status(tid, 3, Some("no response"));
                    info!("[CAP][SEND-WS-MSG] 30s 内未开始下载，本机发出 status: {raw}");
                    let _ = write_text(stream, &raw).await;
                }
                let _ = stream.shutdown().await;
                return Ok(SessionOutcome::Rejected("no response".into()));
            }
        }
        let cleanup_select = cleanup_rx.clone();
        let frame = if let Some(rx) = cleanup_select {
            tokio::select! {
                biased;
                cmd = rx.recv() => {
                    match cmd {
                        Ok(WsCleanupCommand::UserRefuse { ack }) => {
                            if let Some(tid) = task_id.as_deref() {
                                let raw = protocol.make_status(tid, 3, Some("user refuse"));
                                info!("[CAP][SEND-WS-MSG] 清理：本机发出 status: {raw}");
                                if let Err(e) = write_text(stream, &raw).await {
                                    warn!("[SEND] 发送 user refuse 失败: {e:#}");
                                }
                            }
                            let _ = stream.shutdown().await;
                            let _ = ack.send(());
                            return Ok(SessionOutcome::Cancelled);
                        }
                        Err(_) => {
                            // 通道关闭 = 发送服务已经收尾，直接断开连接退出；
                            // 不能把 cleanup_rx 置 None 后 continue，否则会落回
                            // 「无清理通道 + cancel 开关」的遗留分支，发出假的 user refuse。
                            let _ = stream.shutdown().await;
                            return Ok(SessionOutcome::Cancelled);
                        }
                    }
                }
                frame = tokio::time::timeout(std::time::Duration::from_secs(1), read_frame(stream)) => frame,
            }
        } else {
            tokio::time::timeout(std::time::Duration::from_secs(1), read_frame(stream)).await
        };
        let (fin, opcode, payload) = match frame {
            Err(_) => continue, // 1s 轮询：检查取消/超时
            Ok(Ok(v)) => v,
            Ok(Err(e)) => {
                let _ = stream.shutdown().await;
                return Ok(SessionOutcome::Failed(format!("读取对端消息失败: {e:#}")));
            }
        };
        if opcode == 0x8 {
            let _ = stream.shutdown().await;
            return Ok(SessionOutcome::Failed("对端关闭了传输连接".into()));
        }
        if opcode != 0x1 && opcode != 0x0 || !fin {
            continue;
        }
        // ===== [CAP] 采集点：本机收到的 WS 帧（接收端 ACK / status）=====
        info!("[CAP][SEND-WS-FRAME] recv: opcode=0x{opcode:02x} fin={fin} len={} HEX={}", payload.len(), hex(&payload));
        let text = String::from_utf8_lossy(&payload).to_string();
        info!("[CAP][SEND-WS-MSG] 接收端发来文本: {text}");
        last_activity.store(now_millis(), Ordering::SeqCst);
        let parsed = mta_rs_core::parse_msg(&text);
        if let Some(m) = &parsed {
            info!("[CAP][SEND-WS-MSG] 解析: kind={} id={} name={}", m.kind, m.id, m.name);
        }
        info!("[SEND] << {text}");
        match protocol.on_msg(&text) {
            Step::ReadyForRequest => {
                let total: u64 = config
                    .files
                    .iter()
                    .map(|p| std::fs::metadata(p).map(|m| m.len()).unwrap_or(0))
                    .sum();
                let files: Vec<mta_rs_core::FileEntry> = config
                    .files
                    .iter()
                    .map(|p| mta_rs_core::FileEntry {
                        name: p.file_name().unwrap_or_default().to_string_lossy().to_string(),
                        size: std::fs::metadata(p).map(|m| m.len()).unwrap_or(0),
                        mime_type: "*/*".into(),
                    })
                    .collect();
                let req = SendRequest {
                    task_id: config.task_id.clone(),
                    id: config.task_id.clone(),
                    sender_id: config.sender_id.clone(),
                    sender_name: config.sender_name.clone(),
                    file_name: files.first().map(|f| f.name.clone()).unwrap_or_default(),
                    mime_type: "*/*".into(),
                    file_count: config.files.len() as u32,
                    total_size: total,
                    file: files,
                };
                let Step::SendRequest { raw, .. } = protocol.send_request(req) else {
                    return Err(anyhow!("状态机未产出 sendRequest"));
                };
                // ===== [CAP] 采集点：本机发出的 sendRequest =====
                info!("[CAP][SEND-WS-MSG] 本机发出 sendRequest: {raw}");
                info!("[CAP][SEND-WS-MSG] HEX={}", hex(raw.as_bytes()));
                write_text(stream, &raw).await?;
                last_activity.store(now_millis(), Ordering::SeqCst);
                task_id = Some(config.task_id.clone());
                request_sent_at = Some(tokio::time::Instant::now());
                let _ = events.try_send(SenderEvent::RequestSent);
            }
            Step::WaitForDownload => {
                info!("[SEND] sendRequest 已 ACK，等待接收端开始下载（30s 内未开始则判对方无响应）");
            }
            Step::AckUnknown { id, name } => {
                let ack = protocol.ack_for(id, &name);
                write_text(stream, &ack).await?;
                last_activity.store(now_millis(), Ordering::SeqCst);
            }
            Step::Done { state, reason } => {
                // 与真机一致：无论成败，都按对端 status 帧序号回 ack:<seq>:status。
                let ack = protocol.ack_for(parsed.as_ref().map(|m| m.id).unwrap_or(0), "status");
                if let Err(e) = write_text(stream, &ack).await {
                    warn!("[SEND] 回写 status ACK 失败: {e:#}");
                } else {
                    info!("[CAP][SEND-WS-MSG] 本机回写 status ACK: {ack}");
                }
                last_activity.store(now_millis(), Ordering::SeqCst);
                return Ok(match state {
                    State::Completed => SessionOutcome::Completed,
                    State::Rejected => SessionOutcome::Rejected(reason),
                    State::Incomplete => SessionOutcome::Incomplete,
                    _ => SessionOutcome::Failed(reason),
                });
            }
            Step::Ignore | Step::SendVersion { .. } | Step::SendRequest { .. } => {}
        }
    }
}

async fn write_text(stream: &mut TlsStream, raw: &str) -> Result<()> {
    stream
        .write_all(&make_frame(0x1, raw.as_bytes(), false))
        .await?;
    stream.flush().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_file(name: &str, data: &[u8]) -> PathBuf {
        let p = std::env::temp_dir().join(format!("mta-zip-{}-{name}", std::process::id()));
        std::fs::write(&p, data).unwrap();
        p
    }

    #[test]
    fn zip_store_produces_valid_stored_archive() {
        let a = tmp_file("a.txt", b"hello");
        let b = tmp_file("b.bin", b"\x00\x01\x02");
        let zip = zip_store(&[a.clone(), b.clone()]).unwrap();
        assert_eq!(&zip[..4], b"PK\x03\x04");
        // 用系统 unzip 验证（与接收方一致）
        let path = std::env::temp_dir().join(format!("mta-zip-{}.zip", std::process::id()));
        std::fs::write(&path, &zip).unwrap();
        let out = std::process::Command::new("unzip")
            .arg("-t").arg(&path).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let _ = std::fs::remove_file(&a);
        let _ = std::fs::remove_file(&b);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn zip_store_sets_utf8_flag_for_chinese_names() {
        // tmp_file 会在 basename 前加 `mta-zip-<pid>-` 前缀；从磁盘实际名字取期望值。
        let f = tmp_file("锤子手机图标包风格PDF图标生成.png", b"png-data");
        let name = f.file_name().unwrap().to_string_lossy().to_string();
        let zip = zip_store(&[f.clone()]).unwrap();
        // local header 与 central directory 的 flags 都必须置 bit11。
        assert_eq!(&zip[6..8], &ZIP_FLAG_UTF8.to_le_bytes());
        let cd = zip.windows(4).position(|w| w == b"PK\x01\x02").unwrap();
        assert_eq!(&zip[cd + 8..cd + 10], &ZIP_FLAG_UTF8.to_le_bytes());

        // Python zipfile 严格按 bit11 解码文件名：不置位会得到乱码。
        let path = std::env::temp_dir().join(format!("mta-zip-utf8-{}.zip", std::process::id()));
        std::fs::write(&path, &zip).unwrap();
        let script = format!(
            "import sys,zipfile; z=zipfile.ZipFile(sys.argv[1]); print(z.namelist()[0])",
        );
        let out = std::process::Command::new("python3")
            .arg("-c").arg(&script).arg(&path).output().unwrap();
        let listed = String::from_utf8_lossy(&out.stdout).trim().to_string();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        assert_eq!(listed, format!("1/{name}"), "严格按 UTF-8 标志位解码应为中文名");
        let _ = std::fs::remove_file(&f);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn crc32_matches_known_value() {
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
    }

    #[tokio::test]
    async fn wss_https_end_to_end() {
        use crate::wsframe::{make_frame, read_frame};
        use mta_rs_core::parse_msg;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpStream;
        use tokio_rustls::rustls::{ClientConfig, DigitallySignedStruct, SignatureScheme};
        use tokio_rustls::rustls::client::danger::{
            HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier,
        };
        use tokio_rustls::rustls::pki_types::{CertificateDer, ServerName, UnixTime};
        use tokio_rustls::TlsConnector;

        #[derive(Debug)]
        struct NoVerify;
        impl ServerCertVerifier for NoVerify {
            fn verify_server_cert(
                &self, _: &CertificateDer<'_>, _: &[CertificateDer<'_>],
                _: &ServerName<'_>, _: &[u8], _: UnixTime,
            ) -> Result<ServerCertVerified, tokio_rustls::rustls::Error> {
                Ok(ServerCertVerified::assertion())
            }
            fn verify_tls12_signature(
                &self, _: &[u8], _: &CertificateDer<'_>, _: &DigitallySignedStruct,
            ) -> Result<HandshakeSignatureValid, tokio_rustls::rustls::Error> {
                Ok(HandshakeSignatureValid::assertion())
            }
            fn verify_tls13_signature(
                &self, _: &[u8], _: &CertificateDer<'_>, _: &DigitallySignedStruct,
            ) -> Result<HandshakeSignatureValid, tokio_rustls::rustls::Error> {
                Ok(HandshakeSignatureValid::assertion())
            }
            fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
                tokio_rustls::rustls::crypto::aws_lc_rs::default_provider()
                    .signature_verification_algorithms
                    .supported_schemes()
            }
        }

        let file = tmp_file("e2e.txt", b"hello mta");
        let (tx, rx) = async_channel::unbounded();
        // 绑定一个端口后立即释放，避开并发测试抢占。
        let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let test_port = probe.local_addr().unwrap().port();
        drop(probe);
        // 给其它测试一点时间释放端口。
        std::thread::sleep(std::time::Duration::from_millis(100));
        let cfg = SenderConfig {
            task_id: "e2e-task".into(),
            sender_id: "device-uuid-hex".into(),
            files: vec![file.clone()],
            sender_name: "test-host".into(),
            bind: "127.0.0.1".into(),
            port: test_port,
            cancel: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        };
        let server = tokio::spawn(async move {
            // serve_session 只返回连接循环；测试里直接驱动直到超时。
            let _ = crate::sender_transport::serve_session(cfg, tx).await;
        });
        // 等端口上报
        let port = loop {
            match tokio::time::timeout(std::time::Duration::from_millis(200), rx.recv()).await {
                Ok(Ok(SenderEvent::Started { port })) => break port,
                Ok(Ok(_)) => continue,
                _ => panic!("未收到端口事件"),
            }
        };

        let provider = Arc::new(tokio_rustls::rustls::crypto::aws_lc_rs::default_provider());
        let cfg = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions().unwrap()
            .dangerous().with_custom_certificate_verifier(Arc::new(NoVerify))
            .with_no_client_auth();
        let connector = TlsConnector::from(Arc::new(cfg));
        let name = ServerName::try_from("localhost").unwrap();

        // 1) WSS 连接
        let tcp = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let mut ws = connector.connect(name.clone(), tcp).await.unwrap();
        ws.write_all(b"GET /websocket HTTP/1.1\r\nHost: localhost\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n").await.unwrap();
        let mut head = vec![0u8; 1024];
        let n = ws.read(&mut head).await.unwrap();
        assert!(String::from_utf8_lossy(&head[..n]).starts_with("HTTP/1.1 101"));

        let (_, _, payload) = read_frame(&mut ws).await.unwrap();
        let m = parse_msg(&String::from_utf8_lossy(&payload)).unwrap();
        assert_eq!(m.name, "versionNegotiation");
        ws.write_all(&make_frame(0x1, b"ack:0:versionNegotiation?{\"version\":1,\"threadLimit\":5}", true)).await.unwrap();
        let (_, _, payload) = read_frame(&mut ws).await.unwrap();
        let m = parse_msg(&String::from_utf8_lossy(&payload)).unwrap();
        assert_eq!(m.name, "sendRequest");
        ws.write_all(&make_frame(0x1, b"ack:1:sendRequest", true)).await.unwrap();

        // 2) HTTPS 下载（新连接）
        let tcp2 = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let mut dl = connector.connect(name, tcp2).await.unwrap();
        dl.write_all(b"GET /download?taskId=e2e-task HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n").await.unwrap();
        let mut body = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            match dl.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(n) => body.extend_from_slice(&buf[..n]),
            }
        }
        let text = String::from_utf8_lossy(&body);
        assert!(text.starts_with("HTTP/1.1 200"), "{}", &text[..text.len().min(200)]);
        let zip_at = body.windows(4).position(|w| w == b"PK\x03\x04").unwrap();
        assert_eq!(&body[zip_at..zip_at + 4], b"PK\x03\x04");

        // 3) status 完成
        ws.write_all(&make_frame(0x1, b"action:100:status?{\"taskId\":\"e2e-task\",\"type\":1,\"reason\":\"ok\"}", true)).await.unwrap();
        let done = tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                match rx.recv().await {
                    Ok(SenderEvent::Completed) => return true,
                    Ok(_) => continue,
                    Err(_) => return false,
                }
            }
        }).await.unwrap_or(false);
        assert!(done, "未收到 Completed 事件");
        server.abort();
        let _ = std::fs::remove_file(&file);
    }

    #[test]
    fn ws_accept_is_rfc6455_example() {
        assert_eq!(
            ws_accept("dGhlIHNhbXBsZSBub25jZQ=="),
            "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
        );
    }
}
