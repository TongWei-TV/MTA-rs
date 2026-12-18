//! 后台日志初始化：本地时区时间戳 + 可运行时切换的级别过滤。
//!
//! - 时间戳固定 +08:00（Asia/Shanghai 无 DST，用户所在时区），不再用 UTC `Z`。
//! - 没有 `SystemTime` 的 6 位小数噪声，格式 `YYYY-MM-DD HH:MM:SS.fff +08:00`。
//! - 级别过滤通过 `tracing_subscriber::reload::Layer` 包住 `EnvFilter`，
//!   设置窗口里切换日志级别时无需重启应用即可生效。
//! - 默认级别取 `Config.log_level`（配置持久化），`RUST_LOG` 环境变量优先。

use std::io;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use tracing_subscriber::fmt::format::Writer;
use tracing_subscriber::fmt::time::FormatTime;
use tracing_subscriber::prelude::*;
use tracing_subscriber::{reload, EnvFilter, Registry};

use crate::config::LogLevel;

/// `+08:00`：中国大陆标准时（Asia/Shanghai 自 1991 年起无 DST）。
/// 格式固定 `YYYY-MM-DD HH:MM:SS.mmm +08:00`（毫秒精度）。
struct LocalTime;

impl FormatTime for LocalTime {
    fn format_time(&self, w: &mut Writer<'_>) -> std::fmt::Result {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        // SystemTime 是 UTC 秒；Asia/Shanghai 固定 UTC+8，先加 8 小时得到本地墙上时间。
        let local_secs = now.as_secs() as i64 + 8 * 3600;
        // days 自 1970-01-01 起算。
        let days = local_secs.div_euclid(86_400);
        let secs_of_day = local_secs.rem_euclid(86_400);
        let (year, month, day) = civil_from_days(days);
        let hour = secs_of_day / 3600;
        let min = (secs_of_day % 3600) / 60;
        let sec = secs_of_day % 60;
        let millis = now.subsec_millis();
        write!(
            w,
            "{year:04}-{month:02}-{day:02} {hour:02}:{min:02}:{sec:02}.{millis:03} +08:00"
        )
    }
}

/// Howard Hinnant 的 `civil_from_days` 算法：天数 → (年, 月, 日)，纯 std 无依赖。
/// `z` = 自 1970-01-01 起的天数。
fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097; // [0, 146096]
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365; // [0, 399]
    let mut y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let d = doy - (153 * mp + 2) / 5 + 1; // [1, 31]
    let m = mp + if mp < 10 { 3 } else { -9 }; // [1, 12]
    y += if m <= 2 { 1 } else { 0 };
    (y, m, d)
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

/// 初始化 tracing；返回可切换级别的句柄（重复初始化返回哑句柄）。
pub fn init(level: LogLevel) -> LogHandle {
    // `RUST_LOG` 优先，便于命令行临时抓详细日志。
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new(level.as_filter()));

    let log_path = std::env::var("MTA_LOG_FILE")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|_| {
            std::env::var("HOME")
                .map(|h| std::path::PathBuf::from(h).join("mta-linux.log"))
                .unwrap_or_else(|_| std::path::PathBuf::from("mta-linux.log"))
        });
    let file = Arc::new(Mutex::new(std::fs::File::create(&log_path).ok()));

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
