//! mta-rs：MTA-Linux 纯终端前端。
//!
//! 用法：
//!   mta-rs [参数]                       无子命令 = 接收（启动即广播/GATT 常驻待机）
//!   mta-rs receive [参数]               同上，显式别名
//!   mta-rs send <文件...> [--device X]  发送（不带 --device 时扫描 + 交互式选机，60s 超时取消）
//!   mta-rs config <list|get|set|autostart> [键 [值]]
//!   mta-rs reset-bluetooth              调 root helper 复位蓝牙

mod commands;

use anyhow::{anyhow, Result};
use std::env;

fn print_help() {
    println!("mta-rs — MTA 互传纯终端前端（单仓多前端架构）");
    println!();
    println!("用法：");
    println!("  mta-rs [--dir <目录>] [--name <设备名>] [--auto-accept] [--encrypt]");
    println!("                                   接收模式（默认，启动即待机，等价于 receive；Ctrl-C 立即清理）");
    println!("  mta-rs receive [同上参数]          接收模式显式别名");
    println!("  mta-rs send <文件...> [--device <名字或地址>] [--ap-emulation]");
    println!("                                   发送文件（不带 --device 时交互式选机）");
    println!("  mta-rs config <list|get|set|autostart> [键 [值]]");
    println!("                                   查看/修改 ~/.config/mta-rs/config.json");
    println!("  mta-rs reset-bluetooth             复位蓝牙（需 mta-rs-bt-helper）");
    println!("  mta-rs --help | --version");
}

/// 极简参数解析：返回 (位置参数, 选项 map)。
/// 选项形如 --key value 或 --flag（无值）。
pub(crate) fn parse_args(
    args: Vec<String>,
) -> Result<(Vec<String>, std::collections::HashMap<String, Option<String>>)> {
    let mut positional = Vec::new();
    let mut opts = std::collections::HashMap::new();
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if let Some(key) = a.strip_prefix("--") {
            // --key value（下一个 token 不是 -- 开头时视为值）
            if i + 1 < args.len() && !args[i + 1].starts_with("--") {
                opts.insert(key.to_string(), Some(args[i + 1].clone()));
                i += 2;
            } else {
                opts.insert(key.to_string(), None);
                i += 1;
            }
        } else {
            positional.push(a.clone());
            i += 1;
        }
    }
    Ok((positional, opts))
}

fn main() -> Result<()> {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        print_help();
        return Ok(());
    }
    if args.iter().any(|a| a == "--version" || a == "-V") {
        println!("mta-rs {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }

    // 初始化日志（tracing 同时写 stderr；文件日志由应用自身 handling）
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .with_target(false)
        .init();

    let (pos, opts) = parse_args(args)?;
    let sub = pos.first().map(String::as_str).unwrap_or("receive");

    match sub {
        // 无子命令时 pos 为空，所有位置参数都属于接收选项——但 parse_args 把
        // `--dir xxx` 放进 opts，`xxx` 不会被当位置参数。因此 pos.first() 为空 → receive。
        "receive" => commands::receive(&opts),
        "send" => commands::send(&pos[1..], &opts),
        "config" => commands::config(&pos[1..]),
        "reset-bluetooth" => commands::reset_bluetooth(),
        other => Err(anyhow!("未知子命令: {other}（用 --help 查看用法）")),
    }
}
