#!/usr/bin/env bash
# uninstall.sh — 完全卸载：移除驱动 + 删除基线数据 + 提示卸载 DSH 插件
set -euo pipefail
export PATH="/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin:${PATH:-}"

SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
BASE_DIR="${RTW88_GUARD_DATA_DIR:-${DSH_PROFILE_DIR:-$HOME/.dsh/profiles/desktop}/plugin-data/rtw88-p2p-guard}"

if [[ -t 1 ]]; then
    C_R=$'\033[31m' C_G=$'\033[32m' C_Y=$'\033[33m' C_B=$'\033[36m' C_0=$'\033[0m'
else
    C_R='' C_G='' C_Y='' C_B='' C_0=''
fi
info() { printf '  %s\n' "$*"; }
ok()   { printf '  %s✓ %s%s\n' "$C_G" "$*" "$C_0"; }
warn() { printf '  %s! %s%s\n' "$C_Y" "$*" "$C_0"; }

printf '\n== 1/3 移除下游驱动 ==\n'
RB=""
for cand in \
    "${RTW88_DRIVER_DIR:-}" \
    "$HOME/DSH-Tauri/MTA-LINUX/rtw88-p2p/rollback.sh" \
    "$PWD/rtw88-p2p/rollback.sh"; do
    [[ -n "$cand" && -f "$cand" ]] && { RB="$cand"; break; }
done
if [[ -n "$RB" ]]; then
    if ((EUID == 0)); then bash "$RB"; else warn "需要 root：sudo $RB"; fi
else
    warn "没找到 rollback.sh，跳过（设置 RTW88_DRIVER_DIR 指定）。"
fi

printf '\n== 2/3 删除基线数据 ==\n'
case "$BASE_DIR" in
    */plugin-data/rtw88-p2p-guard) rm -rf "$BASE_DIR"; ok "已删除 $BASE_DIR" ;;
    *) warn "拒绝删除异常路径：$BASE_DIR" ;;
esac

printf '\n== 3/3 卸载 DSH 插件 ==\n'
info "请让 DSH 助手执行 plugin_manager remove_bundle（target 为本插件包）。"
info "或到 插件 页面手动移除 @local/rtw88-p2p-guard。"

ok "完成"
