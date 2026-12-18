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
cargo build --release -p mta-linux-gtk

BIN="$HOME/.local/bin/mta-linux"
APP_DIR="$HOME/.local/share/applications"
ICON_DIR="$HOME/.local/share/icons/hicolor/scalable/apps"
DBUS_DIR="$HOME/.local/share/dbus-1/services"
OLD_APP_ID="io.github.mtalinux.MtaReceive"
NEW_APP_ID="io.github.mtalinux.MtaLinux"

mkdir -p "$(dirname "$BIN")" "$APP_DIR" "$ICON_DIR" "$DBUS_DIR"
install -m755 "$BIN_SRC" "$BIN"

# 真 Wi-Fi Direct GO（P2P）需要拉起组接口、配置 192.168.49.1/24 并启动
# dnsmasq DHCP，这些操作要求 CAP_NET_ADMIN（root 或文件能力）。
# 每次 install 会覆盖二进制、丢掉旧能力，因此装完立刻重设。
# 注意：赋予文件能力后，任何能执行该二进制的用户都会获得 CAP_NET_ADMIN。
CAP="cap_net_admin,cap_net_bind_service,cap_net_raw+eip"
SETCAP=""
for p in setcap /sbin/setcap /usr/sbin/setcap; do
    if command -v "$p" >/dev/null 2>&1 || [ -x "$p" ]; then
        SETCAP="$p"
        break
    fi
done
if [ -n "$SETCAP" ]; then
    echo ">> 设置 P2P 所需文件能力（需要 sudo 密码，输入一次）"
    if sudo "$SETCAP" "$CAP" "$BIN"; then
        echo "已为 $BIN 设置 $CAP（真 P2P GO 可用）"
    else
        echo ">> 能力设置失败或已取消。真 P2P GO 需要 CAP_NET_ADMIN；"
        echo "   可稍后手动执行：sudo $SETCAP $CAP $BIN"
    fi
else
    echo ">> 未找到 setcap（libcap2-bin），无法自动授予 CAP_NET_ADMIN；真 P2P 将不可用。"
fi

install -m644 crates/mta-linux-gtk/data/icons/mta-linux-app-icon.svg \
    "$ICON_DIR/$NEW_APP_ID.svg"
sed "s|@BIN@|$BIN|g" crates/mta-linux-gtk/data/$NEW_APP_ID.desktop.in \
    > "$APP_DIR/$NEW_APP_ID.desktop"
sed "s|@BIN@|$BIN|g" crates/mta-linux-gtk/data/$NEW_APP_ID.service.in \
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
echo "发送：文件管理器右键「使用 MTA 发送」→ 设备列表（P2P 能力/权限自动检测）"
echo "托盘依赖 GNOME 扩展：AppIndicator and KStatusNotifierItem Support"
echo "提示：真 P2P GO 需要 CAP_NET_ADMIN；若未授予，请开启设置里的「用普通 AP 冒充 Wi-Fi Direct GO」"
echo "权限只在安装时申请一次；升级/重装需要重新设置。"

# 下面两个 helper 必须装到系统目录（systemd system unit / 系统 D-Bus / polkit），
# 单用户安装做不到。它们共用上面 setcap 的 sudo 密码缓存，各自内部还会 sudo -k 后重取一次。

# 蓝牙复位 helper：拉起 root 安装脚本。
echo ">> 安装蓝牙复位 helper（root，需 sudo）"
sh crates/mta-linux-bt-helper/install-helper.sh

# P2P GO helper：真 Wi-Fi Direct GO 的 root 侧（独立 wpa_supplicant + p2p_group_add
# + dnsmasq）。以前只在其 crate 目录单独跑 install-helper.sh，容易漏装导致
# P2pInfo.mac 一直是旧版（写 group BSSID 而非 p2p_device_address）。这里一并安装。
echo ">> 构建 + 安装 P2P GO helper（root，需 sudo）"
cargo build --release -p mta-linux-p2p-helper
P2P_SRC="target/release/mta-linux-p2p-helper"
P2P_BIN="/usr/local/bin/mta-linux-p2p-helper"
P2P_UNIT="/etc/systemd/system/mta-linux-p2p-helper.service"
P2P_DBUS="/usr/share/dbus-1/system-services/io.github.mtalinux.P2PHelper.service"
P2P_POLICY="/etc/dbus-1/system.d/io.github.mtalinux.P2PHelper.conf"
sudo -k 2>/dev/null || true
sudo -p '输入 root 密码: ' true
sudo install -m755 "$P2P_SRC" "$P2P_BIN"
sed "s|@BIN@|$P2P_BIN|g" crates/mta-linux-p2p-helper/data/mta-linux-p2p-helper.service | sudo tee "$P2P_UNIT" >/dev/null
sed "s|@BIN@|$P2P_BIN|g" crates/mta-linux-p2p-helper/data/io.github.mtalinux.P2PHelper.service | sudo tee "$P2P_DBUS" >/dev/null
sudo tee "$P2P_POLICY" >/dev/null <<'POLICY'
<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-BUS Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <policy user="root">
    <allow own="io.github.mtalinux.P2PHelper"/>
    <allow send_destination="io.github.mtalinux.P2PHelper"/>
  </policy>
  <policy context="default">
    <allow send_destination="io.github.mtalinux.P2PHelper"/>
  </policy>
</busconfig>
POLICY
sudo systemctl daemon-reload
sudo systemctl enable mta-linux-p2p-helper.service
sudo systemctl restart mta-linux-p2p-helper.service
echo "P2P helper 已安装并启动：$P2P_BIN"
echo "状态：systemctl status mta-linux-p2p-helper"
