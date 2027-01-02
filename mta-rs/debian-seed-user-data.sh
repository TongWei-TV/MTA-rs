#!/bin/sh
# GTK postinst 用：把品牌图标映射与 PNG 补齐到目标用户的图标资源根，
# 只补缺失文件，不覆盖用户改动；common 包不调用本脚本，不创建用户根。
set -eu

APP_USER="${SUDO_USER:-$(id -un)}"
APP_HOME=$(getent passwd "$APP_USER" | cut -d: -f6)
[ -n "$APP_HOME" ] || exit 0
APP_GROUP=$(id -gn "$APP_USER")
APP_UID=$(id -u "$APP_USER")

# 用户图标根优先级与运行时 resources::data_dir() 一致：
# 1) MTA_RS_SEED_DATA_DIR（postinst 环境显式指定）
# 2) 目标用户会话的 XDG_DATA_HOME（systemd user manager 优先，其次用户 shell 环境）
# 3) $APP_HOME/.local/share
SEED_ROOT=""
if [ -n "${MTA_RS_SEED_DATA_DIR:-}" ]; then
    case "$MTA_RS_SEED_DATA_DIR" in
        /*)
            if [ "${MTA_RS_SEED_DATA_DIR##*/}" = "mta-rs" ]; then
                SEED_ROOT=$MTA_RS_SEED_DATA_DIR
            else
                SEED_ROOT="$MTA_RS_SEED_DATA_DIR/mta-rs"
            fi
            ;;
    esac
fi
if [ -z "$SEED_ROOT" ]; then
    XDG=""
    if command -v systemctl >/dev/null 2>&1; then
        ENV_OUT=$(systemctl --machine="$APP_USER@.host" --user show-environment 2>/dev/null || true)
        while IFS= read -r line; do
            case "$line" in
                XDG_DATA_HOME=*) XDG=${line#XDG_DATA_HOME=} ;;
            esac
        done <<EOF
$ENV_OUT
EOF
    fi
    if [ -z "$XDG" ] && command -v sudo >/dev/null 2>&1; then
        XDG=$(sudo -u "$APP_USER" sh -c 'printf %s "${XDG_DATA_HOME:-}"' 2>/dev/null || true)
    fi
    case "$XDG" in
        /*) SEED_ROOT="$XDG/mta-rs" ;;
        *) SEED_ROOT="$APP_HOME/.local/share/mta-rs" ;;
    esac
fi

ensure_dir() {
    dir=$1
    if [ -d "$dir" ]; then
        if [ "$(stat -c %u "$dir")" != "$APP_UID" ]; then
            echo "warning: $dir 不属于 $APP_USER，跳过资源补齐" >&2
            return 1
        fi
    else
        install -d -o "$APP_USER" -g "$APP_GROUP" -m 755 "$dir"
    fi
}

copy_missing() {
    src=$1
    dst=$2
    [ -e "$dst" ] && return 0
    install -o "$APP_USER" -g "$APP_GROUP" -m 644 "$src" "$dst"
}

SYS_ROOT=/usr/share/mta-rs
ensure_dir "$SEED_ROOT" || exit 0
ensure_dir "$SEED_ROOT/icons" || exit 0
ensure_dir "$SEED_ROOT/icons/brands" || exit 0
copy_missing "$SYS_ROOT/icons/brands/icon-map.json" \
    "$SEED_ROOT/icons/brands/icon-map.json"
for f in "$SYS_ROOT"/icons/brands/device_*.png; do
    [ -e "$f" ] && copy_missing "$f" "$SEED_ROOT/icons/brands/${f##*/}"
done
for f in "$SYS_ROOT"/icons/tray-*.argb; do
    [ -e "$f" ] && copy_missing "$f" "$SEED_ROOT/icons/${f##*/}"
done
exit 0
