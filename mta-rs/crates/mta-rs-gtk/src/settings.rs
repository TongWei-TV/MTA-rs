//! 设置窗口：下载位置、自动接收、开机启动。

use std::rc::Rc;

use adw::prelude::*;
use gtk::gio;
use mta_rs_core::system_device_name;
use mta_rs_receiver::Command;

use crate::config::LogLevel;
use crate::Ui;

#[allow(deprecated)]
pub fn present(ui: &Rc<Ui>) {
    if let Some(w) = ui.window.borrow().as_ref() {
        w.present();
        return;
    }

    // 设置是普通应用窗口：允许最大化/最小化。
    // AdwPreferencesWindow 自带头栏但不提供这两个按钮，故改用 ApplicationWindow。
    let win = adw::ApplicationWindow::builder()
        .application(&ui.app)
        .title("MTA 互传设置")
        .default_width(560)
        .default_height(640)
        .build();
    win.set_hide_on_close(true);
    let header = adw::HeaderBar::new();
    header.set_show_end_title_buttons(true);

    let page = adw::PreferencesPage::new();
    page.set_title("接收");

    // ---- 状态（置顶）----
    let status = adw::PreferencesGroup::new();
    status.set_title("状态");
    status.set_description(Some("接收服务运行状态；改了网卡或广播参数后可在此重启服务"));

    let current = adw::ActionRow::new();
    current.set_title("接收服务");
    // 只显示服务状态的最短描述，不写托盘 detail（会被传输进度覆盖成「接收中 45%」）。
    // 窗口晚开时用持久化的 service_status 初始化，之后由 set_service_status 实时刷新。
    current.set_subtitle(&ui.service_status.borrow());
    // 存弱引用：窗口关闭后 set_service_status 会自动跳过，避免悬空。
    *ui.status_row.borrow_mut() = Some(current.downgrade());
    status.add(&current);

    let restart_row = adw::ActionRow::new();
    restart_row.set_title("重启服务");
    restart_row.set_subtitle("重新探测网卡能力并注册广播（品牌/设备名改动也会立即生效）");
    let restart_btn = gtk::Button::with_label("重启");
    restart_btn.set_valign(gtk::Align::Center);
    restart_row.add_suffix(&restart_btn);
    status.add(&restart_row);
    {
        let ui = ui.clone();
        restart_btn.connect_clicked(move |_| ui.restart_service());
    }
    page.add(&status);

    // ---- 本机（置顶，状态下方）----
    let identity = adw::PreferencesGroup::new();
    identity.set_title("本机");
    let default_name = system_device_name();
    identity.set_description(Some(&format!(
        "手机互传列表和发送文件时显示的名字。留空则使用系统设备名：{}",
        default_name
    )));
    // 用 ActionRow + GTK4 原生 Entry：AdwEntryRow 没有 placeholder 属性，
    // 而我们需要「清空时显示默认名」作为占位提示（不是把默认名写进文本）。
    let name_row = adw::ActionRow::new();
    name_row.set_title("设备名称");
    name_row.set_subtitle("留空则使用系统设备名");
    let name_entry = gtk::Entry::new();
    name_entry.set_placeholder_text(Some(&default_name));
    name_entry.set_hexpand(true);
    name_entry.set_valign(gtk::Align::Center);
    // 配置为空时输入框留空，placeholder 显示默认名；否则显示配置值。
    {
        let cfg = ui.config.borrow();
        if !cfg.device_name.trim().is_empty() {
            name_entry.set_text(&cfg.device_name);
        }
    }
    name_row.add_suffix(&name_entry);
    // 自己管理应用按钮：文本改动且未保存时显示，保证修改后一定出现。
    let apply_btn = gtk::Button::with_label("应用");
    apply_btn.set_valign(gtk::Align::Center);
    apply_btn.set_tooltip_text(Some("保存设备名称并更新广播"));
    apply_btn.set_visible(false);
    name_row.add_suffix(&apply_btn);
    identity.add(&name_row);

    // 本机发送时声明的品牌（主广播 ServiceData UUID 低字节）。
    // 只对广播有用，故放在「本机」组；默认 0 = 未知品牌，不冒用任何真机厂商。
    let brand_row = adw::ComboRow::new();
    brand_row.set_title("发送时声明的品牌");
    brand_row.set_subtitle(
        "本机不是互传联盟成员，默认声明为「未知品牌(00)」。\
         选择其他品牌会让扫描端把你识别成对应厂商（品牌为自报字段，可伪造）。\
         修改后需重启服务生效。",
    );
    let choices = mta_rs_core::brand::brand_choices();
    let strings = gtk::StringList::new(&[]);
    for (_, label) in &choices {
        strings.append(label);
    }
    brand_row.set_model(Some(&strings));
    // 找到配置里 adv_brand 对应的下拉项。
    let current_idx = choices
        .iter()
        .position(|(b, _)| *b == ui.config.borrow().adv_brand)
        .unwrap_or(0) as u32;
    brand_row.set_selected(current_idx);
    {
        let ui = ui.clone();
        brand_row.connect_selected_notify(move |row| {
            let idx = row.selected() as usize;
            let Some((brand, label)) = choices.get(idx) else { return };
            let (brand, label) = (*brand, label.clone());
            if brand == ui.config.borrow().adv_brand {
                return;
            }
            ui.config.borrow_mut().adv_brand = brand;
            {
                let cfg = ui.config.borrow();
                if let Err(e) = crate::config::save(&cfg) {
                    tracing::warn!("保存配置失败: {e}");
                }
            }
            // 立即更新环境变量；广播已注册，需重启服务才会重新按新品牌注册。
            // 注意：`parse_u8_env` 按十六进制解析，写入也必须用十六进制（与 MTA_ADV_FLAGS 一致）。
            std::env::set_var("MTA_ADV_BRAND", format!("{brand:#04x}"));
            tracing::info!("[SETTINGS] 发送时声明品牌 = 0x{brand:02x} ({label})");
        });
    }
    identity.add(&brand_row);

    page.add(&identity);
    {
        let ui = ui.clone();
        let apply_btn = apply_btn.clone();
        name_entry.connect_changed(move |entry| {
            // 输入框文本始终就是配置值本身（空串代表用系统默认名，由 placeholder 显示）。
            // 与已保存值不同才显示应用按钮。
            let current = entry.text().trim().to_string();
            let saved = ui.config.borrow().device_name.clone();
            apply_btn.set_visible(current != saved);
        });
    }
    {
        let ui = ui.clone();
        // 用弱引用打破 name_entry ↔ apply_btn 的循环（二者同为 name_row 的 suffix，
        // 但闭包互相持有仍会形成环）。
        let name_entry_weak = name_entry.downgrade();
        apply_btn.connect_clicked(move |btn| {
            let Some(name_entry) = name_entry_weak.upgrade() else { return };
            let value = name_entry.text().trim().to_string();
            let saved = ui.config.borrow().device_name.clone();
            if value == saved {
                btn.set_visible(false);
                return;
            }
            ui.config.borrow_mut().device_name = value;
            {
                let cfg = ui.config.borrow();
                if let Err(e) = crate::config::save(&cfg) {
                    tracing::warn!("保存配置失败: {e}");
                }
            }
            // 设备名进入广播扫描响应，必须重注册广播才生效。复用统一的「重启服务」
            // 路径（与品牌/加密一致）：旧服务完整注销广播/GATT 后再按新名字拉起，
            // 避免 set_device_name 就地 reregister 时 200ms 空窗被心跳误报成广播丢失。
            ui.restart_service();
            btn.set_visible(false);
        });
    }

    // ---- 接收 ----
    let group = adw::PreferencesGroup::new();
    group.set_title("接收");
    group.set_description(Some("手机通过互传联盟发送文件时的行为"));

    let auto = adw::SwitchRow::new();
    auto.set_title("自动接收");
    auto.set_subtitle("收到文件直接开始下载，不再弹出通知按钮询问");
    auto.set_active(ui.config.borrow().auto_accept);
    {
        let ui = ui.clone();
        auto.connect_active_notify(move |row| {
            let active = row.is_active();
            if active == ui.config.borrow().auto_accept {
                return;
            }
            ui.config.borrow_mut().auto_accept = active;
            {
                let cfg = ui.config.borrow();
                if let Err(e) = crate::config::save(&cfg) {
                    tracing::warn!("保存配置失败: {e}");
                }
            }
            let _ = ui.cmd_tx.borrow().try_send(Command::SetAutoAccept(active));
        });
    }
    group.add(&auto);

    let encrypt = adw::SwitchRow::new();
    encrypt.set_title("加密接收");
    encrypt.set_subtitle("声明支持加密并对加密凭据解密；需重启服务生效（真机默认不加密）");
    encrypt.set_active(ui.config.borrow().encrypt_receive);
    {
        let ui = ui.clone();
        encrypt.connect_active_notify(move |row| {
            let active = row.is_active();
            if active == ui.config.borrow().encrypt_receive {
                return;
            }
            ui.config.borrow_mut().encrypt_receive = active;
            {
                let cfg = ui.config.borrow();
                if let Err(e) = crate::config::save(&cfg) {
                    tracing::warn!("保存配置失败: {e}");
                }
            }
            tracing::info!("[SETTINGS] 加密接收 = {active}（需重启服务生效）");
        });
    }
    group.add(&encrypt);

    // 优雅关闭超时：传给后端的等待上限；0 表示不超时（后端默认不超时）。
    let shutdown_timeout = adw::SpinRow::with_range(0.0, 86400.0, 1.0);
    shutdown_timeout.set_title("优雅关闭超时");
    shutdown_timeout.set_subtitle(
        "退出时最多等待正在建链/传输的会话收尾的秒数；0 = 不超时",
    );
    shutdown_timeout.set_value(
        ui.config
            .borrow()
            .shutdown_timeout_secs
            .unwrap_or(0) as f64,
    );
    {
        let ui = ui.clone();
        shutdown_timeout.connect_value_notify(move |row| {
            let secs = row.value().round() as u64;
            let value = (secs > 0).then_some(secs);
            if value == ui.config.borrow().shutdown_timeout_secs {
                return;
            }
            ui.config.borrow_mut().shutdown_timeout_secs = value;
            {
                let cfg = ui.config.borrow();
                if let Err(e) = crate::config::save(&cfg) {
                    tracing::warn!("保存配置失败: {e}");
                }
            }
            tracing::info!(
                "[SETTINGS] 优雅关闭超时 = {}",
                value.map(|s| format!("{s}s")).unwrap_or_else(|| "不超时".into())
            );
        });
    }
    group.add(&shutdown_timeout);

    let dir_row = adw::ActionRow::new();
    dir_row.set_title("保存位置");
    dir_row.set_subtitle(&ui.config.borrow().download_dir);
    // 更改 + 打开都放在保存位置这一行里。
    let open_dir = gtk::Button::with_label("打开");
    open_dir.set_valign(gtk::Align::Center);
    open_dir.set_tooltip_text(Some("在文件管理器中打开下载目录"));
    {
        let ui = ui.clone();
        open_dir.connect_clicked(move |_| ui.open_download_dir());
    }
    dir_row.add_suffix(&open_dir);

    let change = gtk::Button::with_label("更改");
    change.set_valign(gtk::Align::Center);
    dir_row.add_suffix(&change);
    group.add(&dir_row);
    {
        let ui = ui.clone();
        let win = win.clone();
        let row = dir_row.clone();
        change.connect_clicked(move |_| {
            let dialog = gtk::FileDialog::new();
            dialog.set_title("选择保存目录");
            let ui = ui.clone();
            let row = row.clone();
            dialog.select_folder(Some(&win), None::<&gio::Cancellable>, move |res| {
                let Ok(file) = res else { return };
                let Some(path) = file.path() else { return };
                let shown = path.to_string_lossy().to_string();
                if let Err(e) = std::fs::create_dir_all(&path) {
                    tracing::warn!("创建下载目录 {} 失败: {e}", path.display());
                }
                ui.config.borrow_mut().download_dir = shown.clone();
                {
                    let cfg = ui.config.borrow();
                    if let Err(e) = crate::config::save(&cfg) {
                        tracing::warn!("保存配置失败: {e}");
                    }
                }
                row.set_subtitle(&shown);
                let _ = ui.cmd_tx.borrow().try_send(Command::SetDownloadDir(path));
            });
        });
    }

    let autostart = adw::SwitchRow::new();
    autostart.set_title("开机启动");
    autostart.set_subtitle("登录后在托盘常驻，自动等手机发送");
    autostart.set_active(ui.config.borrow().autostart);
    {
        let ui = ui.clone();
        autostart.connect_active_notify(move |row| {
            let active = row.is_active();
            if active == ui.config.borrow().autostart {
                return;
            }
            if let Err(e) = crate::config::set_autostart(active) {
                tracing::warn!("写入开机启动失败: {e}");
                return;
            }
            ui.config.borrow_mut().autostart = active;
            {
                let cfg = ui.config.borrow();
                if let Err(e) = crate::config::save(&cfg) {
                    tracing::warn!("保存配置失败: {e}");
                }
            }
        });
    }
    group.add(&autostart);
    page.add(&group);

    // ---- 发送 ----
    let send_group = adw::PreferencesGroup::new();
    send_group.set_title("发送");
    send_group.set_description(Some("手机接收本机文件时的行为"));

    // 写凭据后接收端未接入 GO 时，是否自动重发 P2pInfo。
    let resend_credentials = adw::SwitchRow::new();
    resend_credentials.set_title("自动重发凭据");
    resend_credentials.set_subtitle(
        "写入 P2pInfo 后每 5 秒检查接收端是否接入 GO；接入后掉线（1→0）时自动改用 p2p_dev_addr 下发一次备用凭据。\
         当前后端实现不再按本开关分支（配置项仅保留待后续恢复周期重发）。",
    );
    resend_credentials.set_active(ui.config.borrow().auto_resend_credentials);
    {
        let ui = ui.clone();
        resend_credentials.connect_active_notify(move |row| {
            let active = row.is_active();
            if active == ui.config.borrow().auto_resend_credentials {
                return;
            }
            ui.config.borrow_mut().auto_resend_credentials = active;
            {
                let cfg = ui.config.borrow();
                if let Err(e) = crate::config::save(&cfg) {
                    tracing::warn!("保存配置失败: {e}");
                }
            }
            tracing::info!("[SETTINGS] 自动重发凭据 = {active}");
        });
    }
    send_group.add(&resend_credentials);

    // 建 P2P GO 时的选频策略（Toggle 二选一）。
    let freq_row = adw::ActionRow::new();
    freq_row.set_title("GO 建组选频策略");
    let toggle_group = adw::ToggleGroup::new();
    toggle_group.set_homogeneous(true);
    for (name, label, tooltip) in [
        ("peer_wifi", "接收端", "优先使用接收端 CHAR_STATUS 上报的 5GHz Wi-Fi 频率"),
        ("auto", "原[5,2]", "沿用原 5GHz 优先、失败回退 2.4GHz 的自动选频"),
    ] {
        let t = adw::Toggle::builder()
            .name(name)
            .label(label)
            .tooltip(tooltip)
            .build();
        toggle_group.add(t);
    }
    toggle_group.set_active_name(Some(&ui.config.borrow().go_freq_policy));
    {
        let ui = ui.clone();
        toggle_group.connect_active_name_notify(move |group| {
            let Some(policy) = group.active_name().map(|s| s.to_string()) else {
                return;
            };
            if policy == ui.config.borrow().go_freq_policy {
                return;
            }
            ui.config.borrow_mut().go_freq_policy = policy.clone();
            {
                let cfg = ui.config.borrow();
                if let Err(e) = crate::config::save(&cfg) {
                    tracing::warn!("保存配置失败: {e}");
                }
            }
            tracing::info!("[SETTINGS] GO 建组选频策略 = {policy}");
        });
    }
    freq_row.add_suffix(&toggle_group);
    send_group.add(&freq_row);

    page.add(&send_group);

    // ---- 关于 ----
    let about = adw::PreferencesGroup::new();
    about.set_title("关于");
    let ver = adw::ActionRow::new();
    ver.set_title("MTA 互传");
    ver.set_subtitle(&format!(
        "版本 {} · GPL-3.0 · 互传联盟 Linux 客户端",
        env!("CARGO_PKG_VERSION")
    ));
    about.add(&ver);

    // 日志级别：即时生效，无需重启。写入 XDG 状态目录（本地时区时间戳）。
    let log_row = adw::ComboRow::new();
    log_row.set_title("日志级别");
    let log_path = crate::logging::log_file_path();
    log_row.set_subtitle(&format!(
        "控制写入 {} 的详细程度；调试用 debug，平时 info 即可",
        log_path.display()
    ));
    let log_strings = gtk::StringList::new(&[]);
    for level in LogLevel::ALL {
        log_strings.append(level.label());
    }
    log_row.set_model(Some(&log_strings));
    let current_log = LogLevel::ALL
        .iter()
        .position(|l| *l == ui.config.borrow().log_level)
        .unwrap_or(2) as u32;
    log_row.set_selected(current_log);
    {
        let ui = ui.clone();
        log_row.connect_selected_notify(move |row| {
            let Some(level) = LogLevel::ALL.get(row.selected() as usize).copied() else {
                return;
            };
            if level == ui.config.borrow().log_level {
                return;
            }
            ui.config.borrow_mut().log_level = level;
            {
                let cfg = ui.config.borrow();
                if let Err(e) = crate::config::save(&cfg) {
                    tracing::warn!("保存配置失败: {e}");
                }
            }
            ui.log_handle.set_level(level);
            tracing::info!("[SETTINGS] 日志级别 = {level}（立即生效）");
        });
    }
    about.add(&log_row);
    page.add(&about);

    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    let scroll = gtk::ScrolledWindow::new();
    scroll.set_child(Some(&page));
    scroll.set_vexpand(true);
    toolbar.set_content(Some(&scroll));
    win.set_content(Some(&toolbar));
    win.present();
    *ui.window.borrow_mut() = Some(win);
}
