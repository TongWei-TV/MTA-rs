#!/usr/bin/env bash
# install.sh — 安装本插件 + 保存驱动基线 + 安装下游驱动
# 插件部分通过 DSH 的 plugin_manager 完成；这里负责脚本侧的驱动与基线。
set -euo pipefail
export PATH="/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin:${PATH:-}"

SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
PLUGIN_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
BASE_DIR="${RTW88_GUARD_DATA_DIR:-${DSH_PROFILE_DIR:-$HOME/.dsh/profiles/desktop}/plugin-data/rtw88-p2p-guard}"

if [[ -t 1 ]]; then
    C_R=$'\033[31m' C_G=$'\033[32m' C_Y=$'\033[33m' C_B=$'\033[36m' C_0=$'\033[0m'
else
    C_R='' C_G='' C_Y='' C_B='' C_0=''
fi
info() { printf '  %s\n' "$*"; }
ok()   { printf '  %s✓ %s%s\n' "$C_G" "$*" "$C_0"; }
warn() { printf '  %s! %s%s\n' "$C_Y" "$*" "$C_0"; }
die()  { printf '%s[错误] %s%s\n' "$C_R" "$*" "$C_0" >&2; exit 1; }

head1() { printf '\n== %s ==\n' "$*"; }

head1 "1/3 安装 DSH 插件"
info "插件目录：$PLUGIN_DIR"
info "请让 DSH 助手执行 plugin_manager install_bundle，target 为上面的目录。"
info "（本脚本不直接改 profile；插件安装由 DSH 管理。）"

head1 "2/3 保存驱动基线"
mkdir -p "$BASE_DIR"
bash "$SCRIPT_DIR/monitor.sh" baseline

head1 "3/3 安装下游驱动（方法 A）"
# 找到工作区里的 rtw88-p2p/install.sh
DRIVER_INSTALL=""
for cand in \
    "${RTW88_DRIVER_DIR:-}" \
    "$HOME/DSH-Tauri/MTA-LINUX/rtw88-p2p/install.sh" \
    "$OLDPWD/rtw88-p2p/install.sh" \
    "$PWD/rtw88-p2p/install.sh"; do
    [[ -n "$cand" && -f "$cand" ]] && { DRIVER_INSTALL="$cand"; break; }
done
if [[ -n "$DRIVER_INSTALL" ]]; then
    info "找到驱动安装脚本：$DRIVER_INSTALL"
    info "运行：sudo $DRIVER_INSTALL"
    if ((EUID == 0)); then
        bash "$DRIVER_INSTALL"
    else
        warn "需要 root。请手动运行：sudo $DRIVER_INSTALL"
    fi
else
    warn "没找到 rtw88-p2p/install.sh，请设置 RTW88_DRIVER_DIR 后重试。"
    info "驱动源码与脚本在之前的 rtw88-p2p/ 目录。"
fi

head1 "完成"
ok "插件安装请求已发出，基线已保存。"
info "以后检测：让 DSH 助手调用 rtw88_p2p_guard(detect)，或跑 monitor.sh detect"
