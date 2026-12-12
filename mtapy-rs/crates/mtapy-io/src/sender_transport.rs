//! 发送方传输层：自签 TLS + WSS `/websocket` + HTTPS `/download`。
//!
//! 流程（与 mtapy 上游序列图一致）：
//! 1. 本机生成自签证书，监听随机端口；
//! 2. 手机连上 P2P 热点后连 `wss://<本机IP>:<port>/websocket`；
//! 3. 本机主动发 `action:0:versionNegotiation`、`action:1:sendRequest`；
//! 4. 手机 ACK 后发 `GET /download?taskId=X`，本机流式回 ZIP_STORED；
//! 5. 手机发 `action:<n>:status`，本机回 ACK 并结束会话。

use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{anyhow, Context, Result};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer};
use tokio_rustls::rustls::ServerConfig;
use tokio_rustls::TlsAcceptor;
use tracing::{info, warn};

use mtapy_core::sender::{SenderProtocol, State, Step};
use mtapy_core::SendRequest;

use crate::capture::{hex, hexdump, json_fields};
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
    /// 监听端口（必须和写进 P2pInfo 给手机的端口一致）。
    pub port: u16,
}

/// 会话事件：上报 UI（进度/完成/失败）。
#[derive(Debug, Clone)]
pub enum SenderEvent {
    Started { port: u16 },
    RequestSent,
    Progress { transferred: u64, total: u64 },
    Completed,
    Rejected { reason: String },
    Failed { reason: String },
}

// ==================== 自签证书 ====================

fn tls_config() -> Result<ServerConfig> {
    let cert = rcgen::generate_simple_self_signed(vec![
        "mta-linux".to_string(),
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
        out.extend_from_slice(&0u16.to_le_bytes()); // flags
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
        central.extend_from_slice(&0u16.to_le_bytes());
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
    let key = request
        .lines()
        .find_map(|l| l.strip_prefix("Sec-WebSocket-Key:"))
        .map(|s| s.trim().to_string())
        .ok_or_else(|| anyhow!("缺少 Sec-WebSocket-Key"))?;
    // RFC6455 规定 accept = base64(sha1(key + GUID))，手机端多数不校验，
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

async fn serve_download(stream: &mut TlsStream, zip_data: &[u8], events: &async_channel::Sender<SenderEvent>) -> Result<()> {
    let total = zip_data.len();
    let header = format!(
        "HTTP/1.1 200 OK\r\n\
         Content-Type: application/zip\r\n\
         Content-Length: {total}\r\n\
         Connection: close\r\n\r\n"
    );
    // ===== [CAP] 采集点：本机发出的 HTTP 下载响应头 + ZIP 字节 =====
    info!("[CAP][SEND-HTTP-HEAD] 本机发出下载响应头:\n{}", header);
    info!("[CAP][SEND-ZIP] 打包 ZIP 共 {} 字节，前 512 字节 hexdump:\n{}", total, hexdump(&zip_data[..total.min(512)], 32));
    stream.write_all(header.as_bytes()).await?;
    let mut sent = 0usize;
    while sent < total {
        let n = stream.write(&zip_data[sent..]).await?;
        if n == 0 {
            return Err(anyhow!("下载连接被对端关闭"));
        }
        sent += n;
        let _ = events.try_send(SenderEvent::Progress {
            transferred: sent as u64,
            total: total as u64,
        });
    }
    stream.flush().await?;
    Ok(())
}

// ==================== 会话主流程 ====================

/// 运行一次发送会话：监听 → 多连接（WS + HTTPS 下载）→ 协议握手 → 收 status。
pub async fn serve_session(
    config: SenderConfig,
    events: async_channel::Sender<SenderEvent>,
) -> Result<()> {
    let zip_data = Arc::new(zip_store(&config.files)?);
    // 监听所有接口，避免手机连到热点后拿到 10.42.0.x 地址却连不上绑定在单一 IP 的端口。
    let listener = TcpListener::bind(format!("0.0.0.0:{}", config.port))
        .await
        .context(format!("监听 P2P 端口 0.0.0.0:{} 失败", config.port))?;
    let port = listener.local_addr()?.port();
    let _ = events.try_send(SenderEvent::Started { port });
    info!("[SEND] 监听 0.0.0.0:{}（P2P 网卡 {}）等待手机连接", port, config.bind);

    let acceptor = Arc::new(TlsAcceptor::from(Arc::new(tls_config()?)));
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(180);
    loop {
        if tokio::time::Instant::now() > deadline {
            break;
        }
        let (tcp, peer) = match tokio::time::timeout(
            std::time::Duration::from_secs(120),
            listener.accept(),
        )
        .await
        {
            Ok(Ok(v)) => {
                info!("[SEND] 收到 TCP 连接来自 {}", v.1);
                v
            }
            Ok(Err(e)) => return Err(e).context("accept 失败"),
            Err(_) => {
                return Err(anyhow!(
                    "等待手机连接超时：手机需连上热点后由互传 App 连接本机 WSS，\
                     手动连 WiFi 不会自动触发（请确认互传 App 处于接收界面）"
                ))
            }
        };
        let acceptor = acceptor.clone();
        let zip_data = zip_data.clone();
        let events = events.clone();
        let config = config.clone();
        tokio::spawn(async move {
            let mut stream = match acceptor.accept(tcp).await {
                Ok(s) => s,
                Err(e) => {
                    warn!("[SEND] TLS 握手失败 ({peer}): {e}");
                    return;
                }
            };
            let request = match read_http_request(&mut stream).await {
                Ok(r) => r,
                Err(e) => {
                    warn!("[SEND] HTTP 请求头读取失败: {e}");
                    return;
                }
            };
            // ===== [CAP] 采集点：本机收到的 HTTP 请求头（手机 WS 握手 / 下载请求）=====
            info!("[CAP][SEND-HTTP-RECV] 手机发来请求头:\n{}", request);
            let first_line = request.lines().next().unwrap_or("");
            info!("[SEND] HTTP {first_line}");
            if first_line.starts_with("GET /websocket") {
                if let Err(e) = handle_ws(&mut stream, &request, &config, &events).await {
                    warn!("[SEND] WS 会话失败: {e:#}");
                    let _ = events.try_send(SenderEvent::Failed { reason: format!("{e:#}") });
                }
            } else if first_line.contains("/download") {
                if let Err(e) = serve_download(&mut stream, &zip_data, &events).await {
                    warn!("[SEND] 下载失败: {e:#}");
                }
            } else {
                let resp = "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n";
                let _ = stream.write_all(resp.as_bytes()).await;
            }
        });
        // 会话结束由 WS 任务通过 events 通知；这里简单地在收到 Completed/Rejected/Failed
        // 后停止接受新连接（由 UI 层读取 events 决定）。为简化，单次传输只接受首个
        // WS + 首个下载连接后立即返回由上层控制。
    }
    Ok(())
}

/// 处理一条 WSS 连接：握手 + 状态机消息往返。
async fn handle_ws(
    stream: &mut TlsStream,
    request: &str,
    config: &SenderConfig,
    events: &async_channel::Sender<SenderEvent>,
) -> Result<()> {
    ws_handshake(stream, request).await?;
    let mut protocol = SenderProtocol::new();
    if let Step::SendVersion { raw, .. } = protocol.start() {
        // ===== [CAP] 采集点：本机主动发出的第一条 WS 消息 =====
        info!("[CAP][SEND-WS-MSG] 本机发出: {raw}");
        info!("[CAP][SEND-WS-MSG] HEX={}", hex(raw.as_bytes()));
        if let Some(v) = mtapy_core::parse_msg(&raw).and_then(|m| m.payload) {
            info!("[CAP][SEND-WS-MSG] payload 全部字段(含未知):\n{}", json_fields(&v));
        }
        stream.write_all(&make_frame(0x1, raw.as_bytes(), false)).await?;
        stream.flush().await?;
    }
    loop {
        let (fin, opcode, payload) = tokio::time::timeout(
            std::time::Duration::from_secs(60),
            read_frame(stream),
        )
        .await
        .map_err(|_| anyhow!("等待对端消息超时"))??;
        if opcode == 0x8 {
            break;
        }
        if opcode != 0x1 && opcode != 0x0 || !fin {
            continue;
        }
        // ===== [CAP] 采集点：本机收到的 WS 帧（手机 ACK / status）=====
        info!("[CAP][SEND-WS-FRAME] recv: opcode=0x{opcode:02x} fin={fin} len={} HEX={}", payload.len(), hex(&payload));
        let text = String::from_utf8_lossy(&payload).to_string();
        info!("[CAP][SEND-WS-MSG] 手机发来文本: {text}");
        if let Some(m) = mtapy_core::parse_msg(&text) {
            info!("[CAP][SEND-WS-MSG] 解析: kind={} id={} name={}", m.kind, m.id, m.name);
            if let Some(v) = &m.payload {
                info!("[CAP][SEND-WS-MSG] payload 全部字段(含未知):\n{}", json_fields(v));
            }
        }
        info!("[SEND] << {text}");
        match protocol.on_msg(&text) {
            Step::ReadyForRequest => {
                let total: u64 = config
                    .files
                    .iter()
                    .map(|p| std::fs::metadata(p).map(|m| m.len()).unwrap_or(0))
                    .sum();
                let files: Vec<mtapy_core::FileEntry> = config
                    .files
                    .iter()
                    .map(|p| mtapy_core::FileEntry {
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
                if let Some(v) = mtapy_core::parse_msg(&raw).and_then(|m| m.payload) {
                    info!("[CAP][SEND-WS-MSG] payload 全部字段(含未知):\n{}", json_fields(&v));
                }
                stream.write_all(&make_frame(0x1, raw.as_bytes(), false)).await?;
                stream.flush().await?;
                let _ = events.try_send(SenderEvent::RequestSent);
            }
            Step::WaitForDownload => info!("[SEND] sendRequest 已 ACK，等待手机下载"),
            Step::AckUnknown { id, name } => {
                let ack = protocol.ack_for(id, &name);
                stream.write_all(&make_frame(0x1, ack.as_bytes(), false)).await?;
                stream.flush().await?;
            }
            Step::Done { state, reason } => {
                let _ = events.try_send(match state {
                    State::Completed => SenderEvent::Completed,
                    State::Rejected => SenderEvent::Rejected { reason },
                    _ => SenderEvent::Failed { reason },
                });
                break;
            }
            Step::Ignore | Step::SendVersion { .. } | Step::SendRequest { .. } => {}
        }
    }
    let _ = stream.shutdown().await;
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
    fn crc32_matches_known_value() {
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
    }

    #[tokio::test]
    async fn wss_https_end_to_end() {
        use crate::wsframe::{make_frame, read_frame};
        use mtapy_core::parse_msg;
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
