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

BIN="$HOME/.local/bin/mta-rs-gtk"
mkdir -p "$(dirname "$BIN")" 2>/dev/null || true
mkdir -p "$(dirname "$BIN")" "$HOME/.local/share/applications" \
    "$HOME/.local/share/icons/hicolor/scalable/apps" "$HOME/.local/share/dbus-1/services"
install -m755 target/release/mta-rs-gtk "$HOME/.local/bin/mta-rs-gtk"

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

# 运行时资源（brands.json / 品牌图标 / 托盘图标）不编进二进制，装到 XDG 数据目录。
# 前端按 $XDG_DATA_HOME/mta-rs（缺省 ~/.local/share/mta-rs）读取。
DATA_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/mta-rs"
echo ">> 安装运行时资源到 $DATA_DIR"
mkdir -p "$DATA_DIR/icons/brands"
install -m644 resources/brands.json "$DATA_DIR/brands.json"
install -m644 resources/icons/tray-normal-22.argb resources/icons/tray-normal-48.argb \
    resources/icons/tray-offline-22.argb resources/icons/tray-offline-48.argb \
    "$DATA_DIR/icons/"
install -m644 resources/icons/brands/*.png "$DATA_DIR/icons/brands/"

echo "GTK 前端已安装：$BIN"
echo "运行时资源：$DATA_DIR（brands.json / 品牌图标 / 托盘图标，可自定义覆盖）"
echo "应用菜单：MTA 互传（GTK 前端为独立二进制 $BIN，不含 CLI 子命令）"

# 两个 root helper 必须装到系统目录（systemd system unit / 系统 D-Bus；蓝牙复位另需 polkit），
# GTK 的蓝牙复位与真 P2P GO 发送依赖它们。为让本脚本自包含、
# 与 install-user.sh 无先后依赖，这里直接构建并安装。
echo ">> 构建 + 安装蓝牙复位 helper（root，需 sudo）"
cargo build --release -p mta-rs-bt-helper
sh crates/mta-rs-bt-helper/install-helper.sh

echo ">> 构建 + 安装 P2P GO helper（root，需 sudo）"
cargo build --release -p mta-rs-p2p-helper
sh crates/mta-rs-p2p-helper/install-helper.sh

echo "全部完成。CLI（mta-rs）为可选，由 install-user.sh 单独安装；本脚本不依赖它。"
