//! 发送面板：文件管理器右键「用 MTA 发送」唤起，BLE 发现设备并展示。
//!
//! 这是任务性面板（不是常驻主窗口）：选中文件后打开，发现设备列表按 RSSI 排序。
//! 打开时先探测 P2P 能力：支持则走 Wi-Fi Direct；不支持时由设置决定是否允许
//! 用普通 AP 冒充，允许则继续扫描，否则直接拦截显示原因。
//!
//! 交互模型（2026-12-20 重构）：选中设备后**不切页**——设备列表继续刷新，
//! 进度/状态/取消按钮直接显示在被选中的那一行；其他设备仍可点选（串行发送：
//! 已有任务进行中时给出提示，不并发建组）。

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

use adw::prelude::*;
use gtk::glib;
use mta_rs_io::p2p_go::{self, SendLinkMode};
use mta_rs_io::scan::{spawn_scan_continuous, FoundDevice, ScanController};

use crate::{notify, SendStatus, TerminalKind, Ui};

/// 设备行图标边长（px），与进度环可见外径一致。GtkPicture 的自然尺寸等于
/// pixbuf 尺寸，set_size_request 只是最小值，必须先缩放 pixbuf 才不会按原图渲染。
const BRAND_ICON_SIZE: i32 = 44;
/// 进度环 DrawingArea 内容边长：可见外径 = 内容边长 − 线宽 = 44，与图标一致。
const RING_CONTENT_SIZE: i32 = 48;
/// 右侧 symbolic 图标统一像素尺寸（箭头/取消/终态 ✔✘）。
const ICON_CONTENT_SIZE: i32 = 16;

/// 按品牌 ID 返回品牌图标控件（图标文件名来自运行时资源 brands.json）。
///
/// 用 GtkPicture 而不是 GtkImage：AdwActionRow 的 prefix 会用 CSS
/// `-gtk-icon-size` 把 GtkImage 压到 16px，pixbuf 缩放/CSS min-width 都无效。
/// GtkPicture 不受该约束，但自然尺寸 = pixbuf 尺寸，故先把 pixbuf 缩到
/// BRAND_ICON_SIZE，再 set_size_request 固定，确保渲染为 44×44。
fn brand_image(brand: Option<u8>) -> gtk::Widget {
    use mta_rs_core::brand::brand_icon_file;
    let file = brand.map(brand_icon_file).unwrap_or_else(|| "device_default.png".to_string());
    // 图标文件来自运行时资源目录，不再 include_bytes! 编进二进制。
    let path = mta_rs_core::resources::resource(&format!("icons/brands/{file}"));
    match gdk_pixbuf::Pixbuf::from_file(&path) {
        Ok(pixbuf) => {
            let scaled = pixbuf
                .scale_simple(BRAND_ICON_SIZE, BRAND_ICON_SIZE, gdk_pixbuf::InterpType::Bilinear)
                .unwrap_or(pixbuf);
            let picture = gtk::Picture::new();
            picture.set_pixbuf(Some(&scaled));
            picture.set_content_fit(gtk::ContentFit::Contain);
            // 不跟随行高拉伸：发送中行被进度环撑高时图标仍保持 44×44。
            picture.set_valign(gtk::Align::Center);
            picture.set_halign(gtk::Align::Center);
            picture.set_size_request(BRAND_ICON_SIZE, BRAND_ICON_SIZE);
            // CSS 固定分配尺寸：set_size_request 只是最小值，行变高时 Contain
            // 会在更大框里重新居中导致图标位移；min/max 同时钉死避免该问题。
            picture.add_css_class("mta-brand-icon");
            picture.upcast::<gtk::Widget>()
        }
        Err(e) => {
            tracing::warn!("[SEND-PANEL] 品牌图标加载失败 ({file}): {e}");
            let img = gtk::Image::from_icon_name("bluetooth-symbolic");
            img.set_pixel_size(BRAND_ICON_SIZE);
            img.upcast::<gtk::Widget>()
        }
    }
}

/// 「下一步」箭头：系统 symbolic 图标，统一像素尺寸。
fn next_arrow_image() -> gtk::Image {
    let img = gtk::Image::from_icon_name("go-next-symbolic");
    img.set_pixel_size(ICON_CONTENT_SIZE);
    img
}

/// 选设备后的回调。
pub type DeviceSelectedFn =
    Rc<dyn Fn(&FoundDevice, &[PathBuf], SendLinkMode, bool, Arc<AtomicBool>)>;

/// 用户选择设备后要发送的意图，供后续传输层消费。
#[derive(Debug, Clone)]
pub struct SendIntent {
    pub device: FoundDevice,
    pub files: Vec<PathBuf>,
    /// 发送时写入 WSS `senderName` 的本机名称。
    pub sender_name: String,
    /// 面板打开时探测到的建网方式。
    pub link_mode: SendLinkMode,
    /// 设置里是否允许不支持 P2P 时用普通 AP 冒充。
    pub ap_p2p_emulation: bool,
    /// 设置里是否允许接收端未接入时自动重发凭据。
    pub auto_resend_credentials: bool,
    /// 本面板的取消标志：服务端在传输中检查它并先发 status 再断网。
    pub cancel: Arc<AtomicBool>,
}

/// 被选中设备那一行的 UI 状态：状态标签 + 环形进度绘制区 + 取消按钮。
#[derive(Clone)]
struct RowProgress {
    status: gtk::Label,
    ring: gtk::DrawingArea,
    cancel_btn: gtk::Button,
    /// 终态符号（成功 ✓ / 失败 ✗），叠在环中央。
    terminal_icon: gtk::Image,
    /// 进度环状态：百分比（0-100）+ 终态成功（绿满环 ✓）/ 失败（红满环 ✗）。
    pct: Rc<Cell<u8>>,
    done: Rc<Cell<bool>>,
    failed: Rc<Cell<bool>>,
    /// 覆盖层（ring + 取消按钮的父容器），是行的直接后缀子控件，移除时用它。
    overlay: gtk::Overlay,
}

/// 面板状态：UI 回调只需要这些 Rc 句柄，无需持有 Rc<SendPanel> 自身。
#[derive(Clone)]
struct PanelState {
    files: Rc<RefCell<Vec<PathBuf>>>,
    devices: Rc<RefCell<Vec<FoundDevice>>>,
    list: adw::PreferencesGroup,
    status: adw::StatusPage,
    stack: gtk::Stack,
    /// 常驻扫描控制器：面板存活期间一直扫（与 CLI 一致），刷新只 reset 不清线程。
    scan: Rc<ScanController>,
    blocked: Rc<Cell<bool>>,
    /// 当前建网方式；`None` = 被拦截，不能扫描/发送。
    mode: Rc<Cell<Option<SendLinkMode>>>,
    /// 设置里是否允许普通 AP 冒充（每次打开面板重新读取）。
    allow_ap: Rc<Cell<bool>>,
    cancel: Rc<RefCell<Option<Arc<AtomicBool>>>>,
    /// 顶部文件信息区（居中大字、无边框）：首个文件名。
    file_name_label: gtk::Label,
    /// 文件数量 / 总大小 / 建网方式。
    file_meta_label: gtk::Label,
    /// 发送状态（等待连接 / 正在发送 / 传输结果）。
    send_status_label: gtk::Label,
    /// 当前发送任务所在行的进度控件（按设备地址索引）。
    rows: Rc<RefCell<HashMap<String, RowProgress>>>,
    /// 设备列表行的弱引用（按地址索引）：发送中只更新行内容，不重建列表。
    list_rows: Rc<RefCell<HashMap<String, glib::WeakRef<adw::ActionRow>>>>,
    /// 每行「下一步」箭头的强引用（按地址索引）：ActionRow 的 suffix 不在
    /// last_child() 上，必须显式保存才能在发送时移除、终态时恢复，避免反复 add 堆积。
    arrows: Rc<RefCell<HashMap<String, gtk::Image>>>,
    /// 当前正在发送的设备地址；状态文本只更新这一行。
    active_addr: Rc<RefCell<Option<String>>>,
    /// 结果状态（✓/✗）后停止更新进度，但保留行内显示。
    finished: Rc<Cell<bool>>,
    /// 面板已关闭：停止轮询定时器，避免面板销毁后仍后台刷新。
    closed: Rc<Cell<bool>>,
    /// 快速轮询截止时刻：面板启动/手动刷新后 5 秒内实时(200ms)取列表，
    /// 之后降为每 2 秒一次。刷新时会把截止时刻推后 5 秒。
    fast_poll_until: Rc<RefCell<Instant>>,
    window: adw::ApplicationWindow,
    on_selected: Rc<RefCell<Option<DeviceSelectedFn>>>,
    /// 关闭面板回调（转 lib.rs：移除缓存实例）。
    on_close: Rc<RefCell<Option<Box<dyn Fn()>>>>,
    /// 取消发送回调（转 lib.rs：调用 SendControl::send_cancel）。
    on_cancel: Rc<RefCell<Option<Box<dyn Fn()>>>>,
    /// 刷新回调（转 lib.rs：把在途任务状态转入通知）。
    on_refresh: Rc<RefCell<Option<Box<dyn Fn()>>>>,
}

pub struct SendPanel {
    state: PanelState,
}

/// 打开（或更新）发送面板。
pub fn present(ui: &Rc<Ui>, files: Vec<PathBuf>) {
    tracing::info!("[SEND-PANEL] present: {} 个文件", files.len());
    if let Some(panel) = ui.send_panel.borrow().as_ref() {
        panel.add_files(files);
        panel.window().present();
        // 面板实例被缓存：设置/网卡能力可能在两次打开之间变化，
        // 这里重新探测 P2P 能力并按当前设置决定扫描还是拦截。
        panel.apply_gate(ui.config.borrow().ap_p2p_emulation);
        return;
    }
    let panel = SendPanel::new(
        &ui.app,
        files,
        mta_rs_core::truncate_device_name(&ui.device_display_name()),
    );
    {
        let tx = ui.send_tx.clone();
        let sender_name = ui.device_display_name();
        let config = ui.config.clone();
        panel.set_device_selected_callback(Rc::new(
            move |device, files, link_mode, ap_p2p_emulation, cancel| {
                let auto_resend_credentials = config.borrow().auto_resend_credentials;
                let _ = tx.try_send(SendIntent {
                    device: device.clone(),
                    files: files.to_vec(),
                    sender_name: sender_name.clone(),
                    link_mode,
                    ap_p2p_emulation,
                    auto_resend_credentials,
                    cancel,
                });
            },
        ));
    }
    {
        // 取消发送：走后端 SendControl::send_cancel（独立线程跑 async）。
        let ui = Rc::clone(ui);
        panel.set_cancel_callback(Box::new(move || ui.cancel_current_send()));
    }
    {
        // 刷新：有在途任务时把状态转入通知（任务本身继续跑）。
        let ui = Rc::clone(ui);
        panel.set_refresh_callback(Box::new(move || ui.send_in_background_if_active()));
    }
    {
        // 关闭面板：清缓存实例（下次打开重新 new + 重启扫描），在途任务转通知。
        let ui = Rc::clone(ui);
        panel.set_close_callback(Box::new(move || {
            ui.send_in_background_if_active();
            *ui.send_panel.borrow_mut() = None;
        }));
    }
    *ui.send_panel.borrow_mut() = Some(panel);
    if let Some(panel) = ui.send_panel.borrow().as_ref() {
        panel.window().present();
        // 打开面板即检测 P2P：支持则走 Wi-Fi Direct；不支持时只有设置里
        // 显式允许「用普通 AP 冒充」才继续扫描，否则直接拦截显示。
        panel.apply_gate(ui.config.borrow().ap_p2p_emulation);
    }
}

impl SendPanel {
    fn new(app: &adw::Application, files: Vec<PathBuf>, own_name: String) -> Self {
        let window = adw::ApplicationWindow::builder()
            .application(app)
            .title("发送到…")
            .default_width(520)
            .default_height(600)
            .build();
        // 任务窗口：不允许最大化/最小化，只保留关闭。
        window.set_resizable(false);

        let header = adw::HeaderBar::new();
        // 自己放一个关闭按钮，避免系统标题栏带出最大化/最小化。
        header.set_show_start_title_buttons(false);
        header.set_show_end_title_buttons(false);
        let close_btn = gtk::Button::builder()
            .icon_name("window-close-symbolic")
            .tooltip_text("关闭")
            .css_classes(["flat"])
            .build();
        {
            let window = window.clone();
            close_btn.connect_clicked(move |_| window.close());
        }
        header.pack_end(&close_btn);

        // 列表常驻：选中设备后不再切到 StatusPage，扫描更新继续刷新列表。
        // 用 PreferencesGroup 而非裸 ListBox：它自带 boxed-list + 带阴影的 frame，
        // 与上方信息区在视觉上分组。
        let list = adw::PreferencesGroup::new();
        // 用 AdwPreferencesPage 而非裸 GtkScrolledWindow：后者 overflow:hidden
        // 会把 PreferencesGroup 画在边界外的阴影裁掉；前者是 GNOME 设置里
        // 承载 PreferencesGroup 的专用容器，会给 group 预留边距、阴影完整。
        let page = adw::PreferencesPage::new();
        page.add(&list);
        page.set_vexpand(true);

        // StatusPage 只用于「无法发送 / 发现失败」等致命拦截，不再承载发送进度。
        let status = adw::StatusPage::new();
        status.set_title("正在发现设备");
        status.set_description(Some("请确保手机开启互传接收，并打开蓝牙"));

        // 顶部文件信息区：浅灰背景的信息卡片，文字水平居中。
        // 固定高度，文件名长短/状态文字变化时该区域不跳动。
        let file_name_label = gtk::Label::builder()
            .label("尚未选择文件")
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .wrap(false)
            .halign(gtk::Align::Center)
            .justify(gtk::Justification::Center)
            .build();
        let file_meta_label = gtk::Label::builder()
            .label("")
            .halign(gtk::Align::Center)
            .justify(gtk::Justification::Center)
            .build();
        file_meta_label.add_css_class("dim-label");
        let send_status_label = gtk::Label::builder()
            .label("等待选择设备")
            .halign(gtk::Align::Center)
            .justify(gtk::Justification::Center)
            .build();
        let info_box = gtk::Box::new(gtk::Orientation::Vertical, 6);
        info_box.set_height_request(160);
        info_box.set_vexpand(false);
        // Fill 让浅灰背景铺满整行宽度；label 各自 halign(Center) 实现文字居中。
        info_box.set_halign(gtk::Align::Fill);
        info_box.set_valign(gtk::Align::Center);
        info_box.set_margin_top(12);
        info_box.set_margin_bottom(6);
        info_box.add_css_class("mta-info-box");
        info_box.append(&file_name_label);
        info_box.append(&file_meta_label);
        info_box.append(&send_status_label);

        // PreferencesPage 自带边距，无需再手动设 margin（设了反而会裁阴影）。
        let stack = gtk::Stack::new();
        stack.add_titled(&page, Some("devices"), "设备");
        stack.add_titled(&status, Some("status"), "状态");
        stack.set_visible_child_name("devices");

        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&header);
        let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
        content.append(&info_box);
        content.append(&stack);
        toolbar.set_content(Some(&content));

        let actions = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        actions.set_halign(gtk::Align::End);
        actions.set_margin_top(6);
        actions.set_margin_bottom(12);
        actions.set_margin_start(12);
        actions.set_margin_end(12);
        let refresh = gtk::Button::with_label("刷新");
        let cancel = gtk::Button::with_label("取消");
        cancel.add_css_class("flat");
        actions.append(&refresh);
        actions.append(&cancel);

        let outer = gtk::Box::new(gtk::Orientation::Vertical, 0);
        outer.append(&toolbar);
        outer.append(&actions);
        window.set_content(Some(&outer));

        let state = PanelState {
            files: Rc::new(RefCell::new(files)),
            devices: Rc::new(RefCell::new(Vec::new())),
            list,
            status,
            stack,
            file_name_label,
            file_meta_label,
            send_status_label,
            scan: Rc::new(spawn_scan_continuous(own_name)),
            blocked: Rc::new(Cell::new(false)),
            mode: Rc::new(Cell::new(None)),
            allow_ap: Rc::new(Cell::new(false)),
            cancel: Rc::new(RefCell::new(None)),
            rows: Rc::new(RefCell::new(HashMap::new())),
            list_rows: Rc::new(RefCell::new(HashMap::new())),
            arrows: Rc::new(RefCell::new(HashMap::new())),
            active_addr: Rc::new(RefCell::new(None)),
            finished: Rc::new(Cell::new(false)),
            closed: Rc::new(Cell::new(false)),
            fast_poll_until: Rc::new(RefCell::new(Instant::now() + std::time::Duration::from_secs(5))),
            window: window.clone(),
            on_selected: Rc::new(RefCell::new(None)),
            on_close: Rc::new(RefCell::new(None)),
            on_cancel: Rc::new(RefCell::new(None)),
            on_refresh: Rc::new(RefCell::new(None)),
        };

        // 常驻扫描 + 分级取列表：面板启动/手动刷新后 5 秒内每 200ms 实时取，
        // 5 秒后降为每 2 秒一次。扫描线程在面板存活期间一直跑
        // （spawn_scan_continuous 在 state 构造时启动一次），这里只装一个
        // 200ms 定时器读 latest_list()，用「上次实际取列表的时刻」节流：
        // 快速期每次 tick 都取，常规期距上次 >=2s 才取。
        // 与 CLI 一致：只有列表**有变化**才更新 UI，避免重复渲染。
        {
            let s = state.clone();
            let mut last_fetch = Instant::now();
            glib::timeout_add_local(std::time::Duration::from_millis(200), move || {
                if s.closed.get() {
                    return glib::ControlFlow::Break; // 面板已关闭：停止轮询
                }
                let fast = Instant::now() < *s.fast_poll_until.borrow();
                let min_gap = if fast {
                    std::time::Duration::from_millis(200)
                } else {
                    std::time::Duration::from_secs(2)
                };
                if last_fetch.elapsed() >= min_gap {
                    last_fetch = Instant::now();
                    if !s.blocked.get() {
                        if let Some(found) = s.scan.latest_list() {
                            let changed = found != *s.devices.borrow();
                            if changed {
                                s.update_list(&found);
                            }
                        }
                    }
                }
                glib::ControlFlow::Continue
            });
        }

        {
            let s = state.clone();
            cancel.connect_clicked(move |_| s.cancel_send());
        }
        {
            let s = state.clone();
            refresh.connect_clicked(move |_| s.refresh());
        }
        {
            let s = state.clone();
            window.connect_close_request(move |_| {
                // 关闭面板：停止扫描 + 停轮询；有在途任务则通过回调转通知处理。
                s.on_close();
                glib::Propagation::Proceed
            });
        }

        state.render_header();
        Self { state }
    }

    pub fn window(&self) -> &adw::ApplicationWindow {
        &self.state.window
    }

    pub fn set_device_selected_callback(&self, cb: DeviceSelectedFn) {
        *self.state.on_selected.borrow_mut() = Some(cb);
    }

    /// 面板关闭回调：停止扫描 + 处理在途任务 + 清缓存。
    pub fn set_close_callback(&self, cb: Box<dyn Fn()>) {
        *self.state.on_close.borrow_mut() = Some(cb);
    }

    /// 取消发送回调：调用 SendControl::send_cancel。
    pub fn set_cancel_callback(&self, cb: Box<dyn Fn()>) {
        *self.state.on_cancel.borrow_mut() = Some(cb);
    }

    /// 刷新回调：把在途任务状态转入通知（面板列表清空重扫时调用）。
    pub fn set_refresh_callback(&self, cb: Box<dyn Fn()>) {
        *self.state.on_refresh.borrow_mut() = Some(cb);
    }

    /// 显示发送状态（由 lib.rs 转发 sender 事件）：
    /// 顶部状态行用原文，条目内用分阶段/终态新文案。
    pub fn show_status(&self, status: &SendStatus) {
        self.state.show_status(status);
    }

    /// 按当前能力与设置门控：
    ///
    /// - 网卡支持 P2P：正常扫描并使用 Wi-Fi Direct；
    /// - 不支持 P2P 且设置允许普通 AP 冒充：继续扫描，发送时走 AP；
    /// - 不支持 P2P 且设置关闭：拦截，不扫描设备。
    ///
    /// 面板实例会在多次打开间复用，因此每次 present 都重新探测并应用。
    pub fn apply_gate(&self, ap_emulation: bool) {
        self.state.allow_ap.set(ap_emulation);
        let cap = p2p_go::capability();
        if cap.can_use_p2p() {
            self.state.blocked.set(false);
            self.state.mode.set(Some(SendLinkMode::P2pGo));
            self.state.render_header();
            tracing::info!(
                "[SEND-PANEL] P2P 可用（{}），使用 Wi-Fi Direct 发送",
                cap.ifname_or_unknown()
            );
            self.refresh();
        } else if ap_emulation {
            self.state.blocked.set(false);
            self.state.mode.set(Some(SendLinkMode::ApEmulation));
            self.state.render_header();
            tracing::warn!(
                "[SEND-PANEL] P2P 不可用（{}），按设置使用普通 AP 冒充",
                cap.ifname_or_unknown()
            );
            self.refresh();
        } else {
            self.state.mode.set(None);
            self.state.render_header();
            self.show_unsupported(&cap.unsupported_message());
        }
    }

    /// P2P 不可用且用户未允许 AP 冒充：拦截，不扫描设备。
    pub fn show_unsupported(&self, message: &str) {
        self.state.blocked.set(true);
        self.state.status.set_title("无法发送文件");
        self.state.status.set_description(Some(&format!(
            "{message}\n\n\
             若仍想尝试，请在「设置 → 发送」中开启「用普通 AP 冒充 Wi-Fi Direct GO」。\n\
             注意：该方式只是创建普通热点近似模拟 P2P GO，并非真实 P2P 网络，\
             手机端可能拒绝连接或无法识别。"
        )));
        self.state.stack.set_visible_child_name("status");
        tracing::warn!("[SEND-PANEL] P2P 不可用且未允许 AP 冒充: {message}");
    }

    fn add_files(&self, mut files: Vec<PathBuf>) {
        let mut all = self.state.files.borrow_mut();
        all.append(&mut files);
        all.dedup();
        drop(all);
        self.state.render_header();
    }

    /// 启动一轮 BLE 扫描（6 秒），把结果推到列表。
    pub fn refresh(&self) {
        self.state.refresh();
    }
}

impl PanelState {
    /// 是否处于一次发送任务的生命周期内（从选中设备到点「刷新」重置）。
    /// 期间列表只更新副标题、不重建，避免销毁行内进度控件。
    fn busy(&self) -> bool {
        self.cancel.borrow().is_some()
    }

    /// 仅置位取消标志，不碰任何 UI 文本。
    fn flag_cancel(&self) -> bool {
        if let Some(c) = self.cancel.borrow().as_ref() {
            c.store(true, Ordering::SeqCst);
            true
        } else {
            false
        }
    }

    /// 状态分发：顶部状态行用 SendStatus::top 原文，条目内用 row 新文案。
    /// 终态类型显式给出，不再靠文本前缀猜（避免文案改动导致图标错位）。
    fn show_status(&self, status: &SendStatus) {
        if self.blocked.get() {
            return; // 不支持 P2P 时不被后续状态刷掉
        }
        // 顶部卡片的发送状态行：保持原文不变。
        self.send_status_label.set_label(&status.top);

        let terminal = status.terminal;
        if terminal.is_some() {
            self.finished.set(true);
            self.flag_cancel(); // 任务已结束，确保发送端不再继续
        }

        // 条目内：无 row 文案（纯提示）时不碰条目。
        let Some(row_text) = status.row.as_ref() else {
            return;
        };
        let addr = self.active_addr.borrow().clone();
        // borrow() 的 guard 只在语句内存活，clone 出 RowProgress 后立即释放，
        // 这样取消终态里调用 restore_row_before_send 的 borrow_mut 不会冲突。
        let row = addr.as_ref().and_then(|a| self.rows.borrow().get(a).cloned());
        if let (Some(addr), Some(row)) = (addr, row) {
            row.status.set_label(row_text);
            match terminal {
                Some(TerminalKind::Cancelled) => {
                    // 取消终态：其他内容恢复发送前状态（进度环/按钮移除，箭头回来），
                    // 状态文字保留「取消发送」，行恢复可点击以允许重发。
                    self.restore_row_before_send(&addr);
                }
                Some(kind) => {
                    // 成功：绿色满环 + 100% + ✓；失败：红色环 + 红 ✗。
                    if kind == TerminalKind::Success {
                        row.done.set(true);
                        row.pct.set(100);
                        row.terminal_icon.set_icon_name(Some("object-select-symbolic"));
                        row.terminal_icon.set_css_classes(&["mta-success-icon"]);
                        row.terminal_icon.set_visible(true);
                    } else {
                        row.failed.set(true); // 保留最新进度百分比，不设满环
                        row.terminal_icon.set_icon_name(Some("process-stop-symbolic"));
                        row.terminal_icon.set_css_classes(&["mta-fail-icon"]);
                        row.terminal_icon.set_visible(true);
                    }
                    row.cancel_btn.set_visible(false);
                    row.ring.queue_draw();
                }
                None => {
                    if let Some(pct) = status.pct {
                        row.pct.set(pct);
                        row.ring.queue_draw();
                    }
                }
            }
            if terminal.is_some() {
                if let Some(widget) = self.list_rows_get(&addr) {
                    widget.set_activatable(true);
                }
            }
        }
    }

    fn render_header(&self) {
        let files = self.files.borrow();
        let n = files.len();
        let total: u64 = files
            .iter()
            .map(|p| std::fs::metadata(p).map(|m| m.len()).unwrap_or(0))
            .sum();
        // 文件名只显示首个，数量/大小/建网方式分行显示（居中大字区）。
        let first_name = files
            .first()
            .and_then(|p| p.file_name())
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "尚未选择文件".to_string());
        self.file_name_label.set_label(&first_name);
        let link = if self.mode.get() == Some(SendLinkMode::ApEmulation) {
            "普通 AP 模拟"
        } else if self.mode.get() == Some(SendLinkMode::P2pGo) {
            "Wi-Fi Direct"
        } else {
            ""
        };
        let meta = if link.is_empty() {
            format!("{n} 个文件\n{}", notify::human_size(total))
        } else {
            format!("{n} 个文件\n{}\n{link}", notify::human_size(total))
        };
        self.file_meta_label.set_label(&meta);
    }

    /// 用户点行内「取消发送」：走 SendControl::send_cancel（先发 status 再断网）。
    fn cancel_send(&self) {
        if !self.busy() || self.finished.get() {
            return;
        }
        // 用 if-let 形态：RefCell 借用guard 活到块末，回调引用在块内有效。
        // 不能写成 let-else + clone()：Box<dyn Fn()> 无法 Clone，clone 出的是
        // 借用的引用，guard 在 let 语句末 drop 后会悬空。
        if let Some(cb) = self.on_cancel.borrow().as_ref() {
            if let Some(addr) = self.active_addr.borrow().clone() {
                if let Some(row) = self.rows.borrow().get(&addr) {
                    row.cancel_btn.set_visible(false);
                    row.status.set_label("正在取消…");
                }
            }
            self.send_status_label.set_label("正在取消发送…");
            tracing::info!("[SEND-PANEL] 用户取消发送（send_cancel）");
            cb();
        }
    }

    /// 面板关闭：停止扫描与轮询，通知 lib.rs 处理在途任务（转通知）、清缓存。
    fn on_close(&self) {
        if self.closed.replace(true) {
            return; // 重复关闭只处理一次
        }
        self.scan.stop();
        if let Some(cb) = self.on_close.borrow().as_ref() {
            cb();
        }
    }

    fn refresh(&self) {
        if self.blocked.get() {
            return;
        }
        // 刷新只复位 UI 到「发现设备 / 选机」态，**不取消在途发送任务**：
        // 任务由 lib.rs 继续跑并把状态转入通知，若当前有在途任务先转通知。
        if self.busy() && !self.finished.get() {
            if let Some(cb) = self.on_refresh.borrow().as_ref() {
                cb();
            }
        }
        // 刷新 = 请求后端清空重扫 + 清空 UI 列表，靠全程并行的扫描回填。
        // 轮询拉回 5 秒实时档，让重新发现的设备尽快出现。
        *self.fast_poll_until.borrow_mut() = Instant::now() + std::time::Duration::from_secs(5);
        *self.cancel.borrow_mut() = None; // 重置面板任务状态，允许下次选设备
        *self.active_addr.borrow_mut() = None;
        self.finished.set(false);
        self.send_status_label.set_label("等待选择设备");
        // 清空 UI 设备列表，切回"正在发现设备"；后端重新发现的设备由定时器的
        // latest_list() 读到非空列表后调用 update_list 重建（见 update_list 的空列表分支）。
        self.devices.borrow_mut().clear();
        clear_list(self);
        self.rows.borrow_mut().clear();
        self.arrows.borrow_mut().clear();
        self.status.set_title("正在发现设备");
        self.status.set_description(Some("请确保手机开启互传接收，并打开蓝牙"));
        self.stack.set_visible_child_name("status");
        // 丢弃 reset 前积压的旧推送，避免旧设备短暂闪回；随后 reset 让扫描线程
        // 清空内部列表并推一条空列表，重新发现的设备再由定时器读到非空列表重建。
        let _ = self.scan.latest_list();
        self.scan.reset();
        tracing::info!("[SEND-PANEL] 刷新：清空设备列表重新扫描（不影响在途任务）");
    }

    /// 把一轮扫描的结果渲染到列表。
    ///
    /// 关键：有发送任务进行中时**不重建列表**（否则行内进度控件会被销毁），
    /// 只更新每行的 RSSI 副标题；已结束的任务则允许正常重建。
    fn update_list(&self, found: &[FoundDevice]) {
        tracing::info!("[SEND-PANEL] 列表更新: {} 台设备", found.len());
        *self.devices.borrow_mut() = found.to_vec();

        if self.busy() {
            // 发送中：只刷新已有行的信号强度，不重建列表（否则行内进度控件会被销毁）。
            for d in found {
                if let Some(row) = self.list_rows_get(&d.address) {
                    row.set_subtitle(&device_detail(d));
                }
            }
            return;
        }

        clear_list(self);
        self.rows.borrow_mut().clear();
        self.arrows.borrow_mut().clear();
        if found.is_empty() {
            self.status.set_title("没有发现设备");
            self.status
                .set_description(Some("点「刷新」重试，或确认手机正在互传接收页面"));
            self.stack.set_visible_child_name("status");
            return;
        }
        self.stack.set_visible_child_name("devices");

        for d in found {
            let row = adw::ActionRow::new();
            row.set_title(&d.name);
            row.set_subtitle(&device_detail(d));
            // 副标题强制单行省略：选中后 suffix 变宽（进度环+状态文字），
            // 若允许换行会把行撑高，连带 prefix 图标重新居中而位移。
            row.set_subtitle_lines(1);
            row.add_prefix(&brand_image(d.brand));
            let arrow = next_arrow_image();
            row.add_suffix(&arrow);
            row.set_activatable(true);

            let s = self.clone();
            let device = d.clone();
            row.connect_activated(move |_| s.select_device(&device));
            self.list.add(&row);
            self.list_rows_insert(&d.address, row.downgrade());
            self.arrows.borrow_mut().insert(d.address.clone(), arrow);
        }
    }

    /// 当前发送任务开始时，往被选中行追加状态文字 + 环形进度覆盖层。
    /// 覆盖层：底层 DrawingArea 画进度环，上层居中叠 ✕ 取消按钮。
    fn install_row_progress(&self, address: &str) {
        let Some(row) = self.list_rows_get(address) else {
            return;
        };
        // 若该行已有上次任务的进度控件，先移除，避免重复堆叠。
        if let Some(old) = self.rows.borrow_mut().remove(address) {
            for w in [old.status.upcast_ref::<gtk::Widget>().clone(),
                      old.overlay.upcast_ref::<gtk::Widget>().clone()] {
                if w.parent().is_some() {
                    row.remove(&w);
                }
            }
            row.set_activatable(true);
        }
        // 设备名/副标题保持显示（用户要求不隐藏）；只移除「下一步」箭头，
        // 腾出后缀空间装状态文字+环+✕。箭头引用从 arrows map 里取（ActionRow
        // 的 suffix 不在 last_child() 上，必须用显式保存的引用）。
        if let Some(arrow) = self.arrows.borrow().get(address) {
            if arrow.parent().is_some() {
                row.remove(arrow);
            }
        }
        let status = gtk::Label::builder()
            .label("正在准备…")
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .max_width_chars(28)
            .wrap(false)
            .build();
        // 环形进度：百分比 + 终态标志由闭包共享，重绘只读这两个 Cell。
        let pct = Rc::new(Cell::new(0u8));
        let done = Rc::new(Cell::new(false));
        let failed = Rc::new(Cell::new(false));
        let hover = Rc::new(Cell::new(false));
        let focus = Rc::new(Cell::new(false));
        let pressed = Rc::new(Cell::new(false));
        let ring = gtk::DrawingArea::new();
        ring.set_content_width(RING_CONTENT_SIZE);
        ring.set_content_height(RING_CONTENT_SIZE);
        // Overlay 默认 FILL 对齐，行高变化时各子控件中心点会错开；统一居中。
        ring.set_halign(gtk::Align::Center);
        ring.set_valign(gtk::Align::Center);
        ring.set_draw_func({
            let pct = Rc::clone(&pct);
            let done = Rc::clone(&done);
            let failed = Rc::clone(&failed);
            let hover = Rc::clone(&hover);
            let focus = Rc::clone(&focus);
            let pressed = Rc::clone(&pressed);
            move |_, cr, w, h| {
                let (cx, cy) = (w as f64 / 2.0, h as f64 / 2.0);
                let radius = (w.min(h) as f64 / 2.0) - 4.0;
                let start = -std::f64::consts::PI / 2.0;
                // 交互态：hover/focus 半透明红、pressed 实红圆形背景，半径到环外沿
                // （不再扩展到外圈）。半透明灰底环叠在其上，空环呈半透明红。
                if pressed.get() {
                    cr.set_source_rgba(0.88, 0.20, 0.20, 1.0);
                    cr.arc(cx, cy, radius + 2.0, 0.0, 2.0 * std::f64::consts::PI);
                    let _ = cr.fill();
                } else if hover.get() || focus.get() {
                    cr.set_source_rgba(0.88, 0.20, 0.20, 0.25);
                    cr.arc(cx, cy, radius + 2.0, 0.0, 2.0 * std::f64::consts::PI);
                    let _ = cr.fill();
                }
                cr.set_line_width(4.0);
                cr.set_line_cap(gtk::cairo::LineCap::Round);
                // hover/focus/pressed 时把进度弧变红（高亮优先于原本的进度色），
                // 但弧长仍等于实际进度——进度为 0 时不画红弧，只有底环+半透明红底。
                let interactive = hover.get() || focus.get() || pressed.get();
                let color = if interactive || failed.get() {
                    (0.88, 0.20, 0.20, 1.0)
                } else if done.get() {
                    (0.13, 0.77, 0.35, 1.0)
                } else {
                    (0.26, 0.52, 0.96, 1.0)
                };
                // 半透明灰色底环 = 未填充部分。alpha<1 让 hover 的红色背景圆能透过
                // 底环显出来，使空环在交互态也呈半透明红（而非只在外圈红）。
                cr.set_source_rgba(0.85, 0.85, 0.85, 0.35);
                cr.arc(cx, cy, radius, 0.0, 2.0 * std::f64::consts::PI);
                let _ = cr.stroke();
                // 成功绿满环；其余（含交互态红弧）按实际进度，失败不清零不设满。
                let p = if done.get() {
                    1.0
                } else {
                    pct.get() as f64 / 100.0
                };
                if p > 0.0 {
                    cr.set_source_rgba(color.0, color.1, color.2, color.3);
                    cr.arc(cx, cy, radius, start, start + 2.0 * std::f64::consts::PI * p);
                    let _ = cr.stroke();
                }
            }
        });
        // 终态符号：系统 symbolic 图标，叠在环中央（成功绿 ✓ / 失败红 ✗），
        // 默认隐藏，终态时由 show_status 设置图标名/颜色并显示。
        let terminal_icon = gtk::Image::new();
        terminal_icon.set_pixel_size(ICON_CONTENT_SIZE);
        terminal_icon.set_halign(gtk::Align::Center);
        terminal_icon.set_valign(gtk::Align::Center);
        terminal_icon.set_visible(false);
        // 取消按钮：系统 symbolic（process-stop-symbolic，X 形），
        // 与箭头统一像素尺寸；颜色/明暗随主题自动适配。
        let cancel_icon = gtk::Image::from_icon_name("process-stop-symbolic");
        cancel_icon.set_pixel_size(ICON_CONTENT_SIZE);
        let cancel_btn = gtk::Button::builder()
            .child(&cancel_icon)
            .tooltip_text("取消发送")
            .css_classes(["mta-cancel-icon"])
            .build();
        // 按钮尺寸与进度环内容区一致（48），覆盖整个环区域。
        cancel_btn.set_size_request(RING_CONTENT_SIZE, RING_CONTENT_SIZE);
        cancel_btn.set_halign(gtk::Align::Center);
        cancel_btn.set_valign(gtk::Align::Center);
        // Button 自带 hover/focus/pressed 状态：把 state-flags 同步到环的绘制状态，
        // 图标变红/变设备背景色交给 CSS 伪类（见 lib.rs 的 .mta-cancel-icon 规则）。
        {
            let ring = ring.clone();
            let hover = Rc::clone(&hover);
            let focus = Rc::clone(&focus);
            let pressed = Rc::clone(&pressed);
            cancel_btn.connect_state_flags_changed(move |widget, _previous| {
                // 注意：信号参数 flags 是「变化前」的旧状态（GtkWidget::state-flags-changed
                // 文档明确说明），必须用 state_flags() 读当前状态，否则 hover/leave 会完全错位。
                let flags = widget.state_flags();
                let h = flags.contains(gtk::StateFlags::PRELIGHT);
                let f = flags.contains(gtk::StateFlags::FOCUSED);
                let p = flags.contains(gtk::StateFlags::ACTIVE);
                hover.set(h);
                focus.set(f);
                pressed.set(p);
                ring.queue_draw();
            });
        }
        // 点取消时走 cancel_send：本地立即显示「正在取消发送…」（后端无此事件），
        // 再经 on_cancel 回调调 SendControl::send_cancel。
        let s = self.clone();
        cancel_btn.connect_clicked(move |_| s.cancel_send());
        let overlay = gtk::Overlay::new();
        overlay.set_child(Some(&ring));
        overlay.add_overlay(&terminal_icon);
        overlay.add_overlay(&cancel_btn);
        row.add_suffix(&status);
        row.add_suffix(&overlay);
        row.set_activatable(false); // 发送中不再允许点选该行
        self.rows.borrow_mut().insert(
            address.to_string(),
            RowProgress {
                status,
                ring,
                cancel_btn,
                terminal_icon,
                pct,
                done,
                failed,
                overlay,
            },
        );
    }

    /// 取消终态：把行恢复成发送前的样子（进度覆盖层移除、箭头回来），
    /// 但保留状态标签（显示「已取消」文字）。行的可点击性由调用方恢复。
    fn restore_row_before_send(&self, address: &str) {
        let Some(row) = self.list_rows_get(address) else {
            return;
        };
        // 保留 rows 里的记录：下次重发时 install_row_progress 要靠它清掉
        // 这个「已取消」状态标签，否则会重复堆叠。
        if let Some(old) = self.rows.borrow().get(address).cloned() {
            // 移除进度环 + 取消按钮覆盖层；保留 status 标签（用户要看到「已取消」）。
            let overlay = old.overlay.upcast_ref::<gtk::Widget>().clone();
            if overlay.parent().is_some() {
                row.remove(&overlay);
            }
        }
        // 恢复「下一步」箭头（发送前状态）：从 arrows map 取同一个引用。
        if let Some(arrow) = self.arrows.borrow().get(address) {
            if arrow.parent().is_none() {
                row.add_suffix(arrow);
            }
        }
    }

    fn select_device(&self, device: &FoundDevice) {
        if self.busy() {
            if !self.finished.get() {
                // 横幅已移除：该提示改由顶部状态行显示。
                self.send_status_label
                    .set_label("已有发送任务进行中，请等待结束或点行内「取消发送」");
                return;
            }
            // 上一次任务已结束：允许直接开始下一次，旧行内进度控件会在
            // install_row_progress 中被新控件替换。
        }
        // 发送期间设备列表继续刷新：update_list 会保留行内进度控件，
        // 只更新 RSSI 副标题。
        let mode = self.mode.get().unwrap_or(SendLinkMode::ApEmulation);
        self.finished.set(false);
        *self.active_addr.borrow_mut() = Some(device.address.clone());
        let preparing = format!("已选择 {}，正在准备发送…", device.name);
        self.send_status_label.set_label(&preparing);
        self.install_row_progress(&device.address);

        // 每次选择设备生成独立的取消标志；关闭面板/点取消发送都会置位。
        let cancel = Arc::new(AtomicBool::new(false));
        *self.cancel.borrow_mut() = Some(cancel.clone());

        if let Some(cb) = self.on_selected.borrow().as_ref() {
            cb(
                device,
                &self.files.borrow(),
                mode,
                self.allow_ap.get(),
                cancel,
            );
        }
        tracing::info!(
            "[SEND] 选中设备 {} ({})，{} 个文件待发送，模式={}",
            device.name,
            device.address,
            self.files.borrow().len(),
            mode.label()
        );
    }

    // --- 行控件索引：gtk4 ListBox 行是 GObject，用 address 做键保存弱引用 ---
    fn list_rows_insert(&self, address: &str, row: gtk::glib::WeakRef<adw::ActionRow>) {
        self.list_rows.borrow_mut().insert(address.to_string(), row);
    }

    fn list_rows_get(&self, address: &str) -> Option<adw::ActionRow> {
        self.list_rows.borrow().get(address).and_then(|w| w.upgrade())
    }
}

/// 设备行副标题：品牌 · 地址 · RSSI。
fn device_detail(d: &FoundDevice) -> String {
    let brand = d.brand_label();
    if d.rssi == 0 {
        format!("{brand} · {}", d.address)
    } else {
        format!("{brand} · {} · {} dBm", d.address, d.rssi)
    }
}

/// PreferencesGroup 把子行包在内部容器里，`first_child()` 拿到的可能是那层
/// 容器而非我们 add 进去的 ActionRow。因此改为：从 list_rows 保存的强引用里
/// 逐个 remove 真正的行；同时在 remove 前先清 map，避免后续闭包拿到已销毁行。
fn clear_list(state: &PanelState) {
    let rows: Vec<adw::ActionRow> = state
        .list_rows
        .borrow()
        .values()
        .filter_map(|w| w.upgrade())
        .collect();
    for row in rows {
        state.list.remove(&row);
    }
    state.list_rows.borrow_mut().clear();
}
