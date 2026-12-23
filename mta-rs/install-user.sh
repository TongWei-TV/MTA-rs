#!/bin/sh
# 安装 mta-rs 纯 CLI 前端到当前用户（无需 root）。P2P GO 文件能力需要 sudo。
set -eu
cd "$(dirname "$0")"
ROOT=$(cd .. && pwd)
if [ -f "$ROOT/.run/gtk-env.sh" ]; then
    . "$ROOT/.run/gtk-env.sh"
fi

BIN_SRC="target/release/mta-rs"
echo ">> 构建 release CLI"
cargo build --release -p mta-rs-cli

BIN="$HOME/.local/bin/mta-rs"
mkdir -p "$(dirname "$BIN")"
install -m755 "$BIN_SRC" "$BIN"

# 真 Wi-Fi Direct GO（P2P）需要拉起组接口、配置 192.168.49.1/24 并启动
# dnsmasq DHCP，这些操作要求 CAP_NET_ADMIN（root 或文件能力）。
# 每次 install 会覆盖二进制、丢掉旧能力，因此装完立刻重设。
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

# 运行时资源（brands.json）不编进二进制，装到 XDG 数据目录，CLI 与 GTK 共用。
DATA_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/mta-rs"
echo ">> 安装运行时资源到 $DATA_DIR"
mkdir -p "$DATA_DIR/icons/brands"
install -m644 resources/brands.json "$DATA_DIR/brands.json"
for f in resources/icons/brands/*.png; do
    [ -e "$f" ] && install -m644 "$f" "$DATA_DIR/icons/brands/"
done

echo "已安装：$BIN"
echo "运行时资源：$DATA_DIR（brands.json，可自定义覆盖）"
echo "配置目录：~/.config/mta-rs（旧 mta-linux / mta-receive 配置会自动迁移）"
echo "使用："
echo "  mta-rs                     启动接收（广播常驻，手机发文件时 y/n 确认）"
echo "  mta-rs send <文件>         发送（不带 --device 时交互式选机）"
echo "  mta-rs config list         查看/修改设置"
echo "  mta-rs reset-bluetooth     复位蓝牙"
echo "  mta-rs --help              全部用法"
echo "提示：真 P2P GO 需要 CAP_NET_ADMIN；权限升级/重装需要重新设置。"

# 下面两个 helper 必须装到系统目录（systemd system unit / 系统 D-Bus；蓝牙复位另需 polkit），
# 单用户安装做不到。两个 helper 都是后端依赖，CLI 与 GTK 前端共用。

# 蓝牙复位 helper：先编译，再走 root 安装脚本。
echo ">> 构建 + 安装蓝牙复位 helper（root，需 sudo）"
cargo build --release -p mta-rs-bt-helper
sh crates/mta-rs-bt-helper/install-helper.sh

# P2P GO helper：真 Wi-Fi Direct GO 的 root 侧（独立 wpa_supplicant + p2p_group_add
# + dnsmasq）。发送建组必需。
echo ">> 构建 + 安装 P2P GO helper（root，需 sudo）"
cargo build --release -p mta-rs-p2p-helper
P2P_SRC="target/release/mta-rs-p2p-helper"
P2P_BIN="/usr/local/bin/mta-rs-p2p-helper"
P2P_UNIT="/etc/systemd/system/mta-rs-p2p-helper.service"
P2P_DBUS="/usr/share/dbus-1/system-services/io.github.mta_rs.P2PHelper.service"
P2P_POLICY="/etc/dbus-1/system.d/io.github.mta_rs.P2PHelper.conf"
sudo -k 2>/dev/null || true
sudo -p '输入 root 密码: ' true
sudo install -m755 "$P2P_SRC" "$P2P_BIN"
sed "s|@BIN@|$P2P_BIN|g" crates/mta-rs-p2p-helper/data/mta-rs-p2p-helper.service | sudo tee "$P2P_UNIT" >/dev/null
sed "s|@BIN@|$P2P_BIN|g" crates/mta-rs-p2p-helper/data/io.github.mta_rs.P2PHelper.service | sudo tee "$P2P_DBUS" >/dev/null
APP_USER="${SUDO_USER:-$(id -un)}"
sudo tee "$P2P_POLICY" >/dev/null <<POLICY
<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-BUS Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<!-- 仅 root 持有名字；仅安装用户 $APP_USER 可调用；其余本地用户由 dbus-daemon 拒绝。 -->
<busconfig>
  <policy user="root">
    <allow own="io.github.mta_rs.P2PHelper"/>
    <allow send_destination="io.github.mta_rs.P2PHelper"/>
  </policy>
  <policy user="$APP_USER">
    <allow send_destination="io.github.mta_rs.P2PHelper"/>
  </policy>
  <policy context="default">
    <deny send_destination="io.github.mta_rs.P2PHelper"/>
  </policy>
</busconfig>
POLICY
sudo systemctl daemon-reload
sudo systemctl enable mta-rs-p2p-helper.service
sudo systemctl restart mta-rs-p2p-helper.service
echo "P2P helper 已安装并启动：$P2P_BIN"
echo "状态：systemctl status mta-rs-p2p-helper"

echo ">> 旧版 mta-* 系统服务清理提示"
echo "若仍存在旧服务，请手动执行："
echo "  sudo systemctl disable --now mta-linux-p2p-helper.service mta-linux-bt-helper.service 2>/dev/null || true"
echo "  sudo rm -f /etc/systemd/system/mta-linux-*.service /usr/local/bin/mta-linux-*"
