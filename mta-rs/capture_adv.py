#!/usr/bin/env python3
"""订阅 BlueZ ObjectManager 信号，抓取未经项目过滤的原始 LE 广播。"""
import sys
import time
import dbus
import dbus.mainloop.glib
from gi.repository import GLib

dbus.mainloop.glib.DBusGMainLoop(set_as_default=True)

bus = dbus.SystemBus()
DURATION = int(sys.argv[1]) if len(sys.argv) > 1 else 30
TARGET_HINT = ""  # 空=打印全部

seen = {}


def hexof(d):
    try:
        return bytes(d).hex()
    except Exception:
        return str(d)


def describe(path, props):
    """提取设备关键字段并打印。"""
    iface = props.get("org.bluez.Device1")
    if not iface:
        return
    addr = str(iface.get("Address", "?"))
    name = str(iface.get("Name", ""))
    rssi = iface.get("RSSI", None)
    uuids = iface.get("UUIDs", [])
    svcdata = iface.get("ServiceData", {})
    mfg = iface.get("ManufacturerData", {})

    # 只关心有 ServiceData 或名字含关键字的设备（减少噪声，但红米一定在）
    line = f"[ADV] {addr} rssi={rssi} name={name!r} uuids={list(uuids)}"
    if svcdata:
        sd = {}
        for k, v in svcdata.items():
            sd[str(k)] = hexof(v)
        line += f" svcdata={sd}"
    if mfg:
        mg = {}
        for k, v in mfg.items():
            mg[str(k)] = hexof(v)
        line += f" mfg={mg}"
    print(line, flush=True)


def on_interfaces_added(path, interfaces):
    # path 形如 /org/bluez/hci0/dev_XX_XX...
    describe(str(path), interfaces)


def on_properties_changed(iface, changed, invalidated, path):
    if iface != "org.bluez.Device1":
        return
    # 只打印值得看的更新（ServiceData/Name/UUIDs/RSSI）
    keys = set(changed.keys())
    if keys & {"ServiceData", "UUIDs", "Name", "ManufacturerData"}:
        props = {"org.bluez.Device1": changed}
        describe(str(path), props)


def main():
    # 订阅 root ObjectManager 信号
    bus.add_signal_receiver(
        on_interfaces_added,
        signal_name="InterfacesAdded",
        dbus_interface="org.freedesktop.DBus.ObjectManager",
        bus_name="org.bluez",
        path="/",
    )
    bus.add_signal_receiver(
        on_properties_changed,
        signal_name="PropertiesChanged",
        dbus_interface="org.freedesktop.DBus.Properties",
        bus_name="org.bluez",
        path_keyword="path",
    )

    # 先打印当前已知设备
    print("=== 当前已知设备 ===", flush=True)
    obj = bus.get_object("org.bluez", "/")
    om = dbus.Interface(obj, "org.freedesktop.DBus.ObjectManager")
    try:
        managed = om.GetManagedObjects()
        for path, ifaces in managed.items():
            describe(str(path), ifaces)
    except Exception as e:
        print(f"GetManagedObjects err: {e}", flush=True)

    # 触发 LE 扫描
    print("=== 开启 LE 扫描 ===", flush=True)
    adapter = bus.get_object("org.bluez", "/org/bluez/hci0")
    adapter_props = dbus.Interface(adapter, "org.freedesktop.DBus.Properties")
    adapter_props.Set("org.bluez.Adapter1", "Powered", dbus.Boolean(True))
    try:
        adapter_iface = dbus.Interface(adapter, "org.bluez.Adapter1")
        adapter_iface.StartDiscovery()
        print("StartDiscovery 已调用", flush=True)
    except Exception as e:
        print(f"StartDiscovery err: {e}", flush=True)

    print(f"=== 采集 {DURATION} 秒 ===", flush=True)

    def stop():
        print("=== 采集结束 ===", flush=True)
        GLib.source_remove(timeout_id)
        loop.quit()
        return False

    timeout_id = GLib.timeout_add_seconds(DURATION, stop)
    loop = GLib.MainLoop()
    loop.run()


if __name__ == "__main__":
    main()
