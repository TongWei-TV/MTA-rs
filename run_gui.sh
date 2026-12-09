#!/bin/sh
# 开发模式启动 GTK 前端（通知 + 托盘）。真实终端里运行。
# 用法：./run_gui.sh [--hidden]
#
# 广播格式 A/B 测试：MTA_ADV_PROFILE=<profile> ./run_gui.sh
#   default/derived (默认, MAC 派生独立 UUID)   meizu17   meizu12
#   xiaomi5(catshare)   redmi(redmi11)   generic
# 例：MTA_ADV_PROFILE=meizu17 ./run_gui.sh
set -eu
cd "$(dirname "$0")"
. .run/gtk-env.sh
BIN=mtapy-rs/target/debug/mta-linux
if [ ! -x "$BIN" ]; then
    (cd mtapy-rs && cargo build -p mtapy-gtk)
fi
if [ -n "${MTA_ADV_PROFILE:-}" ]; then
    echo "MTA_ADV_PROFILE=$MTA_ADV_PROFILE (广播格式 A/B 测试)"
fi
exec "$BIN" "$@"
