//! WSS（自签证书）→ 下载 ZIP → 解压。
//!
//! 消息格式 `type:id:name?json`；接收方只应答，不主动发。
//! 流程：发送端 `versionNegotiation` → ack；`sendRequest` → ack + 下载 +
//! `action:<n>:status?{...}`。

use anyhow::{anyhow, Context, Result};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, SignatureScheme};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use tracing::{info, warn};

use mta_rs_core::{
    ack, cat_share_text_of, files_of, next_frame_id, parse_msg, status_msg, status_msg_incomplete,
    status_msg_typed, status_of, task_id_of, version_ack, P2pInfo, PROTOCOL_VERSION,
    STATUS_USER_REFUSE,
};

use crate::events::{FileMeta, SessionCtl, SessionEvent};
use crate::capture::{hex, hexdump, json_fields, printable};
use crate::wsframe::{make_frame, rand_bytes, read_frame};

type TlsStream = tokio_rustls::client::TlsStream<TcpStream>;

// ==================== TLS（不校验证书） ====================

#[derive(Debug)]
struct NoVerify {
    provider: Arc<rustls::crypto::CryptoProvider>,
}

impl ServerCertVerifier for NoVerify {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

fn tls_config() -> Arc<rustls::ClientConfig> {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let cfg = rustls::ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .expect("TLS 协议版本")
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(NoVerify { provider }))
        .with_no_client_auth();
    Arc::new(cfg)
}

async fn tls_connect(host: &str, port: u16) -> Result<TlsStream> {
    let tcp = tokio::time::timeout(
        Duration::from_secs(6),
        TcpStream::connect((host, port)),
    )
    .await
    .map_err(|_| anyhow!("TCP 连接 {host}:{port} 超时"))?
    .with_context(|| format!("TCP 连接 {host}:{port} 失败"))?;
    let _ = tcp.set_nodelay(true);
    let name = ServerName::try_from(host.to_string())
        .map_err(|_| anyhow!("非法主机名: {host}"))?;
    let stream = TlsConnector::from(tls_config())
        .connect(name, tcp)
        .await
        .context("TLS 握手失败")?;
    Ok(stream)
}

// ==================== WebSocket ====================

fn b64(data: &[u8]) -> String {
    const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32;
        out.push(T[((n >> 18) & 63) as usize] as char);
        out.push(T[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 { T[((n >> 6) & 63) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { T[(n & 63) as usize] as char } else { '=' });
    }
    out
}

struct Ws {
    stream: TlsStream,
}

impl Ws {
    async fn connect(host: &str, port: u16) -> Result<Self> {
        let mut stream = tls_connect(host, port).await?;
        let key = b64(&rand_bytes(16));
        let req = format!(
            "GET /websocket HTTP/1.1\r\nHost: {host}:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n"
        );
        stream.write_all(req.as_bytes()).await?;
        stream.flush().await?;

        let mut buf = Vec::new();
        let mut byte = [0u8; 1];
        while buf.len() < 32768 {
            let n = stream.read(&mut byte).await?;
            if n == 0 {
                return Err(anyhow!("WebSocket 握手时连接被关闭"));
            }
            buf.push(byte[0]);
            if buf.ends_with(b"\r\n\r\n") {
                break;
            }
        }
        let head = String::from_utf8_lossy(&buf).to_string();
        // ===== [CAP] 采集点：WebSocket 握手响应头（含全部字段）=====
        info!("[CAP][WS-HANDSHAKE] 发送端返回的响应头(原始):\n{}", head);
        if !head.starts_with("HTTP/1.1 101") && !head.starts_with("HTTP/1.0 101") {
            return Err(anyhow!(
                "WebSocket 握手失败: {}",
                head.lines().next().unwrap_or("")
            ));
        }
        Ok(Ws { stream })
    }

    async fn send_text(&mut self, text: &str) -> Result<()> {
        let frame = make_frame(0x1, text.as_bytes(), true);
        self.stream.write_all(&frame).await?;
        self.stream.flush().await?;
        Ok(())
    }

    async fn recv_text(&mut self) -> Result<Option<String>> {
        let mut text_buf: Vec<u8> = Vec::new();
        loop {
            let (fin, opcode, payload) = read_frame(&mut self.stream).await?;
            // ===== [CAP] 采集点：WebSocket 原始帧（已解 mask 的 payload）=====
            info!(
                "[CAP][WS-FRAME] recv: opcode=0x{opcode:02x} fin={fin} len={} HEX={}",
                payload.len(),
                hex(&payload)
            );
            match opcode {
                0x1 => {
                    text_buf.extend_from_slice(&payload);
                    if fin {
                        return Ok(Some(String::from_utf8_lossy(&text_buf).to_string()));
                    }
                }
                0x0 => {
                    text_buf.extend_from_slice(&payload);
                    if fin {
                        return Ok(Some(String::from_utf8_lossy(&text_buf).to_string()));
                    }
                }
                0x2 => {
                    if fin {
                        return Ok(Some(String::from_utf8_lossy(&payload).to_string()));
                    }
                }
                0x8 => {
                    info!("[CAP][WS-FRAME] close 帧 payload = {}", printable(&payload));
                    return Ok(None);
                }
                0x9 => {
                    info!("[CAP][WS-FRAME] ping 帧 payload = {}", printable(&payload));
                    let pong = make_frame(0xA, &payload, true);
                    self.stream.write_all(&pong).await?;
                    self.stream.flush().await?;
                }
                0xA => {
                    info!("[CAP][WS-FRAME] pong 帧 payload = {}", printable(&payload));
                }
                _ => {
                    info!("[CAP][WS-FRAME] 未知 opcode=0x{opcode:02x} payload = {}", hex(&payload));
                }
            }
        }
    }

    async fn close(mut self) {
        let frame = make_frame(0x8, &[], true);
        let _ = self.stream.write_all(&frame).await;
        let _ = self.stream.flush().await;
        let _ = self.stream.shutdown().await;
    }
}

// ==================== 下载 ====================

async fn http_get(
    host: &str,
    port: u16,
    path: &str,
    expected_total: u64,
    mut on_progress: impl FnMut(u64, u64),
    should_cancel: impl Fn() -> bool,
) -> Result<Vec<u8>> {
    let mut s = tls_connect(host, port).await?;
    let req = format!(
        "GET {path} HTTP/1.1\r\nHost: {host}:{port}\r\nConnection: close\r\n\r\n"
    );
    info!("[HTTP] GET {path} -> {host}:{port}");
    s.write_all(req.as_bytes()).await?;
    s.flush().await?;

    // 先读到响应头结束，再按 Content-Length / chunked 读 body。
    let mut buf = Vec::new();
    let mut chunk = [0u8; 8192];
    let head_end = loop {
        let n = s.read(&mut chunk).await?;
        if n == 0 {
            return Err(anyhow!("HTTP 响应头不完整"));
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos;
        }
        if buf.len() > 65536 {
            return Err(anyhow!("HTTP 响应头过大"));
        }
    };

    let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
    // ===== [CAP] 采集点：HTTP 下载响应头（含全部字段/未知字段）=====
    info!("[CAP][HTTP-HEAD] 下载响应头(原始):\n{}", head);
    let mut body = buf[head_end + 4..].to_vec();

    let status_line = head.lines().next().unwrap_or("");
    if !status_line.contains(" 200") {
        return Err(anyhow!("HTTP 下载失败: {status_line}"));
    }

    let lower = head.to_lowercase();
    let chunked = lower
        .lines()
        .any(|l| l.starts_with("transfer-encoding:") && l.contains("chunked"));
    let content_len = lower
        .lines()
        .find_map(|l| l.strip_prefix("content-length:"))
        .and_then(|v| v.trim().parse::<usize>().ok());

    // 统一分块读取：每块检查取消标志并上报进度（chunked 的原始字节数近似进度）。
    // 进度分母优先用 HTTP content-length；缺失时用 sendRequest 的 totalSize 兜底。
    let total = content_len
        .map(|n| n as u64)
        .filter(|&n| n > 0)
        .unwrap_or(expected_total);
    loop {
        if should_cancel() {
            return Err(anyhow!("用户取消接收"));
        }
        let got = tokio::time::timeout(Duration::from_secs(180), s.read(&mut chunk))
            .await
            .map_err(|_| anyhow!("下载 body 超时（已收 {} 字节）", body.len()))??;
        if got == 0 {
            // EOF：对端正常关闭（魅族带 content-length + connection: close）。
            break;
        }
        body.extend_from_slice(&chunk[..got]);
        let shown = body.len().min(if total > 0 { total as usize } else { usize::MAX }) as u64;
        on_progress(shown, total);

        // chunked 流没有 content-length、也不保证 connection: close（红米即如此）：
        // 不能傻等 EOF（对端 WiFi 掉线后 EOF 永远不来 → 阻塞到超时判失败）。
        // 每读一块就按真实 chunk 边界试解码；能解到终止块（size==0）即说明数据收齐，
        // 立即结束读循环。用完整解码而非裸搜 "0\r\n\r\n"，避免图片等二进制数据里
        // 恰好出现该字节序列导致误判、把文件提前截断。
        if chunked && decode_chunked(&body).is_ok() {
            info!("[CAP][HTTP-BODY] chunked 传输结束（解到终止块），停止读取（不再等 TCP close；数据是否收齐由 fileCount + totalSize 判定）");
            break;
        }
    }
    if !chunked {
        if let Some(n) = content_len {
            body.truncate(n);
        }
    }

    info!("[CAP][HTTP-BODY] 下载 body 共 {} 字节（chunked={chunked}）", body.len());
    // ZIP 可能有几 MB，只打印前 512 字节的 hexdump；完整 ZIP 已落盘。
    info!(
        "[CAP][HTTP-BODY] 前 512 字节 hexdump:\n{}",
        hexdump(&body[..body.len().min(512)], 32)
    );
    if chunked {
        let decoded = decode_chunked(&body)?;
        info!("[CAP][HTTP-BODY] chunked 解码后 {} 字节", decoded.len());
        Ok(decoded)
    } else {
        Ok(body)
    }
}

fn decode_chunked(mut data: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let line_end = data
            .windows(2)
            .position(|w| w == b"\r\n")
            .ok_or_else(|| anyhow!("chunk 头不完整"))?;
        let line = String::from_utf8_lossy(&data[..line_end]).to_string();
        let size_str = line.split(';').next().unwrap_or("0").trim();
        let size = usize::from_str_radix(size_str, 16).map_err(|_| anyhow!("chunk 长度非法"))?;
        data = &data[line_end + 2..];
        if size == 0 {
            break;
        }
        if data.len() < size + 2 {
            return Err(anyhow!("chunk 数据不完整"));
        }
        out.extend_from_slice(&data[..size]);
        data = &data[size + 2..];
    }
    Ok(out)
}

fn save_and_unzip(
    zip_data: &[u8],
    task_id: &str,
    out_dir: &Path,
    expected: &[(String, u64)],
) -> Result<Vec<std::path::PathBuf>> {
    std::fs::create_dir_all(out_dir)?;
    let safe = sanitize(task_id);
    let zip_path = out_dir.join(format!("{safe}.zip"));
    std::fs::write(&zip_path, zip_data)?;
    let tmp = out_dir.join(format!(".mta_tmp_{safe}"));

    // 1) unzip 原样
    let mut best = extract_with("unzip", &zip_path, &tmp);
    let mut used = "unzip";

    // 2) 结果不达标 → 7z（对 streaming zip / 偏移怪异的 zip 更宽容）
    if !good_enough(&best, expected) {
        let alt = extract_with_7z(&zip_path, &tmp);
        if score(&alt, expected) > score(&best, expected) {
            info!("[ZIP] 改用 7z 解压（unzip 结果不完整）");
            best = alt;
            used = "7z";
        }
    }

    // 3) 还不行 → 修 EOCD 偏移再用 unzip
    if !good_enough(&best, expected) {
        let fixed = normalize_zip(zip_data);
        if fixed != zip_data {
            info!("[ZIP] 修正中央目录偏移后重试");
            std::fs::write(&zip_path, &fixed)?;
            let alt = extract_with("unzip", &zip_path, &tmp);
            if score(&alt, expected) > score(&best, expected) {
                best = alt;
                used = "unzip(fixed)";
            }
        }
    }

    if best.is_empty() {
        return Err(anyhow!(
            "解压失败（unzip/7z 都没解出文件），zip 保留在 {}",
            zip_path.display()
        ));
    }

    let bad = mismatch_count(&best, expected);
    if bad > 0 {
        warn!(
            "[ZIP] 用 {used} 解出 {} 个文件，其中 {bad} 个大小不符（zip 保留在 {}）",
            best.len(),
            zip_path.display()
        );
    } else {
        info!("[ZIP] 用 {used} 解出 {} 个文件", best.len());
    }

    let mut saved = Vec::new();
    for (path, size) in best {
        let target = unique_path(out_dir, &path.file_name().unwrap_or_default());
        std::fs::rename(&path, &target)?;
        info!("[ZIP] 解出 {} ({} 字节)", target.display(), size);
        saved.push(target);
    }

    let _ = std::fs::remove_dir_all(&tmp);
    if bad == 0 {
        let _ = std::fs::remove_file(&zip_path);
    }
    Ok(saved)
}

fn extract_with(tool: &str, zip_path: &Path, tmp: &Path) -> Vec<(std::path::PathBuf, u64)> {
    let _ = std::fs::remove_dir_all(tmp);
    if std::fs::create_dir_all(tmp).is_err() {
        return Vec::new();
    }
    let out = match tool {
        "unzip" => std::process::Command::new("unzip")
            .arg("-o")
            .arg("-j")
            .arg(zip_path)
            .arg("-d")
            .arg(tmp)
            .output(),
        _ => return Vec::new(),
    };
    match out {
        Ok(o) => {
            if !o.status.success() {
                warn!(
                    "[ZIP] unzip 退出码 {:?}: {}",
                    o.status.code(),
                    String::from_utf8_lossy(&o.stderr).trim().replace('\n', " ")
                );
            }
            list_files(tmp)
        }
        Err(e) => {
            warn!("[ZIP] 调用 unzip 失败: {e}");
            Vec::new()
        }
    }
}

fn extract_with_7z(zip_path: &Path, tmp: &Path) -> Vec<(std::path::PathBuf, u64)> {
    let _ = std::fs::remove_dir_all(tmp);
    if std::fs::create_dir_all(tmp).is_err() {
        return Vec::new();
    }
    let out = std::process::Command::new("7z")
        .arg("e")
        .arg("-y")
        .arg(format!("-o{}", tmp.display()))
        .arg(zip_path)
        .output();
    match out {
        Ok(o) => {
            if !o.status.success() {
                warn!(
                    "[ZIP] 7z 退出码 {:?}: {}",
                    o.status.code(),
                    String::from_utf8_lossy(&o.stderr).trim().replace('\n', " ")
                );
            }
            list_files(tmp)
        }
        Err(e) => {
            warn!("[ZIP] 调用 7z 失败: {e}");
            Vec::new()
        }
    }
}

fn list_files(dir: &Path) -> Vec<(std::path::PathBuf, u64)> {
    std::fs::read_dir(dir)
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .filter(|e| e.file_type().map(|t| t.is_file()).unwrap_or(false))
                .map(|e| {
                    let size = e.metadata().map(|m| m.len()).unwrap_or(0);
                    (e.path(), size)
                })
                .collect()
        })
        .unwrap_or_default()
}

fn score(files: &[(std::path::PathBuf, u64)], expected: &[(String, u64)]) -> usize {
    if expected.is_empty() {
        return files.iter().filter(|(_, sz)| *sz > 0).count();
    }
    files
        .iter()
        .filter(|(p, sz)| {
            let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
                return false;
            };
            expected
                .iter()
                .any(|(en, es)| en == name && (es == sz || *es == 0))
        })
        .count()
}

fn good_enough(files: &[(std::path::PathBuf, u64)], expected: &[(String, u64)]) -> bool {
    if files.is_empty() {
        return false;
    }
    if expected.is_empty() {
        return files.iter().all(|(_, sz)| *sz > 0);
    }
    score(files, expected) >= expected.len() && files.iter().all(|(_, sz)| *sz > 0)
}

fn mismatch_count(files: &[(std::path::PathBuf, u64)], expected: &[(String, u64)]) -> usize {
    if expected.is_empty() {
        return files.iter().filter(|(_, sz)| *sz == 0).count();
    }
    files
        .iter()
        .filter(|(p, sz)| {
            let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
                return true;
            };
            match expected.iter().find(|(en, _)| en == name) {
                Some((_, want)) => *want > 0 && want != sz,
                None => false,
            }
        })
        .count()
}

/// 发送端生成的 zip 有时 EOCD 里的“中央目录偏移”不对，
/// 按 EOCD 的 cd_size 反推真实偏移并修正（最后手段）。
fn normalize_zip(zip: &[u8]) -> Vec<u8> {
    let mut d = zip.to_vec();
    let Some(idx) = (0..d.len().saturating_sub(3))
        .rev()
        .find(|&i| d[i..i + 4] == *b"PK\x05\x06")
    else {
        return d;
    };
    if idx + 22 > d.len() {
        return d;
    }
    let cd_size = u32::from_le_bytes([d[idx + 12], d[idx + 13], d[idx + 14], d[idx + 15]]) as usize;
    let cd_off = u32::from_le_bytes([d[idx + 16], d[idx + 17], d[idx + 18], d[idx + 19]]) as usize;
    if cd_size == 0 || cd_size == 0xFFFF_FFFF || cd_size > idx {
        return d;
    }
    let real_start = idx - cd_size;
    if real_start + 4 <= d.len()
        && d[real_start..real_start + 4] == *b"PK\x01\x02"
        && cd_off != real_start
    {
        info!("[ZIP] 修正中央目录偏移: {cd_off} -> {real_start}");
        d[idx + 16..idx + 20].copy_from_slice(&(real_start as u32).to_le_bytes());
    }
    d
}

/// 目标目录重名时生成 `name_1.ext`、`name_2.ext`。
fn unique_path(dir: &Path, file_name: &std::ffi::OsStr) -> std::path::PathBuf {
    let candidate = dir.join(file_name);
    if !candidate.exists() {
        return candidate;
    }
    let name = Path::new(file_name);
    let stem = name.file_stem().and_then(|s| s.to_str()).unwrap_or("file");
    let ext = name.extension().and_then(|s| s.to_str());
    for n in 1..1000 {
        let fname = match ext {
            Some(ext) => format!("{stem}_{n}.{ext}"),
            None => format!("{stem}_{n}"),
        };
        let candidate = dir.join(fname);
        if !candidate.exists() {
            return candidate;
        }
    }
    dir.join(file_name)
}

fn sanitize(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect()
}

// ==================== 会话主流程 ====================

/// 在 /24 网段里并发找开着 WSS 端口的主机（GO 地址不可靠时兜底）。
async fn discover_host(base: &str, port: u16) -> Option<String> {
    info!("[WSS] 在 {base}.0/24 里扫描 {port}/tcp …");
    let mut set = tokio::task::JoinSet::new();
    for h in 1..=254u16 {
        let ip = format!("{base}.{h}");
        set.spawn(async move {
            let ok = tokio::time::timeout(
                Duration::from_millis(400),
                TcpStream::connect((ip.as_str(), port)),
            )
            .await;
            matches!(ok, Ok(Ok(_))) .then_some(ip)
        });
    }
    while let Some(res) = set.join_next().await {
        if let Ok(Some(ip)) = res {
            set.abort_all();
            return Some(ip);
        }
    }
    None
}

pub async fn run_session(
    host: &str,
    port: u16,
    out_dir: &Path,
    ctl: &SessionCtl,
) -> Result<()> {
    let base = host.rsplit_once('.').map(|(b, _)| b).unwrap_or(host);
    let mut cur_host = host.to_string();
    let mut ws = None;
    for attempt in 1..=12 {
        info!("[WSS] 连接 wss://{cur_host}:{port}/websocket（第 {attempt} 次）");
        match Ws::connect(&cur_host, port).await {
            Ok(w) => {
                ws = Some(w);
                info!("[WSS] 已连接（{cur_host}:{port}）");
                break;
            }
            Err(e) => {
                warn!("[WSS] 连接失败: {e:#}");
                if attempt == 2 || attempt == 5 {
                    if let Some(found) = discover_host(base, port).await {
                        info!("[WSS] 扫描发现在线主机: {found}");
                        cur_host = found;
                    }
                }
                tokio::time::sleep(Duration::from_millis(1000)).await;
            }
        }
    }
    let mut ws = ws.ok_or_else(|| anyhow!("WSS 连接失败，放弃"))?;
    let _wss_active = ctl.enter_wss();

    let result = loop {
        let raw = match tokio::time::timeout(Duration::from_secs(120), ws.recv_text()).await {
            Ok(Ok(Some(t))) => t,
            Ok(Ok(None)) => break Ok(()),
            Ok(Err(e)) => break Err(e),
            Err(_) => break Err(anyhow!("WSS 等待超时")),
        };
        info!("[CAP][WSS-MSG] 收到文本: {raw}");
        info!("[CAP][WSS-MSG] 原始 UTF-8 HEX = {}", hex(raw.as_bytes()));

        let Some(msg) = parse_msg(&raw) else {
            warn!("[CAP][WSS-MSG] 无法按 type:id:name?json 解析，忽略（原文已记录）");
            continue;
        };
        // ===== [CAP] 采集点：解析后的消息全部字段（含未知）=====
        info!(
            "[CAP][WSS-MSG] 解析: kind={} id={} name={}",
            msg.kind, msg.id, msg.name
        );
        if let Some(p) = &msg.payload {
            info!("[CAP][WSS-MSG] payload 全部字段(含未知):\n{}", json_fields(p));
        }
        if msg.kind != "action" {
            continue;
        }

        // 收到对端 status：type=3 显式终止（含 reason）；type=2 对方未收齐。
        // 拆包实证：接收端 m3/l 不读 reason 就回裸 ack；本项目按文档做增强显示，
        // 不把 type=3 当成"接收完成"。
        if msg.name == "status" {
            let status_task_id = msg
                .payload
                .as_ref()
                .map(task_id_of)
                .unwrap_or_default();
            let (type_, reason) = status_of(&msg).unwrap_or((0, String::new()));
            info!("[STATUS] 收到对端 status: type={type_} reason={reason:?}");
            let a = ack(msg.id, "status", None);
            info!("[WSS] >> {a}");
            let _ = ws.send_text(&a).await;
            match type_ {
                3 => {
                    let r = if reason.is_empty() { "unknown" } else { &reason };
                    ctl.emit(SessionEvent::PeerTerminated {
                        task_id: status_task_id,
                        reason: r.to_string(),
                    });
                    break Ok(());
                }
                2 => {
                    ctl.emit(SessionEvent::Incomplete {
                        task_id: status_task_id,
                        received: None,
                        expected: 0,
                    });
                    break Ok(());
                }
                _ => {}
            }
            continue;
        }

        match msg.name.as_str() {
            "versionNegotiation" => {
                let v = msg
                    .payload
                    .as_ref()
                    .and_then(|p| p.get("version"))
                    .and_then(|v| v.as_u64())
                    .map(|v| v.min(PROTOCOL_VERSION as u64) as u32)
                    .unwrap_or(PROTOCOL_VERSION);
                let a = version_ack(msg.id, v);
                info!("[WSS] >> {a}");
                ws.send_text(&a).await?;
            }
            "sendRequest" => {
                let p = msg.payload.clone().unwrap_or(serde_json::json!({}));
                let task_id = task_id_of(&p);
                let files = files_of(&p);
                info!(
                    "[REQ] 文件={:?} 数量={:?} 大小={:?} 类型={:?}",
                    p.get("fileName"),
                    p.get("fileCount"),
                    p.get("totalSize"),
                    p.get("mimeType")
                );

                let a = ack(msg.id, "sendRequest", None);
                info!("[WSS] >> {a}");
                ws.send_text(&a).await?;

                if let Some(text) = cat_share_text_of(&p) {
                    info!("[TEXT] 文本分享: {text}");
                    ctl.emit(SessionEvent::Text {
                        task_id: task_id.clone(),
                        text,
                    });
                } else if !task_id.is_empty() {
                    // 只用平铺字段：fileName / fileCount / totalSize。
                    // 不解析 file[]，不按单文件 size 校验；收齐由 fileCount + totalSize 判定。
                    let metas: Vec<FileMeta> = files
                        .iter()
                        .map(|f| FileMeta {
                            name: f.name.rsplit('/').next().unwrap_or(&f.name).to_string(),
                            size: f.size,
                        })
                        .collect();
                    let expected: Vec<(String, u64)> =
                        metas.iter().map(|f| (f.name.clone(), f.size)).collect();
                    let total_size = p
                        .get("totalSize")
                        .and_then(|v| v.as_u64())
                        .unwrap_or_else(|| metas.iter().map(|f| f.size).sum());

                    ctl.emit(SessionEvent::Request {
                        task_id: task_id.clone(),
                        files: metas.clone(),
                        total_size,
                    });
                    if !ctl.decide(&task_id).await {
                        info!("[REQ] 用户拒绝接收");
                        let st = status_msg_typed(
                            next_frame_id(),
                            &task_id,
                            STATUS_USER_REFUSE,
                            Some("user refuse"),
                        );
                        info!("[WSS] >> {st}");
                        let _ = ws.send_text(&st).await;
                        ctl.emit(SessionEvent::Rejected {
                            task_id: task_id.clone(),
                        });
                        break Ok(());
                    }

                    let path = format!("/download?taskId={task_id}");
                    // 用对端声明的 fileCount 作为预期文件数，而不是 metas.len()：
                    // 后者依赖 files_of() 能否解析出条目（红米平铺载荷无 file[] 时为 0），
                    // 把正确性问题系在解析层上。fileCount 才是权威分母，缺字段时回退到 metas.len()。
                    let expected_count = p
                        .get("fileCount")
                        .and_then(|v| v.as_u64())
                        .map(|n| n as usize)
                        .unwrap_or(metas.len());
                    let out_dir_owned = out_dir.to_path_buf();
                    let expected_owned = expected.clone();
                    let task_id_owned = task_id.clone();
                    let ctl_dl = ctl.clone();
                    let host_owned = cur_host.clone();
                    // 下载在独立任务里跑；主循环同时监听 WSS 控制帧，
                    // 以便对端在下载中途发来的 type=3/type=2 status 能及时处理。
                    let mut dl_task = tokio::spawn(async move {
                        let mut last = Instant::now();
                        let mut on_progress = |done: u64, total: u64| {
                            if done == total || last.elapsed() >= Duration::from_millis(150) {
                                last = Instant::now();
                                ctl_dl.emit(SessionEvent::Progress {
                                    task_id: task_id_owned.clone(),
                                    transferred: done,
                                    total,
                                });
                            }
                        };
                        let cancel = || ctl_dl.is_cancelled();
                        let mut saved_files: Vec<std::path::PathBuf> = Vec::new();
                        let mut dl_error: Option<String> = None;
                        match http_get(&host_owned, port, &path, total_size, &mut on_progress, cancel).await {
                            Ok(data) => {
                                match save_and_unzip(&data, &task_id_owned, &out_dir_owned, &expected_owned) {
                                    Ok(files) => saved_files = files,
                                    Err(e) => {
                                        warn!("[ERR] 解压失败: {e}");
                                        dl_error = Some(format!("解压失败: {e}"));
                                    }
                                }
                            }
                            Err(e) => {
                                warn!("[ERR] 下载失败: {e}");
                                dl_error = Some(format!("下载失败: {e}"));
                            }
                        }
                        (saved_files, dl_error, cancel())
                    });

                    // 下载期间并发监听 WSS：收到 status 立即取消下载并上报对应事件。
                    let mut dl_out: Option<(Vec<std::path::PathBuf>, Option<String>, bool)> = None;
                    let mut peer_status: Option<(u8, String, String)> = None;
                    while dl_out.is_none() && peer_status.is_none() {
                        tokio::select! {
                            done = &mut dl_task => {
                                dl_out = Some(done.unwrap_or_else(|e| {
                                    (Vec::new(), Some(format!("下载任务异常: {e}")), false)
                                }));
                            }
                            raw = tokio::time::timeout(Duration::from_millis(500), ws.recv_text()) => {
                                match raw {
                                    Ok(Ok(Some(t))) => {
                                        info!("[CAP][WSS-MSG] 收到文本: {t}");
                                        if let Some(m) = parse_msg(&t) {
                                            if m.kind == "action" && m.name == "status" {
                                                let (ty, reason) = status_of(&m).unwrap_or((0, String::new()));
                                                let tid = m.payload.as_ref().map(task_id_of).unwrap_or_default();
                                                let a = ack(m.id, "status", None);
                                                info!("[WSS] >> {a}");
                                                let _ = ws.send_text(&a).await;
                                                if ty == 3 || ty == 2 {
                                                    peer_status = Some((ty, reason, tid));
                                                }
                                            } else {
                                                let a = ack(m.id, &m.name, None);
                                                let _ = ws.send_text(&a).await;
                                            }
                                        }
                                    }
                                    Ok(Ok(None)) => {
                                        dl_out = Some((Vec::new(), Some("WSS 连接关闭".into()), false));
                                    }
                                    Ok(Err(e)) => {
                                        dl_out = Some((Vec::new(), Some(format!("WSS 错误: {e}")), false));
                                    }
                                    Err(_) => {} // 500ms 轮询超时，继续等下载
                                }
                            }
                            _ = tokio::time::sleep(Duration::from_millis(500)) => {
                                if ctl.is_cancelled() { break; }
                            }
                        }
                    }
                    if let Some((ty, reason, tid)) = peer_status {
                        dl_task.abort();
                        if ty == 3 {
                            ctl.emit(SessionEvent::PeerTerminated {
                                task_id: tid,
                                reason: if reason.is_empty() { "unknown".into() } else { reason },
                            });
                        } else {
                            ctl.emit(SessionEvent::Incomplete {
                                task_id: tid,
                                received: None,
                                expected: expected_count,
                            });
                        }
                        break Ok(());
                    }
                    let dl_was_pending = dl_out.is_none();
                    let (saved_files, dl_error, cancelled) = dl_out.unwrap_or_else(|| {
                        (Vec::new(), Some("下载被取消".into()), ctl.is_cancelled())
                    });
                    if cancelled {
                        // 只有仍在运行的任务才能 abort/await；若它已在 select 里被
                        // poll 到完成，再 poll JoinHandle 会 panic。
                        if dl_was_pending {
                            dl_task.abort();
                            let _ = dl_task.await;
                        }
                        // 用户主动取消接收：发 type=3 user interrupt
                        let st = status_msg_typed(next_frame_id(), &task_id, 3, Some("user interrupt"));
                        info!("[WSS] >> {st}");
                        ws.send_text(&st).await?;
                        ctl.emit(SessionEvent::CancelledByUser { task_id: task_id.clone() });
                        tokio::time::sleep(Duration::from_millis(1500)).await;
                        break Ok(());
                    }
                    let received_count = saved_files.len();
                    // totalSize 是对端声明的"解压后各文件字节数之和"（日志中红米/魅族单文件、
                    // 多文件均严格相等），可作字节级收齐校验：只数文件个数发现不了某个文件
                    // 写短/被截断，加上字节比对才能确认数据真的完整。total_size=0 时无从校验，跳过。
                    let received_bytes: u64 = saved_files
                        .iter()
                        .filter_map(|p| std::fs::metadata(p).ok().map(|m| m.len()))
                        .sum();
                    let bytes_ok = total_size == 0 || received_bytes == total_size;
                    // 收齐判定只用两个字段：fileCount（个数）+ totalSize（解压后字节和）。
                    // 不解析 file[] 做单文件大小匹配 —— totalSize 已覆盖字节级完整性。
                    info!(
                        "[CAP][CHECK] 收齐校验: 文件 {received_count}/{expected_count}（fileCount），字节 {received_bytes}/{total_size}（totalSize）"
                    );
                    if dl_error.is_none() && received_count == expected_count && bytes_ok {
                        info!("[OK] 已保存 {} 个文件（{} 字节）", received_count, received_bytes);
                        ctl.emit(SessionEvent::Saved { task_id: task_id.clone(), files: saved_files });
                        let st = status_msg(next_frame_id(), &task_id);
                        info!("[WSS] >> {st}");
                        ws.send_text(&st).await?;
                    } else {
                        let reason = dl_error.clone().unwrap_or_else(|| {
                            if !bytes_ok {
                                format!(
                                    "数据未收齐: 解压 {received_bytes} 字节 / 应为 {total_size} 字节（{received_count}/{expected_count} 个文件）"
                                )
                            } else {
                                format!("文件未收齐: {received_count}/{expected_count}")
                            }
                        });
                        warn!("[ERR] {reason}");
                        ctl.emit(SessionEvent::Incomplete {
                            task_id: task_id.clone(),
                            received: Some(received_count),
                            expected: expected_count,
                        });
                        let st = status_msg_incomplete(next_frame_id(), &task_id);
                        info!("[WSS] >> {st}");
                        ws.send_text(&st).await?;
                    }
                    tokio::time::sleep(Duration::from_millis(1500)).await;
                    break Ok(());
                    } // end else-if !task_id.is_empty()
                } // end "sendRequest" arm
                other => {
                    let a = ack(msg.id, other, None);
                    info!("[WSS] >> {a}");
                    ws.send_text(&a).await?;
                }
            }
        };

    ws.close().await;
    result
}

/// 收到 P2pInfo 后的完整管线：连热点 → WSS 会话。
pub async fn handle_p2p(payload: &[u8], out_dir: &Path) {
    handle_p2p_with(payload, out_dir, &SessionCtl::none()).await;
}

/// 同 [`handle_p2p`]，但把请求/进度/结果上报给 UI，并可询问用户。
pub async fn handle_p2p_with(payload: &[u8], out_dir: &Path, ctl: &SessionCtl) {
    // ===== [CAP] 采集点：P2pInfo 进入管线（原始字节 + 全部字段）=====
    info!("[CAP][P2P] 收到 payload {} 字节 HEX={}", payload.len(), hex(payload));
    // 尝试从首个 '{' 截取（兼容前导字节）
    let ptext = String::from_utf8_lossy(payload);
    let pjson = &ptext[ptext.find('{').unwrap_or(0)..];
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(pjson) {
        info!("[CAP][P2P] 全部字段(含未知):\n{}", json_fields(&v));
    }
    let info: P2pInfo = match serde_json::from_slice(payload) {
        Ok(v) => v,
        Err(e) => {
            warn!("[PIPE] P2pInfo 解析失败（尝试截取 JSON 后重试）: {e}");
            match serde_json::from_str::<P2pInfo>(pjson) {
                Ok(v) => v,
                Err(e2) => {
                    warn!("[PIPE] P2pInfo 二次解析仍失败: {e2}");
                    return;
                }
            }
        }
    };
    info!("[PIPE] P2pInfo: {info:?}");
    if info.ssid.is_empty() || info.port == 0 {
        warn!("[PIPE] P2pInfo 不完整，跳过");
        return;
    }

    let Some(host) = crate::wifi::connect_p2p(&info.ssid, &info.psk, &info.mac).await else {
        warn!("[PIPE] WiFi 连接失败");
        ctl.emit(SessionEvent::Failed {
            task_id: info.id.clone(),
            reason: "连接发送端热点失败（热点可能已关闭，或 NetworkManager 拒绝）".into(),
        });
        // 连接失败也可能留下半激活的 mta-p2p，尤其是中途被中断时。
        crate::wifi::disconnect_p2p().await;
        return;
    };
    info!("[PIPE] GO = {host}:{}，开始 WSS", info.port);
    match run_session(&host, info.port, out_dir, ctl).await {
        Ok(()) => info!("[PIPE] 本次传输结束"),
        Err(e) => {
            warn!("[PIPE] WSS 失败: {e:#}");
            ctl.emit(SessionEvent::Failed {
                task_id: info.id.clone(),
                reason: format!("WSS 会话失败: {e:#}"),
            });
        }
    }
    crate::wifi::disconnect_p2p().await;
}

#[cfg(test)]
mod zip_tests {
    use super::normalize_zip;

    fn le16(v: u16) -> [u8; 2] { v.to_le_bytes() }
    fn le32(v: u32) -> [u8; 4] { v.to_le_bytes() }

    fn make_zip() -> Vec<u8> {
        let name = b"hello.txt";
        let data = b"hi";
        let mut local = Vec::new();
        local.extend_from_slice(b"PK\x03\x04");
        local.extend_from_slice(&le16(20));
        local.extend_from_slice(&le16(0));
        local.extend_from_slice(&le16(0));
        local.extend_from_slice(&le16(0));
        local.extend_from_slice(&le16(0));
        local.extend_from_slice(&le32(0));
        local.extend_from_slice(&le32(data.len() as u32));
        local.extend_from_slice(&le32(data.len() as u32));
        local.extend_from_slice(&le16(name.len() as u16));
        local.extend_from_slice(&le16(0));
        local.extend_from_slice(name);
        local.extend_from_slice(data);

        let mut central = Vec::new();
        central.extend_from_slice(b"PK\x01\x02");
        central.extend_from_slice(&le16(20));
        central.extend_from_slice(&le16(20));
        central.extend_from_slice(&le16(0));
        central.extend_from_slice(&le16(0));
        central.extend_from_slice(&le16(0));
        central.extend_from_slice(&le16(0));
        central.extend_from_slice(&le32(0));
        central.extend_from_slice(&le32(data.len() as u32));
        central.extend_from_slice(&le32(data.len() as u32));
        central.extend_from_slice(&le16(name.len() as u16));
        central.extend_from_slice(&le16(0));
        central.extend_from_slice(&le16(0));
        central.extend_from_slice(&le16(0));
        central.extend_from_slice(&le16(0));
        central.extend_from_slice(&le32(0));
        central.extend_from_slice(&le32(0)); // local header offset
        central.extend_from_slice(name);

        let mut out = local;
        out.extend_from_slice(&central);
        out.extend_from_slice(b"PK\x05\x06");
        out.extend_from_slice(&le16(0));
        out.extend_from_slice(&le16(0));
        out.extend_from_slice(&le16(1));
        out.extend_from_slice(&le16(1));
        out.extend_from_slice(&le32(central.len() as u32));
        out.extend_from_slice(&le32(0)); // 坏偏移
        out.extend_from_slice(&le16(0));
        out
    }

    #[test]
    fn fixes_zero_cd_offset() {
        let zip = make_zip();
        let fixed = normalize_zip(&zip);
        let idx = fixed.len() - 22;
        let cd_off = u32::from_le_bytes([
            fixed[idx + 16], fixed[idx + 17], fixed[idx + 18], fixed[idx + 19],
        ]) as usize;
        // 中央目录必须指向 "PK\x01\x02"
        assert_eq!(&fixed[cd_off..cd_off + 4], b"PK\x01\x02");
        assert_ne!(cd_off, 0);
    }
}
