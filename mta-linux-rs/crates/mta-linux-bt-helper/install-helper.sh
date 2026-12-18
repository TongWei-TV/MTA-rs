#!/bin/sh
# 安装 root 蓝牙复位 helper（测试用，需 root）。
# 正式 .deb 打包时把这些文件纳入包。
set -eu
cd "$(dirname "$0")"

BIN_SRC="../../target/release/mta-linux-bt-helper"
BIN="/usr/local/bin/mta-linux-bt-helper"
SYSTEMD="/etc/systemd/system/mta-linux-bt-helper.service"
DBUS="/usr/share/dbus-1/system-services/io.github.mtalinux.BluetoothReset.service"
DBUS_POLICY="/etc/dbus-1/system.d/io.github.mtalinux.BluetoothReset.conf"
POLKIT="/usr/share/polkit-1/actions/io.github.mtalinux.bluetooth-reset.policy"

echo ">> 需要 root 安装蓝牙复位 helper"
sudo -k 2>/dev/null || true
sudo -p '输入 root 密码: ' true
sudo install -m755 "$BIN_SRC" "$BIN"
sed "s|@BIN@|$BIN|g" data/mta-linux-bt-helper.service | sudo tee "$SYSTEMD" >/dev/null
sed "s|@BIN@|$BIN|g" data/io.github.mtalinux.BluetoothReset.service | sudo tee "$DBUS" >/dev/null
sudo tee "$DBUS_POLICY" >/dev/null <<'POLICY'
<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-BUS Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <policy user="root">
    <allow own="io.github.mtalinux.BluetoothReset"/>
    <allow send_destination="io.github.mtalinux.BluetoothReset"/>
  </policy>
  <policy context="default">
    <allow send_destination="io.github.mtalinux.BluetoothReset"/>
  </policy>
</busconfig>
POLICY
sudo install -m644 data/io.github.mtalinux.bluetooth-reset.policy "$POLKIT"
sudo systemctl daemon-reload
sudo systemctl enable mta-linux-bt-helper.service
sudo systemctl restart mta-linux-bt-helper.service
echo "helper 已安装并启动：$BIN"
echo "状态：systemctl status mta-linux-bt-helper"
