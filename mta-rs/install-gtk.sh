#!/bin/sh
# 安装 mta-rs 的 GTK 前端（可选；需 libgtk-4-dev libadwaita-1-dev）。
# 纯 CLI 用户只需 install-user.sh，本脚本不用。
set -eu
cd "$(dirname "$0")"
ROOT=$(cd .. && pwd)
if [ -f "$ROOT/.run/gtk-env.sh" ]; then
    . "$ROOT/.run/gtk-env.sh"
fi

echo ">> 构建 release GTK"
cargo build --release -p mta-rs-gtk

BIN="$HOME/.local/bin/mta-rs-gui"
mkdir -p "$BIN" 2>/dev/null || true
mkdir -p "$(dirname "$BIN")" "$HOME/.local/share/applications" \
    "$HOME/.local/share/icons/hicolor/scalable/apps" "$HOME/.local/share/dbus-1/services"
install -m755 target/release/mta-rs-gui "$HOME/.local/bin/mta-rs-gui"

APP_ID="io.github.mta_rs.MtaRs"
ICON_DIR="$HOME/.local/share/icons/hicolor/scalable/apps"
APP_DIR="$HOME/.local/share/applications"
DBUS_DIR="$HOME/.local/share/dbus-1/services"

install -m644 resources/icons/mta-rs-app-icon.svg "$ICON_DIR/$APP_ID.svg"
sed "s|@BIN@|$BIN|g" crates/mta-rs-gtk/data/$APP_ID.desktop.in > "$APP_DIR/$APP_ID.desktop"
sed "s|@BIN@|$BIN|g" crates/mta-rs-gtk/data/$APP_ID.service.in > "$DBUS_DIR/$APP_ID.service"

if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -q -t "$HOME/.local/share/icons/hicolor" 2>/dev/null || true
fi
if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database -q "$APP_DIR" 2>/dev/null || true
fi

echo "GTK 前端已安装：$BIN"
echo "应用菜单：MTA 互传；注意 GTK 与 CLI 共用同一二进制 $BIN（含 GTK 前端）"
echo "两个 root helper 由 install-user.sh 安装；若未装过请先运行 ./install-user.sh"
