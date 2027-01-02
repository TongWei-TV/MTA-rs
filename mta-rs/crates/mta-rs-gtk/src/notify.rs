//! GNotification 通知：请求 / 进度 / 完成 / 失败 / 文本。

use gtk::gio;
use gtk::glib::prelude::*;
use gtk::prelude::*;
use mta_rs_io::events::FileMeta;

use crate::APP_ID;

fn safe_part(task_id: &str) -> String {
    task_id
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

/// "收到文件"（带接收/拒绝按钮）的通知 id。
fn transfer_id(task_id: &str) -> String {
    format!("mta-transfer-{}", safe_part(task_id))
}

/// 传输进度 + 传输结果共用的通知 id。
///
/// 点击"收到文件"通知的接收按钮后，进度用这个**新 id** 弹横幅；最终
/// 结果（接收完成/未收齐/终止/失败）也用同一 id 更新，不再覆盖请求通知。
fn transfer_progress_id(task_id: &str) -> String {
    format!("mta-transfer-progress-{}", safe_part(task_id))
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
pub fn request(app: &adw::Application, task_id: &str, files: &[FileMeta], total: u64, auto: bool) {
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

/// 传输开始通知：只发一次，带"取消传输"按钮，不随每次进度刷新重弹。
pub fn transfer_started(app: &adw::Application, task_id: &str, sender: Option<&str>) {
    let n = gio::Notification::new("正在接收文件");
    let body = match sender {
        Some(s) if !s.is_empty() => format!("来自 {s} · 点击进度或托盘查看状态"),
        _ => "点击取消按钮可中止传输".to_string(),
    };
    n.set_body(Some(&body));
    n.set_priority(gio::NotificationPriority::Normal);
    n.set_icon(&themed(APP_ID));
    n.add_button_with_target_value(
        "取消传输",
        "app.cancel-transfer",
        Some(&task_id.to_variant()),
    );
    app.send_notification(Some(&transfer_progress_id(task_id)), &n);
}

/// 进度更新只更新通知 body，不重新弹横幅（同 id 更新 GNOME 仍会重弹，
/// 所以调用方只在开始发一次 transfer_started，后续进度只走托盘）。
#[allow(dead_code)]
pub fn progress(app: &adw::Application, task_id: &str, transferred: u64, total: u64) {
    let n = gio::Notification::new("正在接收文件");
    let pct = if total > 0 { (transferred.saturating_mul(100) / total).min(100) } else { 0 };
    let body = if total > 0 {
        format!("{pct}% · {} / {}", human_size(transferred), human_size(total))
    } else {
        format!("已收到 {}", human_size(transferred))
    };
    n.set_body(Some(&body));
    n.set_priority(gio::NotificationPriority::Normal);
    n.set_icon(&themed(APP_ID));
    n.add_button_with_target_value("取消传输", "app.cancel-transfer", Some(&task_id.to_variant()));
    app.send_notification(Some(&transfer_progress_id(task_id)), &n);
}

pub fn saved(app: &adw::Application, task_id: &str, files: &[std::path::PathBuf], dir: &std::path::Path) {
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
    n.set_priority(gio::NotificationPriority::High);
    n.set_icon(&themed("emblem-ok-symbolic"));
    n.add_button_with_target_value("打开目录", "app.open-folder", None);
    n.set_default_action_and_target_value("app.open-folder", None);
    send_result(app, task_id, &n);
}

pub fn failed(app: &adw::Application, task_id: &str, reason: &str) {
    let n = gio::Notification::new("接收失败");
    let mut body = reason.to_string();
    if body.chars().count() > 300 {
        body = body.chars().take(300).collect::<String>() + "…";
    }
    n.set_body(Some(&body));
    n.set_priority(gio::NotificationPriority::High);
    n.set_icon(&themed("dialog-warning-symbolic"));
    send_result(app, task_id, &n);
}

/// 文件未收齐（type=2）的增强通知：本项目作为接收端/发送端都显示。
pub fn incomplete(app: &adw::Application, task_id: &str, detail: &str) {
    let n = gio::Notification::new("文件未收齐");
    n.set_body(Some(detail));
    n.set_priority(gio::NotificationPriority::High);
    n.set_icon(&themed("dialog-warning-symbolic"));
    send_result(app, task_id, &n);
}

/// 本机用户主动取消接收（进度通知的"取消传输"按钮）的通知。
pub fn cancelled_by_user(app: &adw::Application, task_id: &str) {
    let n = gio::Notification::new("已取消接收");
    n.set_body(Some("已通知发送端停止传输"));
    n.set_priority(gio::NotificationPriority::Normal);
    n.set_icon(&themed("dialog-warning-symbolic"));
    send_result(app, task_id, &n);
}

/// 对端以 type=3 终止传输（no response / user interrupt / user refuse）的增强通知。
/// 不报"接收完成"——真机接收端的 normalExit 误报行为不照搬。
pub fn peer_terminated(app: &adw::Application, task_id: &str, reason: &str) {
    let title = match reason {
        "no response" => "对方无响应",
        "user interrupt" => "对方已取消接收",
        "user refuse" => "对方拒绝传输",
        _ => "传输已终止",
    };
    let n = gio::Notification::new(title);
    n.set_body(Some(&format!("传输终止（{reason}）")));
    n.set_priority(gio::NotificationPriority::High);
    n.set_icon(&themed("dialog-warning-symbolic"));
    send_result(app, task_id, &n);
}

pub fn withdraw(app: &adw::Application, task_id: &str) {
    app.withdraw_notification(&transfer_id(task_id));
}

/// 撤回进度/结果通知（取消传输时调用）。
pub fn withdraw_progress(app: &adw::Application, task_id: &str) {
    app.withdraw_notification(&transfer_progress_id(task_id));
}

/// 发送"结果"通知：先撤回同 id 的进度通知，再 send，确保 GNOME 弹出新横幅。
fn send_result(app: &adw::Application, task_id: &str, n: &gio::Notification) {
    let id = transfer_progress_id(task_id);
    app.withdraw_notification(&id);
    app.send_notification(Some(&id), n);
}

pub fn text(app: &adw::Application, task_id: &str, text: &str) {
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

pub fn startup_error(app: &adw::Application, message: &str) {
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

/// 广播注册失败/蓝牙广播丢失：带「重置蓝牙」操作按钮的系统通知。
/// 点按钮走 app.reset-bluetooth action（root helper + polkit 授权，
/// 优先只清理本应用残留，必要时重启蓝牙服务）。
pub fn bluetooth_retry_notification(app: &adw::Application, title: &str, body: &str) {
    let n = gio::Notification::new(title);
    n.set_body(Some(body));
    n.set_priority(gio::NotificationPriority::High);
    n.set_icon(&themed("bluetooth-disabled-symbolic"));
    n.add_button_with_target_value("重置蓝牙", "app.reset-bluetooth", None);
    app.send_notification(Some("mta-bt-reset"), &n);
}

pub fn adv_restored(app: &adw::Application) {
    app.withdraw_notification("mta-bt-reset");
}

/// 退出/关机前清掉可能残留的错误通知。
pub fn withdraw_all(app: &adw::Application) {
    for id in [
        "mta-error",
        "mta-ble",
        "mta-bt",
        "mta-bt-error",
        "mta-adv-retry",
        "mta-bt-reset",
    ] {
        app.withdraw_notification(id);
    }
}

pub fn ble_restored(app: &adw::Application) {
    app.withdraw_notification("mta-ble");
    app.withdraw_notification("mta-bt-reset");
}

pub fn bluetooth_blocked(app: &adw::Application) {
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

pub fn bluetooth_unblocked(app: &adw::Application) {
    app.withdraw_notification("mta-bt");
}

/// 蓝牙重置失败：提示用户仍需手动执行。
pub fn bluetooth_reset_failed(app: &adw::Application, reason: &str) {
    let n = gio::Notification::new("重置蓝牙失败");
    let mut body = reason.to_string();
    if body.chars().count() > 300 {
        body = body.chars().take(300).collect::<String>() + "…";
    }
    body.push_str("\n可先检查蓝牙开关，或在终端执行：systemctl try-restart bluetooth");
    n.set_body(Some(&body));
    n.set_priority(gio::NotificationPriority::High);
    n.set_icon(&themed("dialog-warning-symbolic"));
    app.send_notification(Some("mta-bt-error"), &n);
}

pub fn unblock_failed(app: &adw::Application, reason: &str) {
    let n = gio::Notification::new("解锁蓝牙失败");
    let mut body = reason.to_string();
    if body.chars().count() > 300 {
        body = body.chars().take(300).collect::<String>() + "…";
    }
    body.push_str("\n可在终端执行：rfkill unblock bluetooth");
    n.set_body(Some(&body));
    n.set_priority(gio::NotificationPriority::High);
    n.set_icon(&themed("dialog-warning-symbolic"));
    app.send_notification(Some("mta-bt-error"), &n);
}

// ---- 发送 ----

fn send_id() -> &'static str {
    "mta-send"
}

pub fn send_started(app: &adw::Application, device: &str, count: usize) {
    let n = gio::Notification::new("正在发送文件");
    n.set_body(Some(&format!("目标 {device} · {count} 个文件 · 正在建立 P2P 连接…")));
    n.set_priority(gio::NotificationPriority::Normal);
    n.set_icon(&themed(APP_ID));
    n.add_button("取消发送", "app.cancel-send");
    app.send_notification(Some(send_id()), &n);
}

pub fn send_progress(app: &adw::Application, device: &str, pct: u8, done: u64, total: u64) {
    let n = gio::Notification::new("正在发送文件");
    n.set_body(Some(&format!(
        "{device} · {pct}% · {} / {}",
        human_size(done),
        human_size(total)
    )));
    n.set_priority(gio::NotificationPriority::Normal);
    n.set_icon(&themed(APP_ID));
    n.add_button("取消发送", "app.cancel-send");
    app.send_notification(Some(send_id()), &n);
}

pub fn send_completed(app: &adw::Application, device: &str) {
    let n = gio::Notification::new("发送完成");
    n.set_body(Some(&format!("{device} 已确认接收全部文件")));
    n.set_priority(gio::NotificationPriority::High);
    n.set_icon(&themed(APP_ID));
    app.send_notification(Some(send_id()), &n);
}

/// 在途发送任务状态转入通知（面板刷新/关闭时调用）：带取消按钮。
pub fn send_in_background(app: &adw::Application, device: &str, detail: &str) {
    let n = gio::Notification::new("正在发送文件");
    let mut body = if device.is_empty() {
        "发送任务仍在后台进行".to_string()
    } else {
        format!("目标 {device}")
    };
    if !detail.is_empty() {
        body.push_str(&format!(" · {detail}"));
    }
    n.set_body(Some(&body));
    n.set_priority(gio::NotificationPriority::Normal);
    n.set_icon(&themed(APP_ID));
    n.add_button("取消发送", "app.cancel-send");
    app.send_notification(Some(send_id()), &n);
}

/// 撤销「正在发送文件」通知（用户点取消发送时调用）。
pub fn withdraw_send(app: &adw::Application) {
    app.withdraw_notification(send_id());
}

pub fn send_failed(app: &adw::Application, reason: &str) {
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
