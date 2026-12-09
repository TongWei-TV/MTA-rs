#!/bin/sh
# 启动 mtapy-ble 广播（主广播 + 扫描响应），用于手机互传列表验证。
# 用法：在真实终端里执行 ./run_adv.sh，按 Ctrl-C 退出。
set -e
cd "$(dirname "$0")"

BIN=mtapy-rs/target/debug/adv-check
if [ ! -x "$BIN" ]; then
    echo "二进制不存在，先构建：" >&2
    echo "  cd mtapy-rs && cargo build -p mtapy-ble --bin adv-check" >&2
    exit 1
fi

echo "如果上次运行后手机搜不到设备，先执行： sudo systemctl restart bluetooth"
echo
exec "$BIN"
