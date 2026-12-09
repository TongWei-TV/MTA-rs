#!/bin/sh
# MTA 接收端：BLE 广播 + GATT server。手机互传点本机后应打印 READ/WRITE。
# 用法：真实终端里 ./run_receive.sh，Ctrl-C 退出。
set -e
cd "$(dirname "$0")"

BIN=mtapy-rs/target/debug/receive
if [ ! -x "$BIN" ]; then
    echo "二进制不存在，先构建：" >&2
    echo "  cd mtapy-rs && cargo build -p mtapy-ble --bin receive" >&2
    exit 1
fi

echo "如果手机搜不到/点发送报错，先： sudo systemctl restart bluetooth"
echo
exec "$BIN"
