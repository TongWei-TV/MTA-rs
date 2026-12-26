#!/bin/sh
# 卸载 / 清理 MTA-rs 的所有安装痕迹（覆盖三代命名：mtapy / mta-linux / mta-rs）。
#
# 用法：
#   sh uninstall.sh              # 卸载程序与服务，保留用户配置/下载文件（默认）
#   sh uninstall.sh --purge      # 再删除配置目录 ~/.config/mta-* 与自动启动项
#
# 需要 root 的部分会 sudo；用户态文件直接删。脚本幂等，可重复运行。
set -eu

cd "$(dirname "$0")"
PURGE=0
[ "${1:-}" = "--purge" ] && PURGE=1

echo "=== MTA-rs 卸载 / 清理 ==="
echo "模式: $([ "$PURGE" -eq 1 ] && echo '卸载 + 删除配置(--purge)' || echo '卸载（保留配置/下载）')"

# ---------- 1. 停止并禁用 systemd 服务（root）----------
echo
echo ">> 停止/禁用 systemd helper 服务"
if command -v systemctl >/dev/null 2>&1; then
    for unit in mtapy-bt-helper mtapy-p2p-helper mta-linux-bt-helper mta-linux-p2p-helper \
                mta-rs-bt-helper mta-rs-p2p-helper; do
        if systemctl list-unit-files "$unit.service" 2>/dev/null | grep -q "$unit"; then
            echo "   停止 $unit"
            sudo -n systemctl disable --now "$unit.service" 2>/dev/null || \
                sudo systemctl disable --now "$unit.service" 2>/dev/null || true
        fi
    done
    sudo -n systemctl daemon-reload 2>/dev/null || sudo systemctl daemon-reload 2>/dev/null || true
fi

# ---------- 2. 删除系统级文件（root）----------
echo
echo ">> 删除系统级 helper / D-Bus / polkit 文件"
sudo -n true 2>/dev/null || sudo -p '输入 root 密码: ' true
for name in \
    mtapy-bt-helper mtapy-p2p-helper mta-linux-bt-helper mta-linux-p2p-helper \
    mta-rs-bt-helper mta-rs-p2p-helper; do
    sudo rm -f "/usr/local/bin/$name" "/etc/systemd/system/$name.service"
done
for svc in \
    io.github.mtalinux.BluetoothReset io.github.mtalinux.P2PHelper \
    io.github.mta_rs.BluetoothReset io.github.mta_rs.P2PHelper; do
    sudo rm -f "/usr/share/dbus-1/system-services/$svc.service"
    sudo rm -f "/etc/dbus-1/system.d/$svc.conf"
done
sudo rm -f /usr/share/polkit-1/actions/io.github.mtalinux.bluetooth-reset.policy
sudo rm -f /usr/share/polkit-1/actions/io.github.mta_rs.bluetooth_reset.policy

# ---------- 3. 删除用户级文件 ----------
echo
echo ">> 删除用户级二进制 / 桌面项 / 图标 / D-Bus service"
for name in mta-linux mta-receive mta-rs mta-rs-gtk; do
    rm -f "$HOME/.local/bin/$name"
done
for id in io.github.mtalinux.MtaLinux io.github.mta_rs.MtaRs io.github.mta_rs.MtaRsReceive; do
    rm -f "$HOME/.local/share/applications/$id.desktop"
    rm -f "$HOME/.local/share/dbus-1/services/$id.service"
    rm -f "$HOME/.local/share/icons/hicolor/scalable/apps/$id.svg"
done
# 运行时资源（仅删安装脚本装入的文件，保留用户可能放入的自定义文件）。
DATA_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/mta-rs"
rm -f "$DATA_DIR/brands.json"
rm -f "$DATA_DIR/icons/tray-normal-22.argb" "$DATA_DIR/icons/tray-normal-48.argb" \
      "$DATA_DIR/icons/tray-offline-22.argb" "$DATA_DIR/icons/tray-offline-48.argb"
rm -f "$DATA_DIR/icons/brands/"*.png "$DATA_DIR/icons/brands/"*.svg
rmdir "$DATA_DIR/icons/brands" "$DATA_DIR/icons" "$DATA_DIR" 2>/dev/null || true
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -q -t "$HOME/.local/share/icons/hicolor" 2>/dev/null || true
fi
if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database -q "$HOME/.local/share/applications" 2>/dev/null || true
fi

# ---------- 4. --purge：删除配置/自动启动 ----------
if [ "$PURGE" -eq 1 ]; then
    echo
    echo ">> 删除配置目录与自动启动项（--purge）"
    for d in ~/.config/mtapy ~/.config/mta-linux ~/.config/mta-rs ~/.config/mta-receive; do
        if [ -d "$d" ]; then
            echo "   删除 $d"
            rm -rf "$d"
        fi
    done
    for id in io.github.mtalinux.MtaReceive io.github.mta_rs.MtaRs \
              io.github.mta_rs.MtaRsReceive; do
        rm -f "$HOME/.config/autostart/$id.desktop"
    done
else
    echo
    echo ">> 已保留配置目录（~/.config/mta-*）与下载目录；需要一起删除请加 --purge"
fi

echo
echo "=== 卸载完成 ==="
echo "验证：systemctl list-unit-files | grep -i mta 应无输出；"
echo "      ls /usr/local/bin | grep -i mta 应无输出。"
