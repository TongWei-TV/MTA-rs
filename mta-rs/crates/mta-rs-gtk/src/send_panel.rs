//! 发送面板：文件管理器右键「用 MTA 发送」唤起，BLE 发现设备并展示。
//!
//! 这是任务性面板（不是常驻主窗口）：选中文件后打开，发现设备列表按 RSSI 排序。
//! 打开时先探测 P2P 能力：支持则走 Wi-Fi Direct；不支持时由设置决定是否允许
//! 用普通 AP 冒充，允许则继续扫描，否则直接拦截显示原因。

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use adw::prelude::*;
use gtk::glib;
use mta_rs_io::p2p_go::{self, SendLinkMode};
use mta_rs_io::scan::{spawn_scan_named, FoundDevice, ScanMessage};

use crate::{notify, Ui};

/// 按品牌 ID 返回内嵌的 24×24 品牌图标（来自魅族互传 6.1.14 APK）。
/// 用 include_bytes! 内嵌，避免运行时依赖安装目录里的图标文件。
fn brand_image(brand: Option<u8>) -> gtk::Image {
    use mta_rs_core::brand::brand_icon_file;
    let file = brand.map(brand_icon_file).unwrap_or_else(|| "device_default.png".to_string());
    let bytes: &[u8] = match file.as_str() {
        "device_meizu.png" => include_bytes!("../../../resources/icons/brands/device_meizu.png"),
        "device_xiaomi.png" => include_bytes!("../../../resources/icons/brands/device_xiaomi.png"),
        "device_vivo.png" => include_bytes!("../../../resources/icons/brands/device_vivo.png"),
        "device_oppo.png" => include_bytes!("../../../resources/icons/brands/device_oppo.png"),
        "device_oneplus.png" => include_bytes!("../../../resources/icons/brands/device_oneplus.png"),
        "device_heisai.png" => include_bytes!("../../../resources/icons/brands/device_heisai.png"),
        "device_realme.png" => include_bytes!("../../../resources/icons/brands/device_realme.png"),
        "device_redmi.png" => include_bytes!("../../../resources/icons/brands/device_redmi.png"),
        "device_samsung.png" => include_bytes!("../../../resources/icons/brands/device_samsung.png"),
        _ => include_bytes!("../../../resources/icons/brands/device_default.png"),
    };
    let img = gtk::Image::new();
    match gdk_pixbuf::Pixbuf::from_read(std::io::Cursor::new(bytes)) {
        Ok(pixbuf) => {
            img.set_from_pixbuf(Some(&pixbuf));
            img.set_pixel_size(24);
        }
        Err(e) => {
            tracing::warn!("[SEND-PANEL] 品牌图标加载失败 ({file}): {e}");
            img.set_icon_name(Some("bluetooth-symbolic"));
        }
    }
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

/// 面板状态：UI 回调只需要这些 Rc 句柄，无需持有 Rc<SendPanel> 自身。
#[derive(Clone)]
struct PanelState {
    files: Rc<RefCell<Vec<PathBuf>>>,
    devices: Rc<RefCell<Vec<FoundDevice>>>,
    list: gtk::ListBox,
    status: adw::StatusPage,
    stack: gtk::Stack,
    scan_gen: Rc<RefCell<u64>>,
    blocked: Rc<Cell<bool>>,
    /// 当前建网方式；`None` = 被拦截，不能扫描/发送。
    mode: Rc<Cell<Option<SendLinkMode>>>,
    /// 设置里是否允许普通 AP 冒充（每次打开面板重新读取）。
    allow_ap: Rc<Cell<bool>>,
    cancel: Rc<RefCell<Option<Arc<AtomicBool>>>>,
    cancel_btn: gtk::Button,
    window: adw::ApplicationWindow,
    own_name: Rc<String>,
    on_selected: Rc<RefCell<Option<DeviceSelectedFn>>>,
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
        ui.send_status_rx.clone(),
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
    *ui.send_panel.borrow_mut() = Some(panel);
    if let Some(panel) = ui.send_panel.borrow().as_ref() {
        panel.window().present();
        // 打开面板即检测 P2P：支持则走 Wi-Fi Direct；不支持时只有设置里
        // 显式允许「用普通 AP 冒充」才继续扫描，否则直接拦截显示。
        panel.apply_gate(ui.config.borrow().ap_p2p_emulation);
    }
}

impl SendPanel {
    fn new(
        app: &gtk::Application,
        files: Vec<PathBuf>,
        status_rx: async_channel::Receiver<String>,
        own_name: String,
    ) -> Self {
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

        let stack = gtk::Stack::new();
        let list = gtk::ListBox::new();
        list.set_selection_mode(gtk::SelectionMode::None);
        list.add_css_class("boxed-list");
        let scroll = gtk::ScrolledWindow::new();
        scroll.set_child(Some(&list));
        scroll.set_vexpand(true);

        let status = adw::StatusPage::new();
        let spinner = gtk::Spinner::new();
        spinner.start();
        spinner.set_size_request(32, 32);
        status.set_child(Some(&spinner));
        status.set_title("正在发现设备");
        status.set_description(Some("请确保手机开启互传接收，并打开蓝牙"));

        stack.add_titled(&scroll, Some("devices"), "设备");
        stack.add_titled(&status, Some("status"), "状态");
        stack.set_visible_child_name("devices");

        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&header);
        let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
        content.append(&stack);
        toolbar.set_content(Some(&content));

        let actions = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        actions.set_halign(gtk::Align::End);
        actions.set_margin_top(6);
        actions.set_margin_bottom(12);
        actions.set_margin_start(12);
        actions.set_margin_end(12);
        let refresh = gtk::Button::with_label("刷新");
        let cancel_send = gtk::Button::with_label("取消发送");
        cancel_send.add_css_class("destructive-action");
        cancel_send.set_visible(false);
        let cancel = gtk::Button::with_label("取消");
        cancel.add_css_class("flat");
        actions.append(&refresh);
        actions.append(&cancel_send);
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
            scan_gen: Rc::new(RefCell::new(0)),
            blocked: Rc::new(Cell::new(false)),
            mode: Rc::new(Cell::new(None)),
            allow_ap: Rc::new(Cell::new(false)),
            cancel: Rc::new(RefCell::new(None)),
            cancel_btn: cancel_send.clone(),
            window: window.clone(),
            own_name: Rc::new(own_name),
            on_selected: Rc::new(RefCell::new(None)),
        };

        {
            let s = state.clone();
            cancel_send.connect_clicked(move |_| s.cancel_send());
        }
        {
            let w = window.clone();
            cancel.connect_clicked(move |_| w.close());
        }
        {
            let s = state.clone();
            refresh.connect_clicked(move |_| s.refresh());
        }
        {
            let s = state.clone();
            window.connect_close_request(move |_| {
                // 关闭面板视为取消当前发送：先发 status 再断网由服务端负责。
                if let Some(c) = s.cancel.borrow().as_ref() {
                    c.store(true, Ordering::SeqCst);
                }
                *s.scan_gen.borrow_mut() += 1; // 让在途扫描结果作废
                glib::Propagation::Proceed
            });
        }

        state.render_header();
        // 转发发送状态到面板（同一窗口实例存活期间有效）。
        {
            let s = state.clone();
            glib::spawn_future_local(async move {
                while let Ok(text) = status_rx.recv().await {
                    s.show_status(&text);
                }
            });
        }
        Self { state }
    }

    pub fn window(&self) -> &adw::ApplicationWindow {
        &self.state.window
    }

    pub fn set_device_selected_callback(&self, cb: DeviceSelectedFn) {
        *self.state.on_selected.borrow_mut() = Some(cb);
    }

    /// 显示发送状态文本（由 lib.rs 转发 sender 事件）。
    pub fn show_status(&self, text: &str) {
        if self.state.blocked.get() {
            return; // 不支持 P2P 时不被后续状态刷掉
        }
        // 结果状态（✓/✗）后不再提供「取消发送」。
        if text.starts_with('✓') || text.starts_with('✗') {
            self.state.cancel_btn.set_visible(false);
            *self.state.cancel.borrow_mut() = None;
        }
        self.state.status.set_title("发送状态");
        self.state.status.set_description(Some(text));
        self.state.stack.set_visible_child_name("status");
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
            self.state.cancel_btn.set_visible(false);
            self.state.render_header();
            tracing::info!(
                "[SEND-PANEL] P2P 可用（{}），使用 Wi-Fi Direct 发送",
                cap.ifname_or_unknown()
            );
            self.refresh();
        } else if ap_emulation {
            self.state.blocked.set(false);
            self.state.mode.set(Some(SendLinkMode::ApEmulation));
            self.state.cancel_btn.set_visible(false);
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
        self.state.cancel_btn.set_visible(false);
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
    fn show_status(&self, text: &str) {
        self.status.set_title("发送状态");
        self.status.set_description(Some(text));
        self.stack.set_visible_child_name("status");
    }

    fn render_header(&self) {
        let files = self.files.borrow();
        let n = files.len();
        let total: u64 = files
            .iter()
            .map(|p| std::fs::metadata(p).map(|m| m.len()).unwrap_or(0))
            .sum();
        self.window.set_title(Some(&format!(
            "发送到… · {n} 个文件 {}",
            notify::human_size(total)
        )));
        if self.mode.get() == Some(SendLinkMode::ApEmulation) {
            self.window.set_title(Some(&format!(
                "发送到… · {n} 个文件 {} · 普通 AP 模拟",
                notify::human_size(total)
            )));
        }
    }

    /// 用户点「取消发送」：置位共享标志，服务端会先发 status 再断网。
    fn cancel_send(&self) {
        if let Some(c) = self.cancel.borrow().as_ref() {
            c.store(true, Ordering::SeqCst);
            self.cancel_btn.set_visible(false);
            self.status.set_title("正在取消发送");
            self.status.set_description(Some(
                "已通知发送端停止传输；若手机已进入下载，会收到明确的终止状态。",
            ));
            self.stack.set_visible_child_name("status");
            tracing::info!("[SEND-PANEL] 用户取消发送");
        }
    }

    fn refresh(&self) {
        if self.blocked.get() {
            return;
        }
        let gen = {
            let mut g = self.scan_gen.borrow_mut();
            *g += 1;
            *g
        };
        self.devices.borrow_mut().clear();
        clear_list(&self.list);
        self.status.set_title("正在发现设备");
        self.status.set_description(Some("请确保手机开启互传接收，并打开蓝牙"));
        self.stack.set_visible_child_name("devices");

        // 扫描必须在 tokio runtime 上跑：spawn_scan 内部开线程 + runtime。
        let rx = spawn_scan_named(Duration::from_secs(6), (*self.own_name).clone());

        let s = self.clone();
        glib::spawn_future_local(async move {
            while let Ok(msg) = rx.recv().await {
                if *s.scan_gen.borrow() != gen {
                    break;
                }
                match msg {
                    ScanMessage::Devices(found) => s.update_list(&found, gen),
                    ScanMessage::Failed(reason) => {
                        tracing::warn!("[SCAN] BLE 发现失败: {reason}");
                        s.status.set_title("设备发现失败");
                        s.status.set_description(Some(&reason));
                        s.stack.set_visible_child_name("status");
                    }
                }
            }
        });
    }

    /// 把一轮扫描的结果渲染到列表。`gen` 是该轮扫描的代际：
    /// 若已被更新（点了刷新或选中了设备），本结果作废，不改界面。
    fn update_list(&self, found: &[FoundDevice], gen: u64) {
        if *self.scan_gen.borrow() != gen {
            tracing::debug!("[SEND-PANEL] 丢弃过期扫描结果（gen 已推进）");
            return;
        }
        tracing::info!("[SEND-PANEL] 列表更新: {} 台设备", found.len());
        *self.devices.borrow_mut() = found.to_vec();
        clear_list(&self.list);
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
            // 按 ServiceData 品牌位显示品牌名（映射自魅族 APK 逆向实证）。
            let brand = d.brand_label();
            let detail = if d.rssi == 0 {
                format!("{brand} · {}", d.address)
            } else {
                format!("{brand} · {} · {} dBm", d.address, d.rssi)
            };
            row.set_subtitle(&detail);
            row.add_prefix(&brand_image(d.brand));
            row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
            row.set_activatable(true);

            let s = self.clone();
            let device = d.clone();
            row.connect_activated(move |_| s.select_device(&device));
            self.list.append(&row);
        }
    }

    fn select_device(&self, device: &FoundDevice) {
        // 选中设备后立即作废在途扫描（与关闭面板的做法一致）：
        // 否则扫描每秒的列表更新会无条件把界面从「状态」页抢回「设备」页，
        // 表现为选完设备闪回设备列表；同时也停掉无意义的 BLE 轮询。
        *self.scan_gen.borrow_mut() += 1;
        let mode = self.mode.get().unwrap_or(SendLinkMode::ApEmulation);
        self.status.set_title(&format!("已选择 {}", device.name));
        let description = if mode == SendLinkMode::P2pGo {
            "正在建立 Wi-Fi Direct（P2P GO）并把凭据写给手机…\n\n\
             手机收到凭据后会自动加入本机组，然后发起传输。"
                .to_string()
        } else {
            "正在用普通 AP 近似模拟 Wi-Fi Direct GO 建立连接…\n\n\
             ⚠ 这并非真实 P2P 网络：本机只是创建一个普通 WPA2 热点，\
             并把热点凭据通过蓝牙写给手机。手机互传端可能拒绝连接、\
             提示无法加入热点，或连上后不发起传输。\n\n\
             如果失败，属于该方案的已知限制，请改用支持 P2P 的无线网卡。"
                .to_string()
        };
        self.status.set_description(Some(&description));
        self.stack.set_visible_child_name("status");

        // 每次选择设备生成独立的取消标志；关闭面板/点取消发送都会置位。
        let cancel = Arc::new(AtomicBool::new(false));
        *self.cancel.borrow_mut() = Some(cancel.clone());
        self.cancel_btn.set_visible(true);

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
}

/// gtk4 0.11 的 `ListBox::remove_all` 需要 v4_12 feature；这里逐个移除。
fn clear_list(list: &gtk::ListBox) {
    while let Some(child) = list.first_child() {
        list.remove(&child);
    }
}
