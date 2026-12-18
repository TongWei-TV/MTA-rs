//! RFC6455 帧编解码（WebSocket 客户端/服务端共用）。
//!
//! 这里只处理帧，不管 HTTP 握手/TLS；`wss.rs`（接收方客户端）和
//! `sender_transport.rs`（发送方服务端）都用它。

use anyhow::{anyhow, Result};
use tokio::io::{AsyncRead, AsyncReadExt};

/// 构造一帧（服务端发出时不带 mask；客户端发出时带 mask）。
pub fn make_frame(opcode: u8, payload: &[u8], masked: bool) -> Vec<u8> {
    let mut v = Vec::with_capacity(payload.len() + 14);
    v.push(0x80 | opcode);
    let len = payload.len();
    if len < 126 {
        v.push((if masked { 0x80 } else { 0 }) | len as u8);
    } else if len <= 65535 {
        v.push((if masked { 0x80 } else { 0 }) | 126);
        v.extend_from_slice(&(len as u16).to_be_bytes());
    } else {
        v.push((if masked { 0x80 } else { 0 }) | 127);
        v.extend_from_slice(&(len as u64).to_be_bytes());
    }
    if masked {
        let key = rand_bytes(4);
        v.extend_from_slice(&key);
        for (i, b) in payload.iter().enumerate() {
            v.push(*b ^ key[i % 4]);
        }
    } else {
        v.extend_from_slice(payload);
    }
    v
}

/// 读取一帧，返回 (fin, opcode, payload)。自动处理客户端 mask。
pub async fn read_frame<S: AsyncRead + Unpin>(s: &mut S) -> Result<(bool, u8, Vec<u8>)> {
    let mut h = [0u8; 2];
    s.read_exact(&mut h).await?;
    let fin = h[0] & 0x80 != 0;
    let opcode = h[0] & 0x0f;
    let masked = h[1] & 0x80 != 0;
    let len7 = h[1] & 0x7f;

    let len = match len7 {
        126 => {
            let mut b = [0u8; 2];
            s.read_exact(&mut b).await?;
            u16::from_be_bytes(b) as u64
        }
        127 => {
            let mut b = [0u8; 8];
            s.read_exact(&mut b).await?;
            u64::from_be_bytes(b)
        }
        n => n as u64,
    };
    if len > 16 * 1024 * 1024 {
        return Err(anyhow!("WebSocket 帧过大: {len}"));
    }

    let mut mask = [0u8; 4];
    if masked {
        s.read_exact(&mut mask).await?;
    }
    let mut payload = vec![0u8; len as usize];
    s.read_exact(&mut payload).await?;
    if masked {
        for (i, b) in payload.iter_mut().enumerate() {
            *b ^= mask[i % 4];
        }
    }
    Ok((fin, opcode, payload))
}

pub fn rand_bytes(n: usize) -> Vec<u8> {
    let mut buf = vec![0u8; n];
    if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
        use std::io::Read;
        if f.read_exact(&mut buf).is_ok() {
            return buf;
        }
    }
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(1);
    for (i, b) in buf.iter_mut().enumerate() {
        *b = ((t >> ((i % 16) * 8)) as u8) ^ (std::process::id() as u8).wrapping_add(i as u8);
    }
    buf
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_frame_has_no_mask() {
        let frame = make_frame(0x1, b"hello", false);
        assert_eq!(frame[0], 0x81);
        assert_eq!(frame[1], 5); // masked bit not set
        assert_eq!(&frame[2..], b"hello");
    }

    #[test]
    fn client_frame_is_masked() {
        let frame = make_frame(0x1, b"hello", true);
        assert_eq!(frame[0], 0x81);
        assert_eq!(frame[1], 0x85); // masked bit set
        assert_ne!(&frame[6..], b"hello");
    }
}
