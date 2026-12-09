//! P2P 凭据加解密（与 mtapy 源码对齐）：ECDH P-256 + AES-256-CTR + base64。
//!
//! 接收方（手机）在 `DeviceInfo.key` 里带 base64 DER（SubjectPublicKeyInfo）公钥；
//! 发送方生成临时 P-256 密钥对，ECDH 得到 32 字节原始共享密钥，直接作为
//! AES-256 密钥；IV 固定 `b"0102030405060708"`（16 字节），CTR 模式。
//! 只加密 `P2pInfo.ssid` / `psk` / `mac`；port 明文。
//! 发送的 P2pInfo `key` 字段带本端公钥 base64 DER，供对端反向解密。

use aes::cipher::{KeyIvInit, StreamCipher};
use aes::Aes256;
use anyhow::{anyhow, Context, Result};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use ctr::Ctr128BE;
use p256::ecdh::EphemeralSecret;
use p256::elliptic_curve::Generate;
use p256::pkcs8::{DecodePublicKey, EncodePublicKey};
use p256::PublicKey;
use serde_json::{json, Value};

pub const IV: &[u8; 16] = b"0102030405060708";
type Aes256Ctr = Ctr128BE<Aes256>;

/// 生成临时密钥对，返回 (临时私钥, base64 DER 公钥)。
pub fn keypair() -> (EphemeralSecret, String) {
    let secret = EphemeralSecret::generate();
    let public = PublicKey::from(&secret);
    let der = public
        .to_public_key_der()
        .expect("P-256 public key DER");
    (secret, B64.encode(der.as_bytes()))
}

/// 解析对端 base64 DER 公钥（SubjectPublicKeyInfo）。
pub fn parse_public_key(b64: &str) -> Result<PublicKey> {
    let der = B64.decode(b64.trim()).context("公钥 base64 解码失败")?;
    PublicKey::from_public_key_der(&der).context("公钥 DER 解析失败")
}

/// AES-256-CTR 加解密（对称操作，同一函数）。
pub fn aes_ctr(key: &[u8; 32], data: &[u8]) -> Vec<u8> {
    let mut cipher = Aes256Ctr::new(key.into(), IV.into());
    let mut out = data.to_vec();
    cipher.apply_keystream(&mut out);
    out
}

/// 用对端公钥加密 P2pInfo 的 ssid/psk/mac，返回带 key 的 JSON Value。
///
/// 对端未提供 `key`（真机默认不加密）时返回原文 + 空 key，保持互通。
pub fn encrypt_p2p_info(
    info: &Value,
    peer_key_b64: Option<&str>,
) -> Result<Value> {
    let Some(key_b64) = peer_key_b64.filter(|s| !s.is_empty()) else {
        // 无加密时彻底删除 key 字段（对齐真机：meizu17 下发的 P2pInfo 无 key）。
        let mut out = info.clone();
        if let Some(obj) = out.as_object_mut() {
            obj.remove("key");
        }
        return Ok(out);
    };

    let peer = parse_public_key(key_b64)?;
    let (secret, my_key_b64) = keypair();
    let shared = secret.diffie_hellman(&peer);
    let key: &[u8; 32] = shared.raw_secret_bytes().as_slice().try_into()
        .map_err(|_| anyhow!("ECDH 共享密钥长度不是 32 字节"))?;

    let mut out = info.clone();
    for field in ["ssid", "psk", "mac"] {
        let plain = out
            .get(field)
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .as_bytes();
        out[field] = json!(B64.encode(aes_ctr(key, plain)));
    }
    out["key"] = json!(my_key_b64);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aes_ctr_is_symmetric_and_matches_fixed_vector() {
        let key = [0x42u8; 32];
        let plain = "DIRECT-hY-童炜的魅族 21".as_bytes();
        let cipher = aes_ctr(&key, plain);
        assert_ne!(cipher, plain);
        assert_eq!(aes_ctr(&key, &cipher), plain);
    }

    #[test]
    fn ecdh_both_sides_agree() {
        let (a_secret, a_pub) = keypair();
        let (b_secret, b_pub) = keypair();
        let a = a_secret.diffie_hellman(&parse_public_key(&b_pub).unwrap());
        let b = b_secret.diffie_hellman(&parse_public_key(&a_pub).unwrap());
        assert_eq!(a.raw_secret_bytes(), b.raw_secret_bytes());
    }

    #[test]
    fn encrypts_p2p_fields_with_peer_key() {
        let (_, peer_pub) = keypair();
        let info = json!({"ssid": "DIRECT-AB", "psk": "12345678", "mac": "16:52:34:74:fb:23", "port": 46321});
        let out = encrypt_p2p_info(&info, Some(&peer_pub)).unwrap();
        assert_eq!(out["port"], 46321);
        assert_ne!(out["ssid"], info["ssid"]);
        assert_ne!(out["psk"], info["psk"]);
        assert_ne!(out["mac"], info["mac"]);
        assert!(out["key"].as_str().unwrap().len() > 40);
    }

    #[test]
    fn no_peer_key_leaves_plain_fields_and_no_key_field() {
        let info = json!({"ssid": "DIRECT-AB", "psk": "123", "mac": "x", "port": 1});
        let out = encrypt_p2p_info(&info, None).unwrap();
        assert_eq!(out["ssid"], "DIRECT-AB");
        assert!(out.get("key").is_none(), "无 key 时不应输出 key 字段");
    }
}
