//! 后台日志初始化：本地时区时间戳 + 可运行时切换的级别过滤。
//!
//! - 时间戳取系统本地时区（`/etc/localtime` 的 TZ 环境变量优先），格式
//!   `YYYY-MM-DD HH:MM:SS.fff +HH:MM` / `Z`；不硬编码任何固定时区偏移。
//! - 没有 `SystemTime` 的 6 位小数噪声。
//! - 级别过滤通过 `tracing_subscriber::reload::Layer` 包住 `EnvFilter`，
//!   设置窗口里切换日志级别时无需重启应用即可生效。
//! - 默认级别取 `Config.log_level`（配置持久化），`RUST_LOG` 环境变量优先。
//! - 日志文件默认写入 `${XDG_STATE_HOME:-$HOME/.local/state}/mta-rs/mta-rs.log`，
//!   自动创建父目录；`MTA_LOG_FILE` 可覆盖。

use std::io;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use tracing_subscriber::fmt::format::Writer;
use tracing_subscriber::fmt::time::FormatTime;
use tracing_subscriber::prelude::*;
use tracing_subscriber::{reload, EnvFilter, Registry};

use crate::config::LogLevel;

/// 本地时区时间戳（无额外依赖，调用 libc 的 `localtime_r` / `strftime`）。
/// `TZ` 环境变量优先，否则取 `/etc/localtime`，从而自动遵循系统时区与 DST。
struct LocalTime;

impl FormatTime for LocalTime {
    fn format_time(&self, w: &mut Writer<'_>) -> std::fmt::Result {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        let secs = now.as_secs() as i64;
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        if unsafe { libc::localtime_r(&secs, &mut tm) }.is_null() {
            return write!(w, "{}Z", secs);
        }
        // tm_gmtoff 是 glibc/musl 提供的秒级 UTC 偏移；缺失时按 UTC 处理。
        let offset = tm.tm_gmtoff;
        let sign = if offset < 0 { '-' } else { '+' };
        let off = offset.abs();
        let off_h = off / 3600;
        let off_m = (off % 3600) / 60;
        write!(
            w,
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03} {sign}{off_h:02}:{off_m:02}",
            tm.tm_year + 1900,
            tm.tm_mon + 1,
            tm.tm_mday,
            tm.tm_hour,
            tm.tm_min,
            tm.tm_sec,
            now.subsec_millis(),
        )
    }
}

/// 持有的句柄可在设置窗口里调用 [`set_level`] 切换级别。
#[derive(Clone)]
pub struct LogHandle {
    inner: reload::Handle<EnvFilter, Registry>,
}

impl LogHandle {
    /// 立即切换全局日志级别（影响所有 crate）。
    pub fn set_level(&self, level: LogLevel) {
        let directive = level.as_filter();
        if let Err(e) = self.inner.modify(|f| *f = EnvFilter::new(directive)) {
            eprintln!("[LOG] 切换日志级别失败: {e}");
        }
    }
}

/// 日志文件写入器：同时写文件与 stderr。
struct TeeWriter {
    file: Arc<Mutex<Option<std::fs::File>>>,
}

impl io::Write for TeeWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if let Some(f) = self.file.lock().unwrap().as_mut() {
            let _ = io::Write::write_all(f, buf);
        }
        let mut e = io::stderr();
        io::Write::write_all(&mut e, buf)?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        if let Some(f) = self.file.lock().unwrap().as_mut() {
            let _ = io::Write::flush(f);
        }
        io::Write::flush(&mut io::stderr())
    }
}

/// 默认日志文件路径：`${XDG_STATE_HOME:-$HOME/.local/state}/mta-rs/mta-rs.log`。
/// 可用 `MTA_LOG_FILE` 环境变量覆盖（绝对路径或相对当前目录）。
pub fn log_file_path() -> std::path::PathBuf {
    if let Ok(path) = std::env::var("MTA_LOG_FILE") {
        if !path.is_empty() {
            return std::path::PathBuf::from(path);
        }
    }
    let state_dir = std::env::var("XDG_STATE_HOME")
        .ok()
        .filter(|v| !v.is_empty())
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var("HOME")
                .ok()
                .filter(|v| !v.is_empty())
                .map(|h| std::path::PathBuf::from(h).join(".local/state"))
        });
    match state_dir {
        Some(dir) => dir.join("mta-rs/mta-rs.log"),
        None => std::path::PathBuf::from("mta-rs.log"),
    }
}

/// 创建日志文件（含父目录）；失败时仅写 stderr，不影响启动。
fn open_log_file(path: &std::path::Path) -> Option<std::fs::File> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            if let Err(e) = std::fs::create_dir_all(parent) {
                eprintln!("[LOG] 创建日志目录 {} 失败: {e}", parent.display());
                return None;
            }
        }
    }
    match std::fs::File::create(path) {
        Ok(f) => Some(f),
        Err(e) => {
            eprintln!("[LOG] 打开日志文件 {} 失败: {e}", path.display());
            None
        }
    }
}

/// 初始化 tracing；返回可切换级别的句柄（重复初始化返回哑句柄）。
pub fn init(level: LogLevel) -> LogHandle {
    // `RUST_LOG` 优先，便于命令行临时抓详细日志。
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new(level.as_filter()));

    let log_path = log_file_path();
    let file = Arc::new(Mutex::new(open_log_file(&log_path)));

    let (filter_layer, handle) = reload::Layer::<_, Registry>::new(filter);
    let fmt_layer = tracing_subscriber::fmt::layer()
        .with_target(false)
        .with_ansi(false)
        .with_timer(LocalTime)
        .with_writer(move || TeeWriter { file: file.clone() });

    let result = tracing_subscriber::registry()
        .with(filter_layer)
        .with(fmt_layer)
        .try_init();

    match result {
        Ok(()) => {
            tracing::info!("日志写入 {}（级别 {level}）", log_path.display());
            LogHandle { inner: handle }
        }
        Err(e) => {
            eprintln!("[LOG] 重复初始化 tracing，忽略: {e}");
            // 另一个 subscriber 已在运行；用一个独立的 reload layer 作哑句柄，
            // 保证调用 set_level 不会 panic（只是不影响已存在的 subscriber）。
            let (dummy, handle) = reload::Layer::<_, Registry>::new(EnvFilter::new(level.as_filter()));
            let _ = dummy;
            LogHandle { inner: handle }
        }
    }
}
