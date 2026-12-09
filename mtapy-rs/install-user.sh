#!/bin/sh
# 安装到当前用户（无需 root）。依赖：libgtk-4-dev libadwaita-1-dev
set -eu
cd "$(dirname "$0")"
ROOT=$(cd .. && pwd)
if [ -f "$ROOT/.run/gtk-env.sh" ]; then
    . "$ROOT/.run/gtk-env.sh"
fi

BIN_SRC="target/release/mta-linux"
echo ">> 构建 release"
cargo build --release -p mtapy-gtk

BIN="$HOME/.local/bin/mta-linux"
APP_DIR="$HOME/.local/share/applications"
ICON_DIR="$HOME/.local/share/icons/hicolor/scalable/apps"
DBUS_DIR="$HOME/.local/share/dbus-1/services"
OLD_APP_ID="io.github.mtalinux.MtaReceive"
NEW_APP_ID="io.github.mtalinux.MtaLinux"

mkdir -p "$(dirname "$BIN")" "$APP_DIR" "$ICON_DIR" "$DBUS_DIR"
install -m755 "$BIN_SRC" "$BIN"
install -m644 crates/mtapy-gtk/data/icons/mta-linux-app-icon.svg \
    "$ICON_DIR/$NEW_APP_ID.svg"
sed "s|@BIN@|$BIN|g" crates/mtapy-gtk/data/$NEW_APP_ID.desktop.in \
    > "$APP_DIR/$NEW_APP_ID.desktop"
sed "s|@BIN@|$BIN|g" crates/mtapy-gtk/data/$NEW_APP_ID.service.in \
    > "$DBUS_DIR/$NEW_APP_ID.service"

# 清理旧版（MtaReceive / mta-receive）的安装痕迹，避免两个应用菜单项/托盘/自启。
rm -f "$HOME/.local/bin/mta-receive" \
      "$APP_DIR/$OLD_APP_ID.desktop" \
      "$DBUS_DIR/$OLD_APP_ID.service" \
      "$ICON_DIR/$OLD_APP_ID.svg" \
      "$HOME/.config/autostart/$OLD_APP_ID.desktop"

if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -q -t "$HOME/.local/share/icons/hicolor" 2>/dev/null || true
fi
if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database -q "$APP_DIR" 2>/dev/null || true
fi

echo "已安装：$BIN"
echo "配置目录：~/.config/mta-linux（旧 mta-receive 配置会自动迁移）"
echo "应用菜单：MTA 互传（首次启动不会自动开机启动，去设置里打开）"
echo "发送：文件管理器右键「使用 MTA 发送」→ 设备列表；传输链路尚未接入"
echo "托盘依赖 GNOME 扩展：AppIndicator and KStatusNotifierItem Support"
