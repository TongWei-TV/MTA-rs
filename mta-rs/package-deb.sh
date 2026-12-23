#!/bin/sh
# 从当前源码树构建 mta-rs 三个平级 .deb（不需要 root，产物写到工作区）：
#   mta-rs-common_0.1.0_amd64.deb  共用资源 + 两个 root helper
#   mta-rs-cli_0.1.0_amd64.deb     CLI 前端（Depends: mta-rs-common）
#   mta-rs-gtk_0.1.0_amd64.deb     GTK4 前端（Depends: mta-rs-common）
set -eu
cd "$(dirname "$0")"
ROOT=$(cd .. && pwd)
if [ -f "$ROOT/.run/gtk-env.sh" ]; then
    . "$ROOT/.run/gtk-env.sh"
fi

# 默认在线拉依赖；本机离线缓存可用时可通过 CARGO_NET_OFFLINE=true 离线构建
cargo build --release --workspace

VERSION=0.1.0
ARCH=amd64
PKGDIR="$ROOT/pkg"
mkdir -p "$PKGDIR"

# 渲染三个二进制包的 control，生成各包精确的 ${shlibs:Depends}。
# dpkg-shlibdeps 要求 ./debian/control 是含 Source 段的源码 control；
# 先装配好二进制到临时库目录，再逐包分析，避免把 GTK 依赖混进 CLI/common。
# 若本机用本地 GTK sysroot 构建，需要把 -l 指向它（仅在本工作区存在时追加）。
SHLIBDEPS_SYSROOT=""
if [ -d "$ROOT/.gtk-sysroot/usr/lib/x86_64-linux-gnu" ]; then
    SHLIBDEPS_SYSROOT="-l$ROOT/.gtk-sysroot/usr/lib/x86_64-linux-gnu"
fi
# 公共部分：运行时资源 + 两个 root helper + systemd / D-Bus / polkit 配置。
COMMON="$PKGDIR/common"
install -d -m755 "$COMMON/DEBIAN" "$COMMON/usr/bin" \
    "$COMMON/usr/share/mta-rs/icons/brands" \
    "$COMMON/lib/systemd/system" \
    "$COMMON/usr/share/dbus-1/system-services" \
    "$COMMON/usr/share/dbus-1/system.d" \
    "$COMMON/usr/share/polkit-1/actions"

install -m755 target/release/mta-rs-bt-helper "$COMMON/usr/bin/"
install -m755 target/release/mta-rs-p2p-helper "$COMMON/usr/bin/"
install -m644 resources/brands.json "$COMMON/usr/share/mta-rs/"
install -m644 resources/icons/tray-*.argb "$COMMON/usr/share/mta-rs/icons/"
install -m644 resources/icons/brands/*.png "$COMMON/usr/share/mta-rs/icons/brands/"

sed "s|@BIN@|/usr/bin/mta-rs-bt-helper|g" \
    crates/mta-rs-bt-helper/data/mta-rs-bt-helper.service \
    > "$COMMON/lib/systemd/system/mta-rs-bt-helper.service"
sed "s|@BIN@|/usr/bin/mta-rs-bt-helper|g" \
    crates/mta-rs-bt-helper/data/io.github.mta_rs.BluetoothReset.service \
    > "$COMMON/usr/share/dbus-1/system-services/io.github.mta_rs.BluetoothReset.service"
install -m644 crates/mta-rs-bt-helper/data/io.github.mta_rs.bluetooth_reset.policy \
    "$COMMON/usr/share/polkit-1/actions/"
install -m644 crates/mta-rs-bt-helper/data/io.github.mta_rs.BluetoothReset.conf \
    "$COMMON/usr/share/dbus-1/system.d/"

sed "s|@BIN@|/usr/bin/mta-rs-p2p-helper|g" \
    crates/mta-rs-p2p-helper/data/mta-rs-p2p-helper.service \
    > "$COMMON/lib/systemd/system/mta-rs-p2p-helper.service"
sed "s|@BIN@|/usr/bin/mta-rs-p2p-helper|g" \
    crates/mta-rs-p2p-helper/data/io.github.mta_rs.P2PHelper.service \
    > "$COMMON/usr/share/dbus-1/system-services/io.github.mta_rs.P2PHelper.service"
# @APP_USER@ 留在 deb 内，由 postinst 按实际安装用户替换（D-Bus 策略只放行该用户）。
cp crates/mta-rs-p2p-helper/data/io.github.mta_rs.P2PHelper.conf \
    "$COMMON/usr/share/dbus-1/system.d/"

chmod 644 "$COMMON"/lib/systemd/system/*.service \
    "$COMMON"/usr/share/dbus-1/system-services/* \
    "$COMMON"/usr/share/dbus-1/system.d/* \
    "$COMMON"/usr/share/polkit-1/actions/*
install -m755 debian-common-postinst "$COMMON/DEBIAN/postinst"
install -m755 debian-common-prerm "$COMMON/DEBIAN/prerm"
install -m755 debian-common-postrm "$COMMON/DEBIAN/postrm"

# CLI 前端。
CLI="$PKGDIR/cli"
install -d -m755 "$CLI/DEBIAN" "$CLI/usr/bin"
install -m755 target/release/mta-rs "$CLI/usr/bin/"
install -m755 debian-cli-postinst "$CLI/DEBIAN/postinst"
install -m755 debian-cli-prerm "$CLI/DEBIAN/prerm"

# GTK4 前端。
GTK="$PKGDIR/gtk"
install -d -m755 "$GTK/DEBIAN" "$GTK/usr/bin" \
    "$GTK/usr/share/applications" \
    "$GTK/usr/share/dbus-1/services" \
    "$GTK/usr/share/icons/hicolor/scalable/apps"
install -m755 target/release/mta-rs-gtk "$GTK/usr/bin/"
install -m644 resources/icons/mta-rs-app-icon.svg \
    "$GTK/usr/share/icons/hicolor/scalable/apps/io.github.mta_rs.MtaRs.svg"
sed "s|@BIN@|/usr/bin/mta-rs-gtk|g" \
    crates/mta-rs-gtk/data/io.github.mta_rs.MtaRs.desktop.in \
    > "$GTK/usr/share/applications/io.github.mta_rs.MtaRs.desktop"
sed "s|@BIN@|/usr/bin/mta-rs-gtk|g" \
    crates/mta-rs-gtk/data/io.github.mta_rs.MtaRs.service.in \
    > "$GTK/usr/share/dbus-1/services/io.github.mta_rs.MtaRs.service"
chmod 644 "$GTK"/usr/share/applications/* "$GTK"/usr/share/dbus-1/services/*
install -m755 debian-common-postrm "$GTK/DEBIAN/postrm"
# GTK 包只刷新图标/桌面缓存，不动 helper 与 setcap
cat > "$GTK/DEBIAN/postinst" <<'EOF'
#!/bin/sh
set -e
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -q -t /usr/share/icons/hicolor 2>/dev/null || true
fi
if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database -q /usr/share/applications 2>/dev/null || true
fi
exit 0
EOF
chmod 755 "$GTK/DEBIAN/postinst"

# 所有二进制已就位，逐包用 dpkg-shlibdeps 生成精确的 ${shlibs:Depends}。
cp debian-control.in debian/control
for pkg in common cli gtk; do
    # shellcheck disable=SC2086
    dpkg-shlibdeps --ignore-missing-info -O \
        $SHLIBDEPS_SYSROOT \
        "$PKGDIR/$pkg"/usr/bin/* > "$PKGDIR/$pkg/DEBIAN/substvars.tmp"
done
rm -f debian/control

ROOT="$ROOT" python3 - <<'PY'
import re, pathlib, os
ctrl = pathlib.Path('debian-control.in').read_text()
stanzas = [s for s in ctrl.split('\n\n') if s.strip()]
root = os.environ.get('ROOT') or os.path.abspath('..')
for pkg in ('common', 'cli', 'gtk'):
    d = pathlib.Path(root) / 'pkg' / pkg / 'DEBIAN'
    sub = {}
    for line in (d / 'substvars.tmp').read_text().splitlines():
        sep = '=' if '=' in line else ':'
        if sep in line:
            k, v = line.split(sep, 1)
            sub[k.strip()] = v.strip()
    sub['shlibs:Depends'] = sub.get('shlibs:Depends', '').rstrip(', ')
    sub['misc:Depends'] = ''
    binary = [s for s in stanzas if s.startswith('Package: mta-rs-' + pkg + '\n')][0]
    rendered = re.sub(r'\$\{([^}]+)\}', lambda m: sub.get(m.group(1), ''), binary).rstrip() + '\n'
    rendered = re.sub(r',\s*,', ',', rendered)
    rendered = rendered.replace(
        'Package: mta-rs-' + pkg + '\n',
        'Package: mta-rs-' + pkg + '\nVersion: 0.1.0\nSection: net\nPriority: optional\n'
        'Maintainer: MTA-rs <mta-rs@local>\n', 1)
    (d / 'control').write_text(rendered)
    (d / 'substvars.tmp').unlink(missing_ok=True)
PY

for pkg in common cli gtk; do
    dpkg-deb --root-owner-group -b "$PKGDIR/$pkg" \
        "$ROOT/mta-rs-${pkg}_${VERSION}_${ARCH}.deb"
    echo "built: $ROOT/mta-rs-${pkg}_${VERSION}_${ARCH}.deb"
done
