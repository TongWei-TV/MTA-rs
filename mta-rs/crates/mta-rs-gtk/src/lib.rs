//! mta-rs-gtk：MTA 互传 GTK4 前端（接收通知 + 托盘 + 发送面板）。

pub mod brand_icons;
pub mod config;
pub mod gnome_rfkill;
pub mod logging;
pub mod notify;
pub mod send_panel;
pub mod settings;
pub mod tray;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use adw::prelude::*;
use gtk::gio;
use gtk::glib::{self, VariantTy};
use mta_rs_io::events::SessionEvent;
use mta_rs_receiver::{service, Command, Config as ServiceConfig, Event};
use send_panel::{SendIntent, SendPanel};

use tray::{TrayState, UiCommand};

pub const APP_ID: &str = "io.github.mta_rs.MtaRs";
pub const APP_NAME: &str = "MTA 互传";

pub fn run() -> glib::ExitCode {
    // 日志最早初始化；级别取配置（RUST_LOG 环境变量可覆盖）。
    let log_handle = logging::init(config::load().log_level);

    // 默认静默启动：接收服务在托盘/后台运行，不弹设置窗口。
    // --settings  显式打开设置；--hidden 保留兼容（等同默认行为）。
    let show_settings = std::env::args().any(|a| a == "--settings");
    // HANDLES_OPEN：文件管理器「打开方式」→「MTA 互传」传 %F 文件时，
    // GApplication 通过 open 信号把 GFile 列表送进来，而不是 activate。
    // 用 AdwApplication 作为应用壳：build() 会注册启动钩子自动调用 adw_init()，
    // 让 adw 控件获得完整的样式/类型注册（深色模式、accent、间距等）。
    let app = adw::Application::builder()
        .application_id(APP_ID)
        .flags(gio::ApplicationFlags::HANDLES_OPEN)
        .build();
    glib::set_application_name(APP_NAME);


    app.add_main_option(
        "hidden",
        0u8.into(),
        glib::OptionFlags::NONE,
        glib::OptionArg::None,
        "静默运行（默认行为，保留兼容）",
        None,
    );
    app.add_main_option(
        "settings",
        0u8.into(),
        glib::OptionFlags::NONE,
        glib::OptionArg::None,
        "启动时打开设置窗口",
        None,
    );

    let ui = Rc::new(Ui::new(app.clone(), log_handle));

    {
        // GApplication 关闭时兜底：标记退出并清掉错误通知，
        // 避免关机瞬间已发出的通知留在通知中心。
        let ui = ui.clone();
        app.connect_shutdown(move |_| {
            ui.quitting.set(true);
            notify::withdraw_all(&ui.app);
        });
    }
    {
        let ui = ui.clone();
        app.connect_startup(move |_| ui.start());
    }
    {
        let ui = ui.clone();
        app.connect_activate(move |_| {
            // 默认静默：点图标也只维持托盘/接收服务，不弹设置窗口。
            // 需要设置时走托盘「设置…」或 app.settings 动作，或 --settings 启动。
            if show_settings {
                settings::present(&ui);
            }
        });
    }
    {
        // 文件管理器「打开方式」→「MTA 互传」或命令行带文件参数 → 这里收到文件列表并唤起发送面板。
        let ui = ui.clone();
        app.connect_open(move |_, files, _| {
            tracing::info!("[OPEN] 收到 {} 个文件参数", files.len());
            let paths: Vec<std::path::PathBuf> = files.iter().filter_map(|f| f.path()).collect();
            if paths.is_empty() {
                return;
            }
            send_panel::present(&ui, paths);
        });
    }

    app.run()
}

/// 发送状态消息：顶部文字区保持原文不变，条目内用分阶段/终态新文案。
#[derive(Debug, Clone)]
pub struct SendStatus {
    /// 顶部状态行原文（保持现状不变）
    pub top: String,
    /// 条目内文案；None = 纯提示，不更新条目
    pub row: Option<String>,
    /// 终态类型；None = 非终态
    pub terminal: Option<TerminalKind>,
    /// 进度百分比（仅 Progress）
    pub pct: Option<u8>,
}

/// 终态类型：决定条目内进度环的图标（✓ 绿 / ✗ 红 / 取消恢复发送前态）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalKind {
    Success,
    Fail,
    Cancelled,
}

impl SendStatus {
    /// 阶段推进：顶部原文 + 条目新文案
    fn stage(top: impl Into<String>, row: &str) -> Self {
        Self {
            top: top.into(),
            row: Some(row.to_string()),
            terminal: None,
            pct: None,
        }
    }

    /// 进度：顶部原文 + 条目「正在发送…」+ 百分比
    fn progress(top: String, pct: u8) -> Self {
        Self {
            top,
            row: Some("正在发送…".into()),
            terminal: None,
            pct: Some(pct),
        }
    }

    /// 终态：顶部原文 + 条目终态文案 + 图标类型
    fn terminal(top: impl Into<String>, row: &str, kind: TerminalKind) -> Self {
        Self {
            top: top.into(),
            row: Some(row.to_string()),
            terminal: Some(kind),
            pct: None,
        }
    }

    /// 纯提示（只更新顶部，不动条目）
    fn notice(top: impl Into<String>) -> Self {
        Self {
            top: top.into(),
            row: None,
            terminal: None,
            pct: None,
        }
    }
}

pub struct Ui {
    pub app: adw::Application,
    pub config: RefCell<config::Config>,
    /// 当前接收服务的命令发送端；重启服务时会换成新通道。
    pub cmd_tx: RefCell<async_channel::Sender<Command>>,
    pub events_rx: async_channel::Receiver<Event>,
    pub tray_tx: async_channel::Sender<TrayState>,
    pub tray_state: RefCell<TrayState>,
    pub ui_rx: async_channel::Receiver<UiCommand>,
    #[allow(deprecated)]
    pub window: RefCell<Option<adw::ApplicationWindow>>,
    /// 设置窗「接收服务」状态行的弱引用，用于让副标题实时跟随服务状态。
    /// 设置窗 hide_on_close 只创建一次，用弱引用避免窗口销毁后悬空。
    pub status_row: RefCell<Option<glib::WeakRef<adw::ActionRow>>>,
    /// 只反映服务状态的最短描述（不含传输进度），供设置窗晚开时初始化。
    pub service_status: RefCell<String>,
    pub send_panel: RefCell<Option<Rc<SendPanel>>>,
    pub send_tx: async_channel::Sender<SendIntent>,
    pub send_status_rx: async_channel::Receiver<SendStatus>,
    /// 当前在途发送任务的后端控制句柄：取消按钮/面板关闭时调用 send_cancel。
    /// 用 Rc 是因为发送任务的事件循环闭包与 Ui 要共享同一份句柄：任务结束时
    /// 闭包清空它，取消/关闭时 Ui 读取它。
    pub send_control: Rc<RefCell<Option<mta_rs_sender::SendControl>>>,
    pub downloading: Cell<bool>,
    /// 已为该 task 发过"传输中（带取消按钮）"通知，避免每次进度刷新都重弹横幅。
    pub progress_notified: RefCell<HashMap<String, ()>>,
    pub last_ble: Cell<Option<u16>>,
    pub texts: RefCell<HashMap<String, String>>,
    pub quitting: Cell<bool>,
    pub service_alive: Cell<bool>,
    /// 重启服务时置 true：Stopped 事件是预期的，不弹「已停止」提示。
    restarting: Cell<bool>,
    /// 当前接收服务线程句柄，重启时用来等待旧实例释放广播槽位。
    service_handle: RefCell<Option<std::thread::JoinHandle<()>>>,
    /// 适配器是否上电。关蓝牙后要忽略心跳的 `Ble`，否则 30 s 后又被刷回绿色。
    pub bt_on: Cell<bool>,
    unblocking: Cell<bool>,
    /// 广播注册失败通知的节流时间，避免 3s 重试刷屏。
    adv_notify_at: Cell<Option<Instant>>,
    system_bus: RefCell<Option<gio::DBusConnection>>,
    shutdown_sub: RefCell<Option<gio::SignalSubscription>>,
    hold_guard: RefCell<Option<gio::ApplicationHoldGuard>>,
    events_tx: async_channel::Sender<Event>,
    /// 运行时日志级别切换句柄（设置窗口使用）。
    pub log_handle: logging::LogHandle,
}

impl Ui {
    fn new(app: adw::Application, log_handle: logging::LogHandle) -> Self {
        let cfg = config::load();
        let (events_tx, events_rx) = async_channel::unbounded();
        let (cmd_tx, _cmd_rx) = async_channel::unbounded();
        let (ui_tx, ui_rx) = async_channel::unbounded();
        let (send_tx, send_rx) = async_channel::unbounded::<SendIntent>();
        let (send_status_tx, send_status_rx) = async_channel::unbounded::<SendStatus>();
        let tray_tx = tray::spawn(ui_tx);
        // 在途发送任务的后端控制句柄：Ui 字段与发送任务闭包共享同一 Rc，
        // cancel-send action / 面板取消 / 关闭面板都从这里取 SendControl。
        let send_control: Rc<RefCell<Option<mta_rs_sender::SendControl>>> =
            Rc::new(RefCell::new(None));
        // 发送任务：SendIntent → mta-rs-sender 服务 → 通知进度/结果。
        {
            let app = app.downgrade();
            let status_tx = send_status_tx.clone();
            let app_send_control = send_control.clone();
            // 同一时间只允许一个发送任务：旧任务若卡在 BLE 连接，它的失败事件
            // 会在几分钟后冒出来覆盖新任务的状态（真机踩过：显示"发送失败"
            // 但新任务其实正在传输）。用 busy 标记串行化，事件通道也就不会串。
            let busy = Rc::new(Cell::new(false));
            glib::spawn_future_local(async move {
                while let Ok(intent) = send_rx.recv().await {
                    let Some(app) = app.upgrade() else { break };
                    if busy.get() {
                        let _ = status_tx.try_send(SendStatus::notice(
                            "已有发送任务进行中，请等待当前任务结束（或点「取消发送」）",
                        ));
                        continue;
                    }
                    busy.set(true);
                    tracing::info!(
                        "[SEND] 开始发送: {} -> {} ({} 个文件)",
                        intent.device.name,
                        intent.device.address,
                        intent.files.len()
                    );
                    let (ev_tx, ev_rx) = async_channel::unbounded::<mta_rs_sender::Event>();
                    let handle = mta_rs_sender::service::spawn(
                        mta_rs_sender::SendJob {
                            device: intent.device.clone(),
                            files: intent.files.clone(),
                            sender_name: intent.sender_name.clone(),
                            auto_resend_credentials: intent.auto_resend_credentials,
                            go_freq_policy: intent.go_freq_policy.clone(),
                            cancel: intent.cancel.clone(),
                        },
                        ev_tx,
                    );
                    // 保存后端控制句柄：面板行内取消 / 通知取消 / 关闭面板时
                    // 统一走 handle.control().send_cancel()（先发 status 再断网）。
                    *app_send_control.borrow_mut() = Some(handle.control());
                    notify::send_started(&app, &intent.device.name, intent.files.len());
                    let ui_app = app.clone();
                    let device_name = intent.device.name.clone();
                    let status_tx = status_tx.clone();
                    let busy = busy.clone();
                    // 内层事件循环任务结束时也要清空控制句柄；单独克隆一份，
                    // 不能 move 外层循环的 app_send_control（否则下一轮迭代
                    // 在 :204 处 use of moved value）。
                    let app_send_control = app_send_control.clone();
                    glib::spawn_future_local(async move {
                        let mut last_pct = 0u8;
                        // 是否已收到第一个 WaitingReceiver：作为条目终态归因的
                        // 阶段分界——之前 Failed 归「服务异常」，之后归「连接失败」。
                        let mut wss_started = false;
                        while let Ok(ev) = ev_rx.recv().await {
                            match ev {
                                mta_rs_sender::Event::Preparing { device } => {
                                    let text = format!(
                                        "正在建立 Wi-Fi Direct（P2P GO），等待 {device} 加入…"
                                    );
                                    let _ = status_tx.try_send(SendStatus::stage(text, "创建传输通道…"));
                                }
                                mta_rs_sender::Event::WaitingReceiver { port, ip, ssid, psk } => {
                                    wss_started = true;
                                    let text = format!(
                                        "凭据已写入：WiFi {ssid} 密码 {psk}，等待手机连接 {ip}:{port}…"
                                    );
                                    let _ = status_tx.try_send(SendStatus::stage(text, "等待设备接入…"));
                                }
                                mta_rs_sender::Event::RequestSent => {
                                    let _ = status_tx.try_send(SendStatus::stage(
                                        "已发送传输请求，等待手机下载…",
                                        "等待接收…",
                                    ));
                                }
                                mta_rs_sender::Event::Progress { transferred, total } => {
                                    let pct = if total > 0 {
                                        (transferred.saturating_mul(100) / total).min(100) as u8
                                    } else { 0 };
                                    if pct >= last_pct + 10 || transferred == total {
                                        last_pct = pct;
                                        let top = format!("发送中 {pct}%");
                                        let _ = status_tx.try_send(SendStatus::progress(top.clone(), pct));
                                        notify::send_progress(&ui_app, &device_name, pct, transferred, total);
                                    }
                                }
                                mta_rs_sender::Event::Completed => {
                                    *app_send_control.borrow_mut() = None;
                                    busy.set(false);
                                    let _ = status_tx.try_send(SendStatus::terminal(
                                        "发送完成，对端已确认",
                                        "发送成功",
                                        TerminalKind::Success,
                                    ));
                                    notify::send_completed(&ui_app, &device_name);
                                }
                                mta_rs_sender::Event::Rejected { reason } => {
                                    *app_send_control.borrow_mut() = None;
                                    busy.set(false);
                                    // 终态文案按 reason 优先映射，不受阶段影响。
                                    let row = match reason.trim() {
                                        "user refuse" => "对方已拒绝",
                                        "user interrupt" => "对方已取消",
                                        r if r.contains("no response") => "对方无响应",
                                        _ => "发送失败",
                                    };
                                    let _ = status_tx.try_send(SendStatus::terminal(
                                        format!("对端拒绝: {reason}"),
                                        row,
                                        TerminalKind::Fail,
                                    ));
                                    notify::send_failed(&ui_app, &format!("对端拒绝: {reason}"));
                                }
                                mta_rs_sender::Event::Incomplete => {
                                    *app_send_control.borrow_mut() = None;
                                    busy.set(false);
                                    let _ = status_tx.try_send(SendStatus::terminal(
                                        "对端报告文件未收齐",
                                        "文件传输缺失",
                                        TerminalKind::Fail,
                                    ));
                                    notify::send_failed(&ui_app, "对方未收齐文件");
                                }
                                mta_rs_sender::Event::Cancelled => {
                                    *app_send_control.borrow_mut() = None;
                                    busy.set(false);
                                    let _ = status_tx.try_send(SendStatus::terminal(
                                        "已取消发送（已通知对端）",
                                        "取消发送",
                                        TerminalKind::Cancelled,
                                    ));
                                }
                                mta_rs_sender::Event::Failed { reason } => {
                                    *app_send_control.borrow_mut() = None;
                                    busy.set(false);
                                    // anyhow 错误链很长（含 GDBus 底层原始报错如
                                    // "the target object was either not present or removed"），
                                    // 顶部状态行只显示简短的用户可读提示；完整链仍进桌面通知供诊断。
                                    let brief = if reason.contains("mta-rs-p2p-helper.service 不可用") {
                                        "服务异常：mta-rs-p2p-helper.service 不可用".to_string()
                                    } else if reason.contains("连接接收端蓝牙") {
                                        "连接接收端蓝牙超时/失败".to_string()
                                    } else {
                                        reason.clone()
                                    };
                                    // 条目终态归因：按 WSS 阶段分（no response 走 Rejected 分支）。
                                    let row = if wss_started {
                                        "连接失败"
                                    } else {
                                        "服务异常"
                                    };
                                    let _ = status_tx.try_send(SendStatus::terminal(
                                        format!("发送失败: {brief}"),
                                        row,
                                        TerminalKind::Fail,
                                    ));
                                    notify::send_failed(&ui_app, &reason);
                                }
                                mta_rs_sender::Event::Finished => {
                                    *app_send_control.borrow_mut() = None;
                                    busy.set(false);
                                }
                            }
                        }
                        // 事件通道关闭（任务线程结束）→ 释放发送权与控制句柄。
                        *app_send_control.borrow_mut() = None;
                        busy.set(false);
                    });
                }
            });
        }

        Self {
            app,
            config: RefCell::new(cfg),
            cmd_tx: RefCell::new(cmd_tx),
            events_rx,
            tray_tx,
            tray_state: RefCell::new(TrayState::default()),
            ui_rx,
            window: RefCell::new(None),
            status_row: RefCell::new(None),
            service_status: RefCell::new("正在启动…".into()),
            send_panel: RefCell::new(None),
            send_tx,
            send_status_rx,
            send_control,
            downloading: Cell::new(false),
            progress_notified: RefCell::new(HashMap::new()),
            last_ble: Cell::new(None),
            texts: RefCell::new(HashMap::new()),
            quitting: Cell::new(false),
            service_alive: Cell::new(false),
            restarting: Cell::new(false),
            service_handle: RefCell::new(None),
            bt_on: Cell::new(true),
            unblocking: Cell::new(false),
            adv_notify_at: Cell::new(None),
            system_bus: RefCell::new(None),
            shutdown_sub: RefCell::new(None),
            hold_guard: RefCell::new(None),
            events_tx,
            log_handle,
        }
    }

    fn start(self: &Rc<Self>) {
        *self.hold_guard.borrow_mut() = Some(self.app.hold());
        gtk::Window::set_default_icon_name(APP_ID);

        // 发送状态全局唯一消费 task：只在这里 recv，避免旧面板的 clone receiver
        // 与新面板竞争导致状态（尤其较晚到达的蓝牙失败）被已销毁的旧面板吃掉。
        // 面板不存在时丢弃状态（在途任务结果由通知呈现）。
        {
            let rx = self.send_status_rx.clone();
            let weak = Rc::downgrade(self);
            glib::spawn_future_local(async move {
                while let Ok(status) = rx.recv().await {
                    let Some(ui) = weak.upgrade() else { break };
                    {
                        let guard = ui.send_panel.borrow();
                        if let Some(panel) = guard.as_ref() {
                            panel.show_status(&status);
                        }
                    }
                }
            });
        }
        config::ensure_download_dir(&self.config.borrow());

        // 行内取消按钮：抹掉 Button 自带灰底/边框/阴影，环形背景与高亮由
        // send_panel.rs 的 draw_func 按 state-flags 绘制；这里只管图标颜色。
        // hover/focus → 图标红；pressed(active) → 图标取设备条目背景色（融入环的实红底）。
        if let Some(display) = gtk::gdk::Display::default() {
            let provider = gtk::CssProvider::new();
            provider.load_from_data(
                ".mta-cancel-icon { background: none; border: none; box-shadow: none; } \
                 .mta-cancel-icon:hover, .mta-cancel-icon:focus { color: #e03333; } \
                 .mta-cancel-icon:active { color: #f6f5f4; } \
                 .mta-brand-icon { min-width: 44px; min-height: 44px; max-width: 44px; max-height: 44px; } \
                 .mta-info-box { background-color: #f0f0f0; border-radius: 12px; } \
                 .mta-success-icon { color: #21c45a; } \
                 .mta-fail-icon { color: #e03333; }",
            );
            gtk::style_context_add_provider_for_display(
                &display,
                &provider,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
        }

        // 首次启动记录网卡/驱动/能力；后续启动比对，变化时更新能力位。
        // 必须在 spawn_service 之前完成，保证第一次广播注册就用上新能力位。
        let cap = mta_rs_io::capability::refresh();
        tracing::info!(
            "[CAP] 能力探测结果: {} 个无线网卡, flags=0x{:02x}, needs_refresh={}",
            cap.record().nics.len(),
            cap.record().flags,
            cap.needs_adv_refresh()
        );

        self.register_actions();
        self.push_tray(TrayState {
            headline: "正在启动…".into(),
            detail: "初始化蓝牙广播".into(),
            attention: false,
        });
        self.spawn_service();
        self.spawn_event_loops();
        self.watch_system_shutdown();
    }

    /// 系统关机/重启时 logind 会先发 PrepareForShutdown。
    /// 必须主动走正常退出流程，否则 bluetoothd 先停，后台线程会报
    /// 「广播重注册失败 / D-Bus is shutting down」并弹启动失败通知。
    fn watch_system_shutdown(self: &Rc<Self>) {
        let conn = match gio::bus_get_sync(gio::BusType::System, gio::Cancellable::NONE) {
            Ok(c) => c,
            Err(e) => {
                tracing::warn!("连接系统 D-Bus 失败，无法监听关机: {e}");
                return;
            }
        };
        let ui = self.clone();
        let sub = conn.subscribe_to_signal(
            Some("org.freedesktop.login1"),
            Some("org.freedesktop.login1.Manager"),
            Some("PrepareForShutdown"),
            Some("/org/freedesktop/login1"),
            None,
            gio::DBusSignalFlags::NONE,
            move |sig| {
                let shutting_down = sig
                    .parameters
                    .child_value(0)
                    .get::<bool>()
                    .unwrap_or(false);
                if shutting_down {
                    tracing::info!("检测到系统关机/重启，主动退出接收服务");
                    ui.quit();
                }
            },
        );
        *self.system_bus.borrow_mut() = Some(conn);
        *self.shutdown_sub.borrow_mut() = Some(sub);
    }

    fn spawn_service(self: &Rc<Self>) {
        let cfg = self.config.borrow().clone();
        // 把设置里的品牌位传给广播层：主广播 ServiceData UUID 低字节 = adv_brand（默认 0 未知）。
        // 注意：`parse_u8_env` 按十六进制解析，写入也必须用十六进制（与 MTA_ADV_FLAGS 一致）。
        std::env::set_var("MTA_ADV_BRAND", format!("{:#04x}", cfg.adv_brand));
        tracing::info!(
            "[ADV] 本机声明品牌 = 0x{:02x}（{}）",
            cfg.adv_brand,
            mta_rs_core::brand::brand_name(cfg.adv_brand)
        );

        // 每次启动/重启都用全新的命令通道，旧服务的接收端随 shutdown 自然释放。
        // 事件通道保持不变：spawn_event_loops 里的 events_rx 一直有效。
        let (cmd_tx, cmd_rx) = async_channel::unbounded::<Command>();
        *self.cmd_tx.borrow_mut() = cmd_tx;
        self.service_alive.set(true);

        let handle = service::spawn(
            ServiceConfig {
                download_dir: cfg.download_dir(),
                auto_accept: cfg.auto_accept,
                encrypt_receive: cfg.encrypt_receive,
                device_name: self.device_display_name(),
            },
            self.events_tx.clone(),
            cmd_rx,
        );
        *self.service_handle.borrow_mut() = Some(handle);
    }

    /// 重启接收服务：先通知旧服务注销广播/GATT，等其线程退出后再拉起新服务。
    /// 用于设置里的「重启服务」按钮，也用于能力变化后的广播参数重新配置。
    fn restart_service(self: &Rc<Self>) {
        if self.restarting.replace(true) {
            return;
        }
        tracing::info!("[UI] 重启接收服务（重新读取品牌/能力位并注册广播）");
        self.push_service(
            "正在重启服务…",
            "重新配置蓝牙广播参数".into(),
            // 重启期间服务处于异常（不可用）状态：托盘变灰，但由 restarting
            // 标记保证不弹通知；设置窗状态行由 push_service 同步更新。
            true,
        );
        let timeout = self.config.borrow().shutdown_timeout();
        let _ = self.cmd_tx.borrow().try_send(Command::Shutdown { timeout });

        let ui = self.clone();
        glib::timeout_add_seconds_local_once(2, move || {
            // 等待旧线程退出（最多再给 1s），避免两个实例抢同一个广播槽位。
            if let Some(handle) = ui.service_handle.borrow_mut().take() {
                let (done_tx, done_rx) = async_channel::bounded::<()>(1);
                std::thread::spawn(move || {
                    let _ = handle.join();
                    let _ = done_tx.try_send(());
                });
                // 这里已经在主循环，不再阻塞等待；若旧线程仍在跑，再延后一小段。
                let ui2 = ui.clone();
                glib::spawn_future_local(async move {
                    let _ = done_rx.recv().await;
                    ui2.finish_restart();
                });
            } else {
                ui.finish_restart();
            }
        });
    }

    fn finish_restart(self: &Rc<Self>) {
        // 重新探测一次：如果用户刚换了网卡，这里能立刻反映到能力位。
        let cap = mta_rs_io::capability::refresh();
        tracing::info!("[CAP] 重启后能力位 = 0x{:02x}", cap.record().flags);
        self.spawn_service();
        // 旧服务的 Stopped 事件可能还在队列里，稍后再清除重启标记，
        // 避免把预期的旧实例退出误报成「接收服务已停止」。
        let ui = self.clone();
        glib::timeout_add_seconds_local_once(1, move || {
            ui.restarting.set(false);
        });
    }

    fn register_actions(self: &Rc<Self>) {
        let app = self.app.clone();

        {
            let ui = self.clone();
            add_string_action(&app, "accept-transfer", move |task_id| {
                let _ = ui.cmd_tx.borrow().try_send(Command::Decide {
                    task_id: task_id.to_string(),
                    accept: true,
                });
            });
        }
        {
            let ui = self.clone();
            let action = gio::SimpleAction::new("reset-bluetooth", None);
            action.connect_activate(move |_, _| ui.request_reset_bluetooth());
            app.add_action(&action);
        }
        {
            let ui = self.clone();
            add_string_action(&app, "reject-transfer", move |task_id| {
                let _ = ui.cmd_tx.borrow().try_send(Command::Decide {
                    task_id: task_id.to_string(),
                    accept: false,
                });
                notify::withdraw(&ui.app, task_id);
            });
        }
        {
            let ui = self.clone();
            add_string_action(&app, "cancel-transfer", move |task_id| {
                let _ = ui.cmd_tx.borrow().try_send(Command::CancelTransfer {
                    task_id: task_id.to_string(),
                });
                notify::withdraw_progress(&ui.app, task_id);
                ui.push_tray(TrayState {
                    headline: "正在取消接收…".into(),
                    detail: "已通知发送端停止传输".into(),
                    attention: false,
                });
            });
        }
        {
            let ui = self.clone();
            let action = gio::SimpleAction::new("unblock-bluetooth", None);
            action.connect_activate(move |_, _| ui.request_unblock());
            app.add_action(&action);
        }
        {
            let ui = self.clone();
            let action = gio::SimpleAction::new("open-folder", None);
            action.connect_activate(move |_, _| ui.open_download_dir());
            app.add_action(&action);
        }
        {
            // 发送通知的「取消发送」按钮：走后端 SendControl::send_cancel。
            let ui = self.clone();
            let action = gio::SimpleAction::new("cancel-send", None);
            action.connect_activate(move |_, _| {
                let _ = ui.cancel_current_send();
            });
            app.add_action(&action);
        }
        {
            let ui = self.clone();
            let action = gio::SimpleAction::new("send-files", None);
            action.connect_activate(move |_, _| {
                // 备用入口（未挂到菜单）：需要时可通过 app.send-files 动作弹文件选择框。
                let dialog = gtk::FileDialog::new();
                dialog.set_title("选择要发送的文件");
                let ui = ui.clone();
                dialog.open_multiple(
                    None::<&gtk::Window>,
                    None::<&gio::Cancellable>,
                    move |res| {
                        let Ok(files) = res else { return };
                        let paths: Vec<std::path::PathBuf> = files
                            .iter::<gio::File>()
                            .filter_map(|f| f.ok()?.path())
                            .collect();
                        if !paths.is_empty() {
                            send_panel::present(&ui, paths);
                        }
                    },
                );
            });
            app.add_action(&action);
        }
        {
            let ui = self.clone();
            let action = gio::SimpleAction::new("settings", None);
            action.connect_activate(move |_, _| settings::present(&ui));
            app.add_action(&action);
        }
        {
            let ui = self.clone();
            let action = gio::SimpleAction::new("restart-service", None);
            action.connect_activate(move |_, _| ui.restart_service());
            app.add_action(&action);
        }
        {
            let ui = self.clone();
            let action = gio::SimpleAction::new("quit", None);
            action.connect_activate(move |_, _| ui.quit());
            app.add_action(&action);
        }
        {
            let ui = self.clone();
            add_string_action(&app, "copy-text", move |task_id| {
                let text = ui.texts.borrow().get(task_id).cloned();
                if let (Some(text), Some(display)) =
                    (text, gtk::gdk::Display::default())
                {
                    display.clipboard().set_text(&text);
                }
            });
        }
    }

    fn spawn_event_loops(self: &Rc<Self>) {
        let ui = self.clone();
        glib::spawn_future_local(async move {
            loop {
                match ui.events_rx.recv().await {
                    Ok(ev) => ui.on_event(ev),
                    Err(_) => break,
                }
            }
        });

        let ui = self.clone();
        glib::spawn_future_local(async move {
            while let Ok(cmd) = ui.ui_rx.recv().await {
                match cmd {
                    UiCommand::OpenFolder => ui.open_download_dir(),
                    UiCommand::Settings => settings::present(&ui),
                    UiCommand::UnblockBluetooth => ui.request_unblock(),
                    UiCommand::ResetBluetooth => ui.request_reset_bluetooth(),
                    UiCommand::Quit => ui.quit(),
                }
            }
        });
    }

    fn on_event(self: &Rc<Self>, ev: Event) {
        match ev {
            Event::Started { device_name, .. } => {
                self.service_alive.set(true);
                self.bt_on.set(true);
                notify::bluetooth_unblocked(&self.app);
                self.last_ble.set(Some(1));
                notify::ble_restored(&self.app);
                notify::adv_restored(&self.app);
                self.adv_notify_at.set(None);
                self.push_service(
                    "等待手机发送",
                    format!("蓝牙广播中 · {device_name}"),
                    false,
                );
            }
            Event::DeviceName { name } => {
                if !self.downloading.get() {
                    self.push_service(
                        "等待手机发送",
                        format!("蓝牙广播中 · {name}"),
                        false,
                    );
                }
            }
            Event::WaitingBluetooth { blocked } => {
                self.service_alive.set(true);
                self.bt_on.set(false);
                if blocked {
                    notify::bluetooth_blocked(&self.app);
                }
                let headline = if blocked {
                    "蓝牙被软阻塞"
                } else {
                    "等待蓝牙开启"
                };
                let detail = if blocked {
                    "GNOME 快捷设置里把蓝牙关再开，或在终端执行：rfkill unblock bluetooth".into()
                } else {
                    "打开蓝牙后会自动开始广播".into()
                };
                self.push_service(headline, detail, true);
            }
            Event::Power { on, blocked } => {
                self.bt_on.set(on);
                if on {
                    notify::bluetooth_unblocked(&self.app);
                    if !self.downloading.get() {
                        self.push_service(
                            "等待手机发送",
                            format!(
                                "蓝牙广播中 · 保存到 {}",
                                self.config.borrow().download_dir
                            ),
                            false,
                        );
                    }
                } else {
                    if blocked {
                        notify::bluetooth_blocked(&self.app);
                    }
                    let headline = if blocked {
                        "蓝牙被软阻塞"
                    } else {
                        "等待蓝牙开启"
                    };
                    let detail = if blocked {
                        "GNOME 快捷设置里把蓝牙关再开，或在终端执行：rfkill unblock bluetooth".into()
                    } else {
                        "打开蓝牙后会自动开始广播".into()
                    };
                    self.push_service(headline, detail, true);
                }
            }
            Event::Ble { instances } => {
                // 关蓝牙时 BlueZ 不会注销广播客户端，ActiveInstances 仍是 1；
                // 心跳会一直报「正常」，这里必须忽略，否则红色状态会被刷回绿色。
                if !self.bt_on.get() {
                    return;
                }
                let prev = self.last_ble.replace(instances);
                match instances {
                    Some(0) => {
                        self.push_service(
                            "蓝牙广播丢失",
                            "手机搜不到本机；请重启应用或蓝牙服务".into(),
                            true,
                        );
                        if prev != Some(0) {
                            notify::bluetooth_retry_notification(
                                &self.app,
                                "蓝牙广播已丢失",
                                "手机将搜不到本机。可点通知里的「重置蓝牙」按钮（需管理员授权，\
                                 会短暂断开其他蓝牙设备），或手动关闭再打开蓝牙。",
                            );
                        }
                    }
                    Some(n) if n > 1 => {
                        self.push_service(
                            &format!("广播实例 {n}（泄漏）"),
                            "若手机搜不到，可点通知里的「重置蓝牙」按钮（需管理员授权），或执行 systemctl try-restart bluetooth".into(),
                            true,
                        );
                    }
                    Some(_) => {
                        notify::ble_restored(&self.app);
                        if !self.downloading.get() {
                            self.push_service(
                                "等待手机发送",
                                format!("蓝牙广播中 · 保存到 {}", self.config.borrow().download_dir),
                                false,
                            );
                        }
                    }
                    None => {
                        self.push_service(
                            "读不到广播状态",
                            "BlueZ 心跳无响应".into(),
                            true,
                        );
                    }
                }
            }
            Event::AdvRetrying { message } => {
                // 退出或重启过程中广播暂未就绪是预期现象，不弹通知、也不把
                // 托盘刷成异常（重启的灰色由 restart_service 负责设置）。
                if self.quitting.get() || self.restarting.get() {
                    return;
                }
                self.service_alive.set(true);
                self.bt_on.set(true);
                // 服务每 3s 重试，通知最多每分钟一次；托盘一直保持提示。
                let now = Instant::now();
                let notify_now = self
                    .adv_notify_at
                    .get()
                    .map(|t| now.duration_since(t) >= Duration::from_secs(60))
                    .unwrap_or(true);
                if notify_now {
                    self.adv_notify_at.set(Some(now));
                    notify::bluetooth_retry_notification(
                        &self.app,
                        "蓝牙广播未启动",
                        "请在系统设置里把蓝牙开关关闭再打开，程序会自动重试。\n\
                         若仍失败，可点通知里的「重置蓝牙」按钮（需管理员授权，\
                         必要时会重启蓝牙服务，其他蓝牙设备可能短暂断开）。",
                    );
                }
                self.push_service(
                    "蓝牙广播未启动",
                    "请手动关闭再打开蓝牙；程序会自动重试；\
                      仍失败可点通知里的「重置蓝牙」".into(),
                    true,
                );
                tracing::warn!("[ADV] {message}");
            }
            Event::Session(se) => self.on_session(se),
            Event::Error { message } => {
                // 关机/退出或重启过程中 bluetoothd 先停，错误是预期的，不通知用户。
                if self.quitting.get() || self.restarting.get() {
                    tracing::info!("退出/重启中忽略服务错误: {message}");
                    return;
                }
                self.service_alive.set(false);
                self.downloading.set(false);
                notify::startup_error(&self.app, &message);
                self.push_service("接收服务未运行", message, true);
            }
            Event::Stopped => {
                tracing::info!("[UI] 收到 Event::Stopped");
                self.service_alive.set(false);
                if self.quitting.get() {
                    self.app.quit();
                } else if self.restarting.get() {
                    // 重启过程中的旧实例退出是预期的，不提示「已停止」。
                    tracing::info!("[UI] 旧服务已退出，等待新服务启动");
                } else {
                    self.push_service(
                        "接收服务已停止",
                        "可在设置 → 状态里点「重启服务」".into(),
                        true,
                    );
                }
            }
        }
    }

    fn on_session(self: &Rc<Self>, se: SessionEvent) {
        match se {
            SessionEvent::Request {
                task_id,
                files,
                total_size,
            } => {
                self.downloading.set(true);
                self.progress_notified.borrow_mut().remove(&task_id);
                let auto = self.config.borrow().auto_accept;
                notify::request(&self.app, &task_id, &files, total_size, auto);
                self.push_tray(TrayState {
                    headline: if auto {
                        "正在接收…".into()
                    } else {
                        "等待接收确认".into()
                    },
                    detail: format!(
                        "{} · {}",
                        files
                            .first()
                            .map(|f| f.name.clone())
                            .unwrap_or_else(|| "文件".into()),
                        notify::human_size(total_size)
                    ),
                    attention: false,
                });
            }
            SessionEvent::Progress {
                task_id,
                transferred,
                total,
            } => {
                let pct = if total > 0 {
                    (transferred.saturating_mul(100) / total).min(100)
                } else {
                    0
                };
                self.push_tray(TrayState {
                    headline: if total > 0 {
                        format!("接收中 {pct}%")
                    } else {
                        "接收中…".to_string()
                    },
                    detail: format!(
                        "{} / {}",
                        notify::human_size(transferred),
                        if total > 0 {
                            notify::human_size(total)
                        } else {
                            "?".into()
                        }
                    ),
                    attention: false,
                });
                // 进度通知只发一次（带取消按钮），后续进度只更新托盘，
                // 避免每次刷新都重弹横幅导致点不到"取消传输"。
                if !self.progress_notified.borrow().contains_key(&task_id) {
                    self.progress_notified.borrow_mut().insert(task_id.clone(), ());
                    notify::transfer_started(&self.app, &task_id, None);
                }
            }
            SessionEvent::Saved { task_id, files } => {
                self.downloading.set(false);
                self.progress_notified.borrow_mut().remove(&task_id);
                let dir = self.config.borrow().download_dir();
                notify::saved(&self.app, &task_id, &files, &dir);
                self.push_tray(TrayState {
                    headline: "接收完成".into(),
                    detail: format!("{} 个文件已保存", files.len()),
                    attention: false,
                });
            }
            SessionEvent::Failed { task_id, reason } => {
                self.downloading.set(false);
                self.progress_notified.borrow_mut().remove(&task_id);
                notify::failed(&self.app, &task_id, &reason);
                self.push_tray(TrayState {
                    headline: "接收失败".into(),
                    detail: reason,
                    attention: true,
                });
            }
            // 连热点阶段失败时用户还没收到「收到文件」提醒，不弹「接收失败」横幅；
            // 只更新托盘状态，日志里已有 [WIFI] connection up 失败原因。
            SessionEvent::PreSessionFailed { reason, .. } => {
                self.push_tray(TrayState {
                    headline: "等待手机发送".into(),
                    detail: reason,
                    attention: false,
                });
            }
            SessionEvent::Rejected { task_id } => {
                self.downloading.set(false);
                self.progress_notified.borrow_mut().remove(&task_id);
                notify::withdraw(&self.app, &task_id);
                self.push_tray(TrayState {
                    headline: "已拒绝".into(),
                    detail: "等待手机发送".into(),
                    attention: false,
                });
            }
            SessionEvent::Incomplete {
                task_id,
                received,
                expected,
            } => {
                self.downloading.set(false);
                self.progress_notified.borrow_mut().remove(&task_id);
                let detail = match received {
                    Some(n) => format!("已收 {n} / 共 {expected} 个文件"),
                    None => format!("对方报告文件未收齐（共 {expected} 个）"),
                };
                notify::incomplete(&self.app, &task_id, &detail);
                self.push_tray(TrayState {
                    headline: "文件未收齐".into(),
                    detail,
                    attention: true,
                });
            }
            SessionEvent::PeerTerminated { task_id, reason } => {
                self.downloading.set(false);
                self.progress_notified.borrow_mut().remove(&task_id);
                notify::peer_terminated(&self.app, &task_id, &reason);
                self.push_tray(TrayState {
                    headline: "传输已终止".into(),
                    detail: format!("对方终止：{reason}"),
                    attention: true,
                });
            }
            SessionEvent::CancelledByUser { task_id } => {
                self.downloading.set(false);
                self.progress_notified.borrow_mut().remove(&task_id);
                notify::cancelled_by_user(&self.app, &task_id);
                self.push_tray(TrayState {
                    headline: "已取消接收".into(),
                    detail: "已通知发送端停止传输".into(),
                    attention: false,
                });
            }
            SessionEvent::Text { task_id, text } => {
                self.texts
                    .borrow_mut()
                    .insert(task_id.clone(), text.clone());
                notify::text(&self.app, &task_id, &text);
            }
        }
    }

    fn push_tray(&self, st: TrayState) {
        *self.tray_state.borrow_mut() = st.clone();
        let _ = self.tray_tx.try_send(st);
    }

    /// 更新设置窗「接收服务」状态行的副标题。
    /// 与托盘 detail 分开：托盘 detail 会被传输进度覆盖，而这里只反映服务状态。
    /// 设置窗是 hide_on_close、全局只创建一次，用弱引用避免窗口销毁后悬空；
    /// 窗口未打开时 upgrade 返回 None，直接跳过。
    fn set_service_status(&self, text: &str) {
        *self.service_status.borrow_mut() = text.to_owned();
        if let Some(row) = self.status_row.borrow().as_ref().and_then(|r| r.upgrade()) {
            row.set_subtitle(text);
        }
    }

    /// 服务级状态变化：用 headline 作为设置窗「接收服务」的短状态，
    /// 同时更新托盘。传输事件不走这里，避免把「接收中 45%」写进服务状态行。
    fn push_service(&self, headline: &str, detail: String, attention: bool) {
        self.set_service_status(headline);
        self.push_tray(TrayState {
            headline: headline.into(),
            detail,
            attention,
        });
    }

    fn request_unblock(self: &Rc<Self>) {
        if self.unblocking.replace(true) {
            return;
        }
        let (tx, rx) = async_channel::unbounded::<Result<(), String>>();
        std::thread::spawn(move || {
            let _ = tx.send_blocking(gnome_rfkill::unblock_bluetooth());
        });
        let ui = self.clone();
        glib::spawn_future_local(async move {
            if let Ok(res) = rx.recv().await {
                ui.unblocking.set(false);
                match res {
                    Ok(()) => {
                        tracing::info!("已解除蓝牙软阻塞，等待服务恢复");
                        notify::bluetooth_unblocked(&ui.app);
                    }
                    Err(e) => {
                        tracing::warn!("解除蓝牙软阻塞失败: {e}");
                        notify::unblock_failed(&ui.app, &e);
                    }
                }
            }
        });
    }

    /// 发送时显示的本机名称：设置里的自定义值优先，空则用系统设备名。
    pub fn device_display_name(&self) -> String {
        let custom = self.config.borrow().device_name.trim().to_string();
        if custom.is_empty() {
            mta_rs_core::system_device_name()
        } else {
            custom
        }
    }

    /// 若有在途发送任务，把它的状态转入通知（面板刷新/关闭时调用）。
    /// 判断依据与发送任务闭包一致：send_control 为 Some 表示任务未结束。
    pub fn send_in_background_if_active(&self) {
        if self.send_control.borrow().is_some() {
            // 目标设备名未在 Ui 中缓存，留空让通知显示通用文案；
            // 进度/完成仍由 send_progress/send_completed 用同一 id 更新。
            notify::send_in_background(&self.app, "", "");
            tracing::info!("[SEND] 在途任务状态已转入通知");
        }
    }

    /// 取消当前发送任务：走后端 SendControl::send_cancel（先发 status type=3，
    /// 再 cleanup 分组/BLE）。async 方法含 IO 等待，放到独立线程的一次性
    /// current_thread runtime 里跑，避免阻塞 GTK 主线程（照 CLI Ctrl-C 写法）。
    pub fn cancel_current_send(&self) -> bool {
        let control = self.send_control.borrow().clone();
        let Some(control) = control else {
            tracing::info!("[SEND] cancel-send：当前无在途任务，忽略");
            return false;
        };
        // 撤销「正在发送文件」通知（含通知上的「取消发送」按钮本身），
        // 避免任务已取消但通知仍停留/仍显示取消按钮。
        notify::withdraw_send(&self.app);
        std::thread::Builder::new()
            .name("mta-gtk-send-cancel".into())
            .spawn(move || {
                match tokio::runtime::Builder::new_current_thread().enable_all().build() {
                    Ok(rt) => rt.block_on(control.send_cancel()),
                    Err(e) => tracing::warn!("[SEND] 取消发送 runtime 创建失败: {e}"),
                }
            })
            .ok();
        tracing::info!("[SEND] 已触发 send_cancel");
        true
    }

    pub fn open_download_dir(&self) {
        let dir = self.config.borrow().download_dir();
        let _ = std::fs::create_dir_all(&dir);
        if let Err(e) = std::process::Command::new("xdg-open").arg(&dir).spawn() {
            tracing::warn!("打开目录失败 {}: {e}", dir.display());
        }
    }

    /// 蓝牙复位入口：由「重置蓝牙」系统通知按钮触发。
    /// 调用 root helper（系统 D-Bus + polkit 授权），优先只注销 MTA 自己的
    /// 广播/GATT，必要时才 try-restart bluetoothd；授权弹窗由系统统一处理。
    pub fn request_reset_bluetooth(self: &Rc<Self>) {
        let ui = self.clone();
        // D-Bus 调用 + polkit 可能弹密码框，阻塞；放到后台线程执行。
        // adw::Application 非 Send，不能进线程：用 async_channel 把结果传回主线程。
        tracing::info!("[SVC] 收到蓝牙复位请求，调用 root helper（polkit 可能弹窗）");
        let (tx, rx) = async_channel::bounded::<Result<String, String>>(1);
        glib::spawn_future_local(async move {
            if let Ok(result) = rx.recv().await {
                match result {
                    Ok(summary) => {
                        tracing::info!("[SVC] 蓝牙复位结果: {summary}");
                        tracing::info!("[SVC] 蓝牙服务已重置，接收服务会自动重试广播注册");
                        notify::adv_restored(&ui.app);
                    }
                    Err(e) => {
                        tracing::warn!("[SVC] 蓝牙重置失败: {e}");
                        notify::bluetooth_reset_failed(&ui.app, &e);
                    }
                }
            }
        });
        std::thread::spawn(move || {
            // send() 是 async，必须用 send_blocking 才能真的把结果送回主线程。
            let _ = tx.send_blocking(gnome_rfkill::reset_bluetooth());
        });
    }

    /// 立即清理发送端 BLE 并停止后端（供 GUI 按需调用）；
    /// 正常退出仍使用 [`Self::quit`] 的优雅关闭。
    pub fn force_shutdown(&self) {
        let _ = self.cmd_tx.borrow().try_send(Command::ForceShutdown);
    }

    pub fn quit(self: &Rc<Self>) {
        if self.quitting.get() {
            return;
        }
        self.quitting.set(true);
        let timeout = self.config.borrow().shutdown_timeout();
        let _ = self.cmd_tx.borrow().try_send(Command::Shutdown { timeout });
        if !self.service_alive.get() {
            self.app.quit();
            return;
        }
        // 等后端完成优雅关闭（发 type=3、注销广播/GATT）。有配置超时时，
        // 前端在其后多留 3s 兜底；未配置/0 表示不超时，不设前端兜底。
        if let Some(timeout) = timeout {
            let app = self.app.clone();
            let fallback = timeout + Duration::from_secs(3);
            glib::timeout_add_seconds_local_once(fallback.as_secs() as u32, move || {
                app.quit();
            });
        }
    }
}

fn add_string_action<F: Fn(&str) + 'static>(app: &adw::Application, name: &str, f: F) {
    let action = gio::SimpleAction::new(name, Some(VariantTy::STRING));
    action.connect_activate(move |_, param| {
        if let Some(s) = param.and_then(|v| v.get::<String>()) {
            f(&s);
        }
    });
    app.add_action(&action);
}
