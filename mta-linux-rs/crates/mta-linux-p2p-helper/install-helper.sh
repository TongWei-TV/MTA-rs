#!/bin/sh
# 安装 root P2P helper（测试用，需 root）。
# 正式 .deb 打包时把这些文件纳入包。
set -eu
cd "$(dirname "$0")"
ROOT=$(cd ../.. && pwd)
if [ -f "$ROOT/.run/gtk-env.sh" ]; then . "$ROOT/.run/gtk-env.sh"; fi

BIN_SRC="../../target/release/mta-linux-p2p-helper"
BIN="/usr/local/bin/mta-linux-p2p-helper"
SYSTEMD="/etc/systemd/system/mta-linux-p2p-helper.service"
DBUS="/usr/share/dbus-1/system-services/io.github.mtalinux.P2PHelper.service"
DBUS_POLICY="/etc/dbus-1/system.d/io.github.mtalinux.P2PHelper.conf"

echo ">> 需要 root 安装 P2P helper"
sudo -k 2>/dev/null || true
sudo -p '输入 root 密码: ' true
sudo install -m755 "$BIN_SRC" "$BIN"
sed "s|@BIN@|$BIN|g" data/mta-linux-p2p-helper.service | sudo tee "$SYSTEMD" >/dev/null
sed "s|@BIN@|$BIN|g" data/io.github.mtalinux.P2PHelper.service | sudo tee "$DBUS" >/dev/null
sudo tee "$DBUS_POLICY" >/dev/null <<'POLICY'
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
echo "helper 已安装并启动：$BIN"
echo "状态：systemctl status mta-linux-p2p-helper"
