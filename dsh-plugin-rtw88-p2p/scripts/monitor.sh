#!/usr/bin/env bash
# monitor.sh — 检测 RTL8822BE 网卡驱动相对基线是否变化
# 纯只读，不改驱动、不装包。基线存在插件数据目录里。
set -uo pipefail
export PATH="/usr/sbin:/usr/bin:/sbin:/bin:${PATH:-}"

SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
PLUGIN_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"

# Pick a writable baseline directory. Prefer the plugin's own data dir when the
# profile is writable; fall back to the plugin directory in the workspace so the
# guard still works under a read-only profile sandbox. RTW88_GUARD_DATA_DIR
# always wins.
default_base="${DSH_PROFILE_DIR:-$HOME/.dsh/profiles/desktop}/plugin-data/rtw88-p2p-guard"
if [[ -n "${RTW88_GUARD_DATA_DIR:-}" ]]; then
    BASE_DIR="$RTW88_GUARD_DATA_DIR"
elif mkdir -p "$default_base" 2>/dev/null && [[ -w "$default_base" ]]; then
    BASE_DIR="$default_base"
else
    BASE_DIR="$PLUGIN_DIR/.guard-data"
fi
BASE_FILE="$BASE_DIR/baseline.json"

if [[ -t 1 ]]; then
    C_R=$'\033[31m' C_G=$'\033[32m' C_Y=$'\033[33m' C_B=$'\033[36m' C_0=$'\033[0m'
else
    C_R='' C_G='' C_Y='' C_B='' C_0=''
fi
ok()   { printf '  %s✓ %s%s\n' "$C_G" "$*" "$C_0"; }
warn() { printf '  %s! %s%s\n' "$C_Y" "$*" "$C_0"; }
bad()  { printf '  %s✗ %s%s\n' "$C_R" "$*" "$C_0"; }
info() { printf '  %s\n' "$*"; }
head1() { printf '\n== %s ==\n' "$*"; }

# ---- 采集当前状态（只读）--------------------------------------------------
running_kernel() { uname -r; }

# 当前正在驱动该网卡的 pci_driver 名（内核版与下游版都叫 rtw_8822be）
pci_driver() {
    local d
    d="$(basename "$(readlink -f /sys/bus/pci/drivers/rtw_8822be 2>/dev/null || echo /none)")"
    [[ "$d" == "rtw_8822be" ]] && echo "rtw_8822be" || echo ""
}

# 真正加载的模块名：内核版 rtw88_* / 下游版 rtw_*，靠 driver/module 链接区分
loaded_module() {
    local m
    m="$(basename "$(readlink -f /sys/bus/pci/drivers/rtw_8822be/module 2>/dev/null || echo /none)")"
    case "$m" in
        rtw_8822be)  echo "downstream" ;;
        rtw88_8822be) echo "kernel" ;;
        *)           echo "none" ;;
    esac
}

lsmod_kind() {
    if grep -q '^rtw_8822be ' /proc/modules 2>/dev/null; then echo downstream
    elif grep -q '^rtw88_8822be ' /proc/modules 2>/dev/null; then echo kernel
    else echo none
    fi
}

p2p_ifcount() {
    /usr/sbin/iw dev 2>/dev/null | grep -c 'type P2P' || true
}

p2p_capable() {
    /usr/sbin/iw list 2>/dev/null | grep -q 'P2P-GO' && echo yes || echo no
}

collect() {
    local kind mod drv k ko
    kind="$(loaded_module)"
    mod="$(lsmod_kind)"
    drv="$(pci_driver)"
    k="$(running_kernel)"
    # 当前内核下是否存在下游模块（升级后通常不存在）
    if [[ -f "/lib/modules/${k}/updates/rtw88/rtw_8822be.ko" ]]; then
        ko=present
    else
        ko=absent
    fi
    printf 'kernel=%s\n' "$k"
    printf 'module_kind=%s\n' "$kind"
    printf 'lsmod_kind=%s\n' "$mod"
    printf 'pci_driver=%s\n' "${drv:-none}"
    printf 'downstream_ko=%s\n' "$ko"
    printf 'p2p_capable=%s\n' "$(p2p_capable)"
    printf 'p2p_vif_count=%s\n' "$(p2p_ifcount)"
    printf 'checked_at=%s\n' "$(date -Iseconds)"
}

# ---- 基线读写 --------------------------------------------------------------
save_baseline() {
    mkdir -p "$BASE_DIR"
    collect > "$BASE_FILE"
    ok "基线已保存：$BASE_FILE"
    cat "$BASE_FILE" | sed 's/^/    /'
}

read_baseline() {
    [[ -f "$BASE_FILE" ]] || return 1
    cat "$BASE_FILE"
}

val() { # val <text> <key>
    printf '%s\n' "$1" | awk -F= -v k="$2" '$1==k{print $2; exit}'
}

# ---- 报告 ------------------------------------------------------------------
print_state() {
    local s="$1"
    head1 "当前驱动状态"
    info "内核           : $(val "$s" kernel)"
    info "驱动类别       : $(val "$s" module_kind)  (kernel=内核版 / downstream=lwfinger 下游版)"
    info "lsmod          : $(val "$s" lsmod_kind)"
    info "PCI 驱动       : $(val "$s" pci_driver)"
    info "下游模块文件   : $(val "$s" downstream_ko)"
    info "P2P 能力(iw)   : $(val "$s" p2p_capable)"
    info "P2P 虚拟接口数 : $(val "$s" p2p_vif_count)"
    info "采集时间       : $(val "$s" checked_at)"
}

print_guidance() {
    local plugin_dir="$1"
    head1 "按方法 A 重装下游驱动"
    info "驱动仍在（或已回到内核驱动）。重装只需重跑安装脚本："
    info ""
    info "  cd <你的工作区>/rtw88-p2p"
    info "  sudo ./install.sh            # 编译 → 签名 → 装模块 → 注册 MOK"
    info ""
    info "  如果 MOK 已注册过（之前装过），脚本会复用密钥，"
    info "  不会再让你重启确认，跑完直接生效。"
    info "  若出现 MOK 注册流程：重启 → Enroll MOK → 输密码 →"
    info "  sudo ./install.sh --activate"
    info ""
    info "验证："
    info "  iw list | grep -E 'P2P|interface modes'   # 期望 P2P-client / P2P-GO"
    info "  lsmod | grep '^rtw_'                      # 期望 rtw_8822be 等四件套"
    info ""
    info "插件脚本位置：$plugin_dir/scripts"
    info "  install.sh  安装   remove.sh  移除   uninstall.sh  完全卸载"
}

do_status() {
    local s
    s="$(collect)"
    print_state "$s"
    if [[ "$(val "$s" p2p_capable)" == "yes" ]]; then
        ok "当前驱动支持 P2P"
    else
        warn "当前驱动不支持 P2P（内核版 rtw88 常见）"
    fi
}

do_detect() {
    local cur base bkind ckind bk ck
    cur="$(collect)"
    print_state "$cur"

    base="$(read_baseline)" || {
        warn "没有基线，无法比较。请先运行：monitor.sh baseline"
        return 0
    }

    head1 "与基线对比"
    bkind="$(val "$base" module_kind)"
    ckind="$(val "$cur" module_kind)"
    bk="$(val "$base" kernel)"
    ck="$(val "$cur" kernel)"

    printf '    基线: 内核=%s 驱动=%s\n' "$bk" "$bkind"
    printf '    当前: 内核=%s 驱动=%s\n' "$ck" "$ckind"

    if [[ "$bk" != "$ck" ]]; then
        bad "内核版本发生变化：${bk} → ${ck}"
    fi

    if [[ "$bkind" == "$ckind" && "$bk" == "$ck" ]]; then
        ok "驱动与基线一致，未发生变化"
        if [[ "$ckind" == "downstream" ]]; then
            ok "下游驱动仍在，P2P 可用"
        fi
        return 0
    fi

    if [[ "$bkind" == "downstream" && "$ckind" == "kernel" ]]; then
        bad "检测到驱动回退：下游 lwfinger 驱动 → 内核自带 rtw88"
        warn "典型原因：系统升级换了内核，旧内核的 rtw_*.ko 无法在新内核加载。"
        print_guidance "$PLUGIN_DIR"
        return 0
    fi

    if [[ "$ckind" == "downstream" && "$bkind" == "kernel" ]]; then
        ok "驱动从内核版变成了下游版（P2P 已启用）"
        return 0
    fi

    warn "驱动状态与基线不同（$bkind → $ckind），请人工确认。"
    print_guidance "$PLUGIN_DIR"
}

usage() {
    cat <<'EOF'
用法: monitor.sh <baseline|detect|status>

  baseline  把当前驱动状态存为基线（安装插件后先跑一次）
  detect    与基线比较，若回退到内核驱动则打印方法 A 重装步骤
  status    只打印当前状态
EOF
}

case "${1:-}" in
    baseline) save_baseline ;;
    detect)   do_detect ;;
    status)   do_status ;;
    -h|--help|"") usage ;;
    *) echo "未知参数: $1" >&2; usage; exit 1 ;;
esac
