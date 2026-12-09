#!/bin/sh
# 本工作区的构建环境：本地 rustup/cargo + 无 root 的 GTK sysroot + dbus .pc。
# 用法：. .run/gtk-env.sh
SELF=${BASH_SOURCE:-$0}
ROOT=$(cd "$(dirname "$SELF")/.." && pwd)

export CARGO_HOME="$ROOT/.cargo"
export RUSTUP_HOME="$ROOT/.rustup"
export PATH="$CARGO_HOME/bin:$PATH"

SYS="$ROOT/.gtk-sysroot"
if [ -d "$SYS/usr" ]; then
    export PKG_CONFIG_PATH="$SYS/usr/lib/x86_64-linux-gnu/pkgconfig:$SYS/usr/share/pkgconfig:$ROOT/.pkgconfig:${PKG_CONFIG_PATH:-}"
    case " ${RUSTFLAGS:-} " in
        *" -L $SYS/usr/lib/x86_64-linux-gnu "*) ;;
        *) export RUSTFLAGS="${RUSTFLAGS:+$RUSTFLAGS }-L $SYS/usr/lib/x86_64-linux-gnu" ;;
    esac
else
    export PKG_CONFIG_PATH="$ROOT/.pkgconfig:${PKG_CONFIG_PATH:-}"
fi
