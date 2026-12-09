#!/bin/bash
# 捕获红米蓝牙发送文件 / 配对过程：用户态 D-Bus 信号 + bluetoothctl 交互事件
LOGDIR="/home/television/DSH-Tauri/MTA-LINUX/bt-pair-debug"
STAMP=$(date +%Y%m%d_%H%M%S)
DBUSLOG="$LOGDIR/dbus_${STAMP}.log"
CTL_LOG="$LOGDIR/bluetoothctl_${STAMP}.log"
echo "[capture] start $(date '+%F %T')" | tee "$LOGDIR/capture.meta"
dbus-monitor --session \
  "sender='org.bluez'" \
  "interface='org.bluez.Device1'" \
  "interface='org.bluez.Adapter1'" \
  "interface='org.bluez.obex.Client1'" \
  "interface=org.openobex.*" \
  > "$LOGDIR/dbus_${STAMP}.log" 2>&1 &
echo $! > "$LOGDIR/dbus.pid"
echo "[capture] dbus-monitor pid=$(cat $LOGDIR/dbus.pid) -> $DBUSLOG" | tee -a "$LOGDIR/capture.meta"
