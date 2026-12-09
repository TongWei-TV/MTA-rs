#!/usr/bin/env bash
# remove.sh — 临时移除驱动（回到内核 rtw88），但保留 DSH 插件与基线
# 对应之前写的 rtw88-p2p/rollback.sh，这里给一个插件侧的便捷入口。
set -euo pipefail
export PATH="/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin:${PATH:-}"

SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
PLUGIN_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"

if [[ -t 1 ]]; then
    C_R=$'\033[31m' C_G=$'\033[32m' C_Y=$'\033[33m' C_B=$'\033[36m' C_0=$'\033[0m'
else
    C_R='' C_G='' C_Y='' C_B='' C_0=''
fi
info() { printf '  %s\n' "$*"; }
ok()   { printf '  %s✓ %s%s\n' "$C_G" "$*" "$C_0"; }
warn() { printf '  %s! %s%s\n' "$C_Y" "$*" "$C_0"; }
die()  { printf '%s[错误] %s%s\n' "$C_R" "$*" "$C_0" >&2; exit 1; }

printf '\n== 移除下游驱动（保留插件与基线）==\n'

# 找 rtw88-p2p/rollback.sh
RB=""
for cand in \
    "${RTW88_DRIVER_DIR:-}" \
    "$HOME/DSH-Tauri/MTA-LINUX/rtw88-p2p/rollback.sh" \
    "$PWD/rtw88-p2p/rollback.sh"; do
    [[ -n "$cand" && -f "$cand" ]] && { RB="$cand"; break; }
done
if [[ -z "$RB" ]]; then
    die "没找到 rtw88-p2p/rollback.sh，请设置 RTW88_DRIVER_DIR 指向 rtw88-p2p 目录。"
fi

info "调用：$RB"
if ((EUID == 0)); then
    bash "$RB"
else
    warn "需要 root。请手动运行：sudo $RB"
fi

ok "驱动已回退；插件与基线保留，随时可重新检测/重装。"
info "重新安装：bash $SCRIPT_DIR/install.sh 或 让助手调用 rtw88_p2p_guard(detect)"
