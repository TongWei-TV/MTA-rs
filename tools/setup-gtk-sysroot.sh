#!/bin/sh
# 无 root 构建 GTK4/Adwaita：把 -dev 包解到工作区 sysroot，.pc 前缀改写，.so 软链到系统运行库。
set -eu
cd "$(dirname "$0")/.."

ROOT=$PWD
SYS=$ROOT/.gtk-sysroot
DEBS=$ROOT/.gtk-debs
mkdir -p "$DEBS" "$SYS"

if [ ! -f "$DEBS/list.txt" ]; then
    echo ">> 解析依赖（仅 amd64）"
    LC_ALL=C apt-cache depends --recurse --no-recommends --no-suggests \
        --no-conflicts --no-breaks --no-replaces --no-enhances \
        libgtk-4-dev libadwaita-1-dev 2>/dev/null |
        sed -n 's/^[ |]*Depends: //p' |
        sed 's/^<\(.*\)>$/\1/' |
        sed 's/:i386$//' |
        grep -v '<' |
        sort -u > "$DEBS/list.txt"
fi

echo ">> 下载缺失包"
cd "$DEBS"
while read -r p; do
    [ -n "$p" ] || continue
    if LC_ALL=C dpkg -s "$p" >/dev/null 2>&1; then
        continue
    fi
    ls "${p}"_*.deb >/dev/null 2>&1 && continue
    apt-get download "$p" >/dev/null 2>&1 || echo "跳过 $p"
done < list.txt
cd "$ROOT"

echo ">> 解包（amd64/all）"
for d in "$DEBS"/*_amd64.deb "$DEBS"/*_all.deb; do
    [ -e "$d" ] || continue
    dpkg-deb -x "$d" "$SYS"
done

echo ">> 改写 .pc 前缀"
find "$SYS" -name '*.pc' | while read -r pc; do
    sed -i "s|^prefix=/usr$|prefix=$SYS/usr|; s|^exec_prefix=/usr$|exec_prefix=$SYS/usr|; s|^libdir=/usr|libdir=$SYS/usr|; s|^includedir=/usr|includedir=$SYS/usr|" "$pc"
done

echo ">> 修复 .so 软链指向系统运行库"
find "$SYS" -name '*.so' -type l | while read -r l; do
    if [ ! -e "$l" ]; then
        t=$(readlink "$l")
        base=$(basename "$t")
        for libdir in /usr/lib/x86_64-linux-gnu /lib/x86_64-linux-gnu /usr/lib; do
            if [ -e "$libdir/$base" ]; then
                ln -sfn "$libdir/$base" "$l"
                break
            fi
        done
    fi
done

PC=$SYS/usr/lib/x86_64-linux-gnu/pkgconfig:$SYS/usr/share/pkgconfig:/usr/lib/x86_64-linux-gnu/pkgconfig
echo "export PKG_CONFIG_PATH=$PC"
echo "export RUSTFLAGS=\"-L $SYS/usr/lib/x86_64-linux-gnu\""
echo ">> 完成：$SYS"
