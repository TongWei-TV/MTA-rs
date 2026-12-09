#!/bin/sh
# 发送方向全量通信采集（采集专用）。
# 注入合成 P2P 组绕开本机网卡无 P2P 的限制，让流程走到 BLE 写凭据 + WSS 服务，
# 采集本机发出的通信数据；手机连不上热点 → 预期超时失败后自动结束。
#
# 用法：./run_send_capture.sh [MTA_SEND_ADDR=XX:XX:...]
# 日志：send_capture.log
set -eu
ROOT=$(cd "$(dirname "$0")" && pwd)
cd "$ROOT"

CARGO_HOME="$ROOT/.cargo"
RUSTUP_HOME="$ROOT/.rustup"
PATH="$CARGO_HOME/bin:$PATH"
SYS="$ROOT/.gtk-sysroot"
PKG_CONFIG_PATH="$SYS/usr/lib/x86_64-linux-gnu/pkgconfig:$SYS/usr/share/pkgconfig:$ROOT/.pkgconfig:${PKG_CONFIG_PATH:-}"
RUSTFLAGS="${RUSTFLAGS:+$RUSTFLAGS }-L $SYS/usr/lib/x86_64-linux-gnu"
export CARGO_HOME RUSTUP_HOME PATH PKG_CONFIG_PATH RUSTFLAGS

LOG="$ROOT/send_capture.log"
: > "$LOG"
echo "采集日志: $LOG"
echo ">>> 请先在 meizu17 上打开互传「接收」界面"
echo ">>> 采集到发送失败/超时会自动结束；也可 Ctrl-C 停止"
echo

echo "=== 编译 send_capture ===" >> "$LOG"
(cd "$ROOT/mtapy-rs" && cargo build -p mtapy-sender --bin send_capture) >> "$LOG" 2>&1

echo "=== 运行发送采集 ===" >> "$LOG"
MTA_SEND_CAPTURE=1 "$ROOT/mtapy-rs/target/debug/send_capture" 2>&1 | tee -a "$LOG"
