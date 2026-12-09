//! GNotification 通知：请求 / 进度 / 完成 / 失败 / 文本。

use gtk::gio;
use gtk::glib::prelude::*;
use gtk::prelude::*;
use mtapy_io::events::FileMeta;

use crate::APP_ID;

fn transfer_id(task_id: &str) -> String {
    let safe: String = task_id
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    format!("mta-transfer-{safe}")
}

fn themed(name: &str) -> gio::ThemedIcon {
    gio::ThemedIcon::new(name)
}

pub fn human_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.1} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

fn summary(files: &[FileMeta]) -> String {
    match files {
        [] => "文件".to_string(),
        [one] => one.name.clone(),
        _ => format!("{} 个文件", files.len()),
    }
}

fn request_body(files: &[FileMeta], total: u64) -> String {
    let total = if total > 0 {
        total
    } else {
        files.iter().map(|f| f.size).sum()
    };
    let mut s = summary(files);
    if !files.is_empty() {
        s.push_str(&format!(" · {}", human_size(total)));
    }
    if files.len() > 1 {
        s.push_str(" · 点击按钮接收或拒绝");
    }
    s
}

/// 手机请求发送文件。
pub fn request(app: &gtk::Application, task_id: &str, files: &[FileMeta], total: u64, auto: bool) {
    let n = gio::Notification::new("收到文件");
    let mut body = request_body(files, total);
    if auto {
        body.push_str(" · 正在自动接收");
    }
    n.set_body(Some(&body));
    n.set_priority(gio::NotificationPriority::Urgent);
    n.set_icon(&themed(APP_ID));
    if !auto {
        n.add_button_with_target_value(
            "接收",
            "app.accept-transfer",
            Some(&task_id.to_variant()),
        );
        n.add_button_with_target_value(
            "拒绝",
            "app.reject-transfer",
            Some(&task_id.to_variant()),
        );
    }
    app.send_notification(Some(&transfer_id(task_id)), &n);
}

/// 下载进度（同一 id 更新，不重弹横幅）。
pub fn progress(app: &gtk::Application, task_id: &str, transferred: u64, total: u64) {
    let n = gio::Notification::new("正在接收文件");
    let pct = if total > 0 {
        (transferred.saturating_mul(100) / total).min(100)
    } else {
        0
    };
    let body = if total > 0 {
        format!(
            "{}% · {} / {}",
            pct,
            human_size(transferred),
            human_size(total)
        )
    } else {
        format!("已收到 {}", human_size(transferred))
    };
    n.set_body(Some(&body));
    n.set_priority(gio::NotificationPriority::Normal);
    n.set_icon(&themed(APP_ID));
    app.send_notification(Some(&transfer_id(task_id)), &n);
}

pub fn saved(app: &gtk::Application, task_id: &str, files: &[std::path::PathBuf], dir: &std::path::Path) {
    let n = gio::Notification::new("接收完成");
    let total: u64 = files
        .iter()
        .map(|p| std::fs::metadata(p).map(|m| m.len()).unwrap_or(0))
        .sum();
    let body = format!(
        "{} 个文件 · {} 已保存到 {}",
        files.len(),
        human_size(total),
        dir.display()
    );
    n.set_body(Some(&body));
    n.set_icon(&themed("emblem-ok-symbolic"));
    n.add_button_with_target_value("打开目录", "app.open-folder", None);
    n.set_default_action_and_target_value("app.open-folder", None);
    app.send_notification(Some(&transfer_id(task_id)), &n);
}

pub fn failed(app: &gtk::Application, task_id: &str, reason: &str) {
    let n = gio::Notification::new("接收失败");
    let mut body = reason.to_string();
    if body.chars().count() > 300 {
        body = body.chars().take(300).collect::<String>() + "…";
    }
    n.set_body(Some(&body));
    n.set_priority(gio::NotificationPriority::High);
    n.set_icon(&themed("dialog-warning-symbolic"));
    app.send_notification(Some(&transfer_id(task_id)), &n);
}

pub fn withdraw(app: &gtk::Application, task_id: &str) {
    app.withdraw_notification(&transfer_id(task_id));
}

pub fn text(app: &gtk::Application, task_id: &str, text: &str) {
    let n = gio::Notification::new("收到文本");
    let mut body: String = text.chars().take(400).collect();
    if text.chars().count() > 400 {
        body.push('…');
    }
    n.set_body(Some(&body));
    n.set_priority(gio::NotificationPriority::Normal);
    n.set_icon(&themed(APP_ID));
    n.add_button_with_target_value("复制", "app.copy-text", Some(&task_id.to_variant()));
    n.set_default_action_and_target_value("app.copy-text", Some(&task_id.to_variant()));
    let id = format!(
        "mta-text-{}",
        task_id
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect::<String>()
    );
    app.send_notification(Some(&id), &n);
}

pub fn startup_error(app: &gtk::Application, message: &str) {
    let n = gio::Notification::new("MTA 互传启动失败");
    let mut body = message.to_string();
    if body.chars().count() > 300 {
        body = body.chars().take(300).collect::<String>() + "…";
    }
    n.set_body(Some(&body));
    n.set_priority(gio::NotificationPriority::High);
    n.set_icon(&themed("dialog-warning-symbolic"));
    app.send_notification(Some("mta-error"), &n);
}

/// 广播注册失败：指导用户手动关开蓝牙，程序会自动重试。
pub fn adv_retry(app: &gtk::Application) {
    let n = gio::Notification::new("蓝牙广播未启动");
    n.set_body(Some(
        "请在系统设置里把蓝牙开关关闭再打开，程序会自动重试。\n\
         仍失败再执行：sudo systemctl restart bluetooth",
    ));
    n.set_priority(gio::NotificationPriority::High);
    n.set_icon(&themed("bluetooth-disabled-symbolic"));
    app.send_notification(Some("mta-adv-retry"), &n);
}

pub fn adv_restored(app: &gtk::Application) {
    app.withdraw_notification("mta-adv-retry");
}

/// 退出/关机前清掉可能残留的错误通知。
pub fn withdraw_all(app: &gtk::Application) {
    for id in [
        "mta-error",
        "mta-ble",
        "mta-bt",
        "mta-bt-error",
        "mta-adv-retry",
    ] {
        app.withdraw_notification(id);
    }
}

pub fn ble_lost(app: &gtk::Application) {
    let n = gio::Notification::new("蓝牙广播已丢失");
    n.set_body(Some(
        "手机将搜不到本机。退出后重新打开应用；若仍不行：sudo systemctl restart bluetooth",
    ));
    n.set_priority(gio::NotificationPriority::High);
    n.set_icon(&themed("bluetooth-disabled-symbolic"));
    app.send_notification(Some("mta-ble"), &n);
}

pub fn ble_restored(app: &gtk::Application) {
    app.withdraw_notification("mta-ble");
}

pub fn bluetooth_blocked(app: &gtk::Application) {
    let n = gio::Notification::new("蓝牙被 GNOME 软阻塞");
    n.set_body(Some(
        "接收服务需要蓝牙。点「解锁蓝牙」会自动打开（走 GNOME，不需要 root 密码）。",
    ));
    n.set_priority(gio::NotificationPriority::High);
    n.set_icon(&themed("bluetooth-disabled-symbolic"));
    n.add_button_with_target_value("解锁蓝牙", "app.unblock-bluetooth", None);
    n.set_default_action_and_target_value("app.unblock-bluetooth", None);
    app.send_notification(Some("mta-bt"), &n);
}

pub fn bluetooth_unblocked(app: &gtk::Application) {
    app.withdraw_notification("mta-bt");
}

pub fn unblock_failed(app: &gtk::Application, reason: &str) {
    let n = gio::Notification::new("解锁蓝牙失败");
    let mut body = reason.to_string();
    if body.chars().count() > 300 {
        body = body.chars().take(300).collect::<String>() + "…";
    }
    body.push_str("\n可手动：sudo rfkill unblock bluetooth");
    n.set_body(Some(&body));
    n.set_priority(gio::NotificationPriority::High);
    n.set_icon(&themed("dialog-warning-symbolic"));
    app.send_notification(Some("mta-bt-error"), &n);
}

// ---- 发送 ----

fn send_id() -> &'static str {
    "mta-send"
}

pub fn send_started(app: &gtk::Application, device: &str, count: usize) {
    let n = gio::Notification::new("正在发送文件");
    n.set_body(Some(&format!("目标 {device} · {count} 个文件 · 正在建立 P2P 连接…")));
    n.set_priority(gio::NotificationPriority::Normal);
    n.set_icon(&themed(APP_ID));
    app.send_notification(Some(send_id()), &n);
}

pub fn send_progress(app: &gtk::Application, device: &str, pct: u8, done: u64, total: u64) {
    let n = gio::Notification::new("正在发送文件");
    n.set_body(Some(&format!(
        "{device} · {pct}% · {} / {}",
        human_size(done),
        human_size(total)
    )));
    n.set_priority(gio::NotificationPriority::Normal);
    n.set_icon(&themed(APP_ID));
    app.send_notification(Some(send_id()), &n);
}

pub fn send_completed(app: &gtk::Application, device: &str) {
    let n = gio::Notification::new("发送完成");
    n.set_body(Some(&format!("{device} 已确认接收全部文件")));
    n.set_priority(gio::NotificationPriority::Urgent);
    n.set_icon(&themed(APP_ID));
    app.send_notification(Some(send_id()), &n);
}

pub fn send_failed(app: &gtk::Application, reason: &str) {
    let n = gio::Notification::new("发送失败");
    let mut body = reason.to_string();
    if body.chars().count() > 300 {
        body = body.chars().take(300).collect::<String>() + "…";
    }
    n.set_body(Some(&body));
    n.set_priority(gio::NotificationPriority::High);
    n.set_icon(&themed("dialog-warning-symbolic"));
    app.send_notification(Some(send_id()), &n);
}
