//! StatusNotifierItem 托盘（GNOME 需 AppIndicator and KStatusNotifierItem Support 扩展）。

use async_channel::Sender;
use ksni::TrayMethods;

/// 托盘菜单里能触发的 UI 动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiCommand {
    OpenFolder,
    Settings,
    UnblockBluetooth,
    ResetBluetooth,
    Quit,
}

/// 托盘上显示的状态。
#[derive(Debug, Clone)]
pub struct TrayState {
    /// 菜单第一行 / 悬浮提示的短状态，如「等待手机发送」。
    pub headline: String,
    /// 悬浮提示的详情，如「蓝牙广播中 · MTA-Debian」。
    pub detail: String,
    /// 出错 / 广播丢失时标红。
    pub attention: bool,
}

impl Default for TrayState {
    fn default() -> Self {
        Self {
            headline: "正在启动…".into(),
            detail: "初始化蓝牙广播".into(),
            attention: false,
        }
    }
}

const PX_NORMAL_22: &[u8] = include_bytes!("../../../resources/icons/tray-normal-22.argb");
const PX_NORMAL_48: &[u8] = include_bytes!("../../../resources/icons/tray-normal-48.argb");
const PX_OFFLINE_22: &[u8] = include_bytes!("../../../resources/icons/tray-offline-22.argb");
const PX_OFFLINE_48: &[u8] = include_bytes!("../../../resources/icons/tray-offline-48.argb");

fn pixmap(data: &'static [u8], size: i32) -> ksni::Icon {
    ksni::Icon {
        width: size,
        height: size,
        data: data.to_vec(),
    }
}

struct MtaTray {
    ui: Sender<UiCommand>,
    st: TrayState,
}

impl MtaTray {
    /// 正常/异常两套图标；ARGB 预生成，不依赖图标主题。
    fn pixmaps(&self) -> Vec<ksni::Icon> {
        if self.st.attention {
            vec![
                pixmap(PX_OFFLINE_22, 22),
                pixmap(PX_OFFLINE_48, 48),
            ]
        } else {
            vec![
                pixmap(PX_NORMAL_22, 22),
                pixmap(PX_NORMAL_48, 48),
            ]
        }
    }
}

impl ksni::Tray for MtaTray {
    const MENU_ON_ACTIVATE: bool = true;

    fn id(&self) -> String {
        crate::APP_ID.into()
    }

    fn title(&self) -> String {
        "MTA 互传".into()
    }

    fn icon_name(&self) -> String {
        String::new()
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        self.pixmaps()
    }

    fn attention_icon_name(&self) -> String {
        String::new()
    }

    fn attention_icon_pixmap(&self) -> Vec<ksni::Icon> {
        self.pixmaps()
    }

    fn status(&self) -> ksni::Status {
        if self.st.attention {
            ksni::Status::NeedsAttention
        } else {
            ksni::Status::Active
        }
    }

    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip {
            title: format!("MTA 互传 · {}", self.st.headline),
            description: self.st.detail.clone(),
            icon_name: "bluetooth-active-symbolic".into(),
            icon_pixmap: vec![],
        }
    }

    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        use ksni::menu::{MenuItem, StandardItem};

        let status = StandardItem {
            label: self.st.headline.clone(),
            enabled: false,
            ..Default::default()
        };

        let open = StandardItem {
            label: "打开下载目录".into(),
            icon_name: "folder-download-symbolic".into(),
            activate: Box::new(|t: &mut Self| {
                let _ = t.ui.try_send(UiCommand::OpenFolder);
            }),
            ..Default::default()
        };

        let settings = StandardItem {
            label: "设置…".into(),
            icon_name: "preferences-system-symbolic".into(),
            activate: Box::new(|t: &mut Self| {
                let _ = t.ui.try_send(UiCommand::Settings);
            }),
            ..Default::default()
        };

        let unblock = StandardItem {
            label: "解锁蓝牙（GNOME 软阻塞）".into(),
            icon_name: "bluetooth-active-symbolic".into(),
            activate: Box::new(|t: &mut Self| {
                let _ = t.ui.try_send(UiCommand::UnblockBluetooth);
            }),
            ..Default::default()
        };

        let reset = StandardItem {
            label: "重置蓝牙（管理员授权）".into(),
            icon_name: "bluetooth-disabled-symbolic".into(),
            activate: Box::new(|t: &mut Self| {
                let _ = t.ui.try_send(UiCommand::ResetBluetooth);
            }),
            ..Default::default()
        };

        let quit = StandardItem {
            label: "退出".into(),
            icon_name: "application-exit-symbolic".into(),
            activate: Box::new(|t: &mut Self| {
                let _ = t.ui.try_send(UiCommand::Quit);
            }),
            ..Default::default()
        };

        let mut items = vec![
            MenuItem::from(status),
            MenuItem::Separator,
            MenuItem::from(open),
            MenuItem::from(settings),
        ];
        if self.st.attention {
            items.push(MenuItem::from(unblock));
        }
        items.push(MenuItem::from(reset));
        items.push(MenuItem::Separator);
        items.push(MenuItem::from(quit));
        items
    }
}

/// 启动托盘线程，返回状态更新通道；托盘不可用时只记日志。
pub fn spawn(ui_tx: Sender<UiCommand>) -> Sender<TrayState> {
    let (tx, rx) = async_channel::unbounded::<TrayState>();
    std::thread::Builder::new()
        .name("mta-tray".into())
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(e) => {
                    tracing::warn!("托盘 runtime 创建失败: {e}");
                    return;
                }
            };
            rt.block_on(async move {
                let tray = MtaTray {
                    ui: ui_tx,
                    st: TrayState::default(),
                };
                match tray.assume_sni_available(true).spawn().await {
                    Ok(handle) => {
                        while let Ok(st) = rx.recv().await {
                            if handle.update(move |t| t.st = st).await.is_none() {
                                break;
                            }
                        }
                        handle.shutdown().await;
                    }
                    Err(e) => {
                        tracing::warn!("系统托盘不可用（缺 AppIndicator 扩展？）: {e}");
                    }
                }
            });
        })
        .ok();
    tx
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tray(attention: bool) -> MtaTray {
        let (tx, _rx) = async_channel::unbounded();
        MtaTray {
            ui: tx,
            st: TrayState {
                attention,
                ..TrayState::default()
            },
        }
    }

    fn center_rgb(icon: &ksni::Icon) -> (u8, u8, u8, u8) {
        let i = ((icon.height as usize / 2) * icon.width as usize
            + icon.width as usize / 2)
            * 4;
        let d = &icon.data[i..i + 4];
        (d[0], d[1], d[2], d[3])
    }

    #[test]
    fn normal_icon_is_blue() {
        let icons = tray(false).pixmaps();
        assert_eq!(icons.len(), 2);
        assert_eq!(icons[1].width, 48);
        let (a, r, g, b) = center_rgb(&icons[1]);
        assert_eq!(a, 255);
        assert!((r as i16 - 0x2b).abs() <= 3, "r={r}");
        assert!((g as i16 - 0x65).abs() <= 3, "g={g}");
        assert!((b as i16 - 0xec).abs() <= 3, "b={b}");
    }

    #[test]
    fn error_icon_is_gray() {
        let icons = tray(true).pixmaps();
        let (a, r, g, b) = center_rgb(&icons[1]);
        assert_eq!(a, 255);
        assert_eq!((r, g, b), (0x77, 0x76, 0x7b));
    }
}
