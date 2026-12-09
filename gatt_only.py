"""只注册 GATT server，不碰广播（供广播已就绪时补 GATT 用）。"""
import sys, threading
import importlib.util
import dbus
from gi.repository import GLib

spec = importlib.util.spec_from_file_location("rx", "./mta_receive.py")
m = importlib.util.module_from_spec(spec)
spec.loader.exec_module(m)

bus = dbus.SystemBus()
app = m.Application(bus)
mgr = dbus.Interface(bus.get_object("org.bluez", "/org/bluez/hci0"), "org.bluez.GattManager1")
loop = GLib.MainLoop()

threading.Thread(target=m.pipeline_loop, daemon=True).start()

def ok(*a):
    print("[GATT] RegisterApplication OK —— 只注册 GATT，广播保持原样", flush=True)
    print("[GATT] 现在在手机上点 MTA-Debian 发送文件", flush=True)

def fail(e):
    print("[GATT] 注册失败:", e, flush=True)
    loop.quit()

mgr.RegisterApplication(app.get_path(), {}, reply_handler=ok, error_handler=fail)
try:
    loop.run()
except KeyboardInterrupt:
    pass
finally:
    print("[EXIT] GATT server 退出", flush=True)
