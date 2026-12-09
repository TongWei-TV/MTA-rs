#!/bin/sh
# 全量通信采集：启动接收服务 + 自动配对 Agent + BlueZ 事件监控，
# 所有通信（原始字节 + 解析字段 + 解密信息）以 [CAP] 前缀写入 capture.log。
#
# 用法（在真实终端里运行，然后按提示在手机上操作）：
#   ./run_capture.sh
# Ctrl-C 结束采集。日志：capture.log（带毫秒时间戳）
set -eu
ROOT=$(cd "$(dirname "$0")" && pwd)
cd "$ROOT"

CARGO_HOME="$ROOT/.cargo"
RUSTUP_HOME="$ROOT/.rustup"
PATH="$CARGO_HOME/bin:$PATH"
export CARGO_HOME RUSTUP_HOME PATH

LOG="$ROOT/capture.log"
: > "$LOG"
echo "采集日志: $LOG"
echo ">>> 启动服务后，请在红米手机上：互传 → 选 MTA-Debian → 发送文件"
echo ">>> Ctrl-C 结束"
echo

echo "=== 启动前蓝牙状态 ===" >> "$LOG"
bluetoothctl show 2>/dev/null | grep -E "Pairable|Discoverable|Powered" >> "$LOG" || true
echo >> "$LOG"

# 二进制已编译好；如需重编译用下面这行（去掉注释）
# (cd "$ROOT/mtapy-rs" && cargo build -p mtapy-receiver --bin capture) >> "$LOG" 2>&1

echo "=== 运行采集（所有 [CAP] 日志）===" >> "$LOG"
"$ROOT/mtapy-rs/target/debug/capture" 2>&1 | tee -a "$LOG"
