#!/usr/bin/env python3
"""
MTA（互传联盟）接收方 —— Linux / Debian，纯 D-Bus 实现
================================================================

结构：一个进程里同时持有
  * GATT application（org.bluez.GattManager1.RegisterApplication）
  * LE 广播（org.bluez.LEAdvertisingManager1.RegisterAdvertisement），
    并同时使用 ServiceData 与 ScanResponseServiceData

为什么必须同一个客户端：
  实测本机 BlueZ 5.82：bluetoothctl 子进程注册广播与另一进程注册 GATT 互斥，
  广播会永远起不来（ActiveInstances 恒为 0）。同一 D-Bus 客户端注册则稳定。

为什么需要 ScanResponseServiceData：
  本机适配器 HCI 4.2，主广播与扫描响应各 31 字节上限；
  MTA 广播数据共 62 字节，必须拆两包下发。
  该属性需要 bluetoothd 启用实验特性：
      /etc/bluetooth/main.conf  ->  [General] Experimental = true
      sudo systemctl restart bluetooth

链路：
  BLE 广播 + GATT server
    -> 手机读 CHAR_STATUS、写 CHAR_P2P(P2pInfo)
    -> 自动连手机 P2P 热点
    -> WSS（纯应答）-> HTTPS 下载 ZIP -> 解压落盘

用法：python3 mta_receive.py        （Ctrl-C 退出）
文件保存到脚本同级 received_files/
"""

import asyncio
import io
import json
import os
import re
import ssl
import subprocess
import sys
import threading
import time
import urllib.request
import zipfile

import dbus
import dbus.exceptions
import dbus.mainloop.glib
import dbus.service
from gi.repository import GLib

# ==================== 常量 ====================
ADV_SERVICE_UUID = "00003331-0000-1000-8000-008123456789"
SERVICE_UUID = "00009955-0000-1000-8000-00805f9b34fb"
CHAR_STATUS_UUID = "00009954-0000-1000-8000-00805f9b34fb"
CHAR_P2P_UUID = "00009953-0000-1000-8000-00805f9b34fb"

# 两段 service data 的 UUID（真机实测：不同厂商分别用 132 / 332）
SD_MAIN_UUID = "00000132-0000-1000-8000-00805f9b34fb"
SD_SCAN_UUID = "00000100-0000-1000-8000-00805f9b34fb"

BLUEZ = "org.bluez"
ADAPTER_PATH = "/org/bluez/hci0"
APP_PATH = "/org/mta"
ADV_PATH = "/org/mta/advertisement0"
DEVICE_NAME = "MTA-Debian"

HERE = os.path.dirname(os.path.abspath(__file__))
OUT_DIR = os.path.join(HERE, "received_files")

DBUS_PROP_IFACE = "org.freedesktop.DBus.Properties"
DBUS_OM_IFACE = "org.freedesktop.DBus.ObjectManager"
GATT_MANAGER_IFACE = "org.bluez.GattManager1"
ADV_MANAGER_IFACE = "org.bluez.LEAdvertisingManager1"
GATT_SERVICE_IFACE = "org.bluez.GattService1"
GATT_CHRC_IFACE = "org.bluez.GattCharacteristic1"
LE_ADV_IFACE = "org.bluez.LEAdvertisement1"

PROTOCOL_VERSION = 1
THREAD_LIMIT = 5
STATUS_OK = 1

dbus.mainloop.glib.DBusGMainLoop(set_as_default=True)
bus = dbus.SystemBus()

LOCAL_MAC = "00:00:00:00:00:00"
T0 = time.time()

_pending = {"info": None}
_pending_lock = threading.Lock()


def log(*a):
    print(f"[{time.time() - T0:7.2f}]", *a, flush=True)


class InvalidArgsException(dbus.exceptions.DBusException):
    _dbus_error_name = "org.freedesktop.DBus.Error.InvalidArgs"


class NotSupportedException(dbus.exceptions.DBusException):
    _dbus_error_name = "org.bluez.Error.NotSupported"


# ==================== GATT ====================
class Characteristic(dbus.service.Object):
    def __init__(self, bus, index, uuid, flags, service):
        self.path = service.path + "/char" + str(index)
        self.bus = bus
        self.uuid = uuid
        self.service = service
        self.flags = flags
        dbus.service.Object.__init__(self, bus, self.path)

    def get_path(self):
        return dbus.ObjectPath(self.path)

    def get_properties(self):
        return {
            GATT_CHRC_IFACE: {
                "Service": self.service.get_path(),
                "UUID": self.uuid,
                "Flags": dbus.Array(self.flags, signature="s"),
                "Descriptors": dbus.Array([], signature="o"),
            }
        }

    @dbus.service.method(DBUS_PROP_IFACE, in_signature="s", out_signature="a{sv}")
    def GetAll(self, interface):
        if interface != GATT_CHRC_IFACE:
            raise InvalidArgsException()
        return self.get_properties()[GATT_CHRC_IFACE]

    @dbus.service.method(GATT_CHRC_IFACE, in_signature="a{sv}", out_signature="ay")
    def ReadValue(self, options):
        raise NotSupportedException()

    @dbus.service.method(GATT_CHRC_IFACE, in_signature="aya{sv}", out_signature="")
    def WriteValue(self, value, options):
        raise NotSupportedException()

    @dbus.service.method(GATT_CHRC_IFACE, in_signature="", out_signature="")
    def StartNotify(self):
        pass

    @dbus.service.method(GATT_CHRC_IFACE, in_signature="", out_signature="")
    def StopNotify(self):
        pass

    @dbus.service.signal(DBUS_PROP_IFACE, signature="sa{sv}as")
    def PropertiesChanged(self, interface, changed, invalidated):
        pass


class StatusCharacteristic(Characteristic):
    """CHAR_STATUS：手机读取，返回 DeviceInfo（不加密模式，无 key 字段）"""

    def __init__(self, bus, index, service):
        super().__init__(bus, index, CHAR_STATUS_UUID, ["read"], service)

    @dbus.service.method(GATT_CHRC_IFACE, in_signature="a{sv}", out_signature="ay")
    def ReadValue(self, options):
        payload = json.dumps({"state": 0, "mac": LOCAL_MAC},
                             separators=(",", ":")).encode()
        log("[BLE] READ  CHAR_STATUS ->", payload.decode())
        return dbus.ByteArray(payload)


class P2pCharacteristic(Characteristic):
    """CHAR_P2P：手机写入 P2pInfo"""

    def __init__(self, bus, index, service):
        super().__init__(bus, index, CHAR_P2P_UUID,
                         ["write", "write-without-response"], service)

    @dbus.service.method(GATT_CHRC_IFACE, in_signature="aya{sv}", out_signature="")
    def WriteValue(self, value, options):
        raw = bytes(value)
        log("[BLE] WRITE CHAR_P2P <-", repr(raw))
        idx = raw.find(b"{")
        text = (raw[idx:].decode("utf-8", "replace") if idx >= 0
                else raw.decode("utf-8", "replace"))
        try:
            info = json.loads(text)
        except Exception as e:
            log("[BLE] P2pInfo 解析失败:", e, "原文=", repr(text))
            return
        log("[BLE] 手机下发连接信息：")
        for k in ("ssid", "psk", "mac", "port", "freq", "id", "key"):
            if k in info:
                shown = "*" * len(str(info[k])) if k == "psk" else info[k]
                log(f"         {k:4} = {shown}")
        with _pending_lock:
            _pending["info"] = info
        log("[BLE] 已交给后续管线（连热点 + WSS）")


class Service(dbus.service.Object):
    PATH_BASE = APP_PATH + "/service"

    def __init__(self, bus, index, uuid, primary):
        self.path = self.PATH_BASE + str(index)
        self.bus = bus
        self.uuid = uuid
        self.primary = primary
        self.characteristics = []
        dbus.service.Object.__init__(self, bus, self.path)

    def get_path(self):
        return dbus.ObjectPath(self.path)

    def get_properties(self):
        return {
            GATT_SERVICE_IFACE: {
                "UUID": self.uuid,
                "Primary": dbus.Boolean(self.primary),
                "Characteristics": dbus.Array(
                    [c.get_path() for c in self.characteristics], signature="o"),
            }
        }

    @dbus.service.method(DBUS_PROP_IFACE, in_signature="s", out_signature="a{sv}")
    def GetAll(self, interface):
        if interface != GATT_SERVICE_IFACE:
            raise InvalidArgsException()
        return self.get_properties()[GATT_SERVICE_IFACE]

    def add_characteristic(self, c):
        self.characteristics.append(c)


class Application(dbus.service.Object):
    def __init__(self, bus):
        self.path = APP_PATH
        self.services = []
        dbus.service.Object.__init__(self, bus, self.path)
        svc = Service(bus, 0, SERVICE_UUID, True)
        svc.add_characteristic(StatusCharacteristic(bus, 0, svc))
        svc.add_characteristic(P2pCharacteristic(bus, 1, svc))
        self.services.append(svc)

    def get_path(self):
        return dbus.ObjectPath(self.path)

    @dbus.service.method(DBUS_OM_IFACE, out_signature="a{oa{sa{sv}}}")
    def GetManagedObjects(self):
        response = {}
        for svc in self.services:
            response[svc.get_path()] = svc.get_properties()
            for ch in svc.characteristics:
                response[ch.get_path()] = ch.get_properties()
        return response


# ==================== 广播（bluetoothctl，含扫描响应） ====================
class Advertiser:
    """用 bluetoothctl 下发 62 字节广播：主广播 + 扫描响应。

    为什么用 bluetoothctl 而不是 D-Bus：
      本机 BlueZ 5.82 虽接受 ScanResponseServiceData 属性（返回 OK），
      但实测并未把扫描响应真正下发 —— 手机因此搜不到本机。
      bluetoothctl 的 `sr-service` 是唯一能真正发出扫描响应的途径
      （已验证：手机可见 "童炜的魅族MTA-Debian"）。

    注意：整段命令必须一次性写入 stdin（pipe 行为）；
    逐条 write + sleep 的方式实测不生效。
    另外不要轮询 ActiveInstances 反复重启 —— 重启动作本身会打断广播。
    """

    # 主广播：00000132 = 6 字节设备标识
    MAIN = ("service 00000132-0000-1000-8000-00805f9b34fb "
            "0x31 0x33 0x37 0x38 0x39 0x38")
    # 扫描响应：00000100 = 10B 前缀 + 16B 名称 + 1B 标志 = 27B
    # 27B = 10B 前缀(ASCII hex) + 15B 名称(UTF-8,右补0) + 2B 标志(00 01)
    SCAN = ("sr-service 00000100-0000-1000-8000-00805f9b34fb "
            "0x32 0x65 0x63 0x37 0x35 0x37 0x63 0x34 0x65 0x64 0x4d 0x54 0x41 0x2d 0x44 0x65 0x62 0x69 0x61 0x6e 0x00 0x00 0x00 0x00 0x00 0x00 0x01")

    def __init__(self):
        self.proc = None
        self._stop = threading.Event()
        self._lock = threading.Lock()

    def _script(self):
        return "\n".join([
            "power on",
            "discoverable on",
            "menu advertise",
            "clear",
            self.MAIN,
            self.SCAN,
            f"uuids {ADV_SERVICE_UUID}",
            f"name {DEVICE_NAME}",
            "discoverable on",
            "back",
            "advertise on",
        ]) + "\n"

    def _spawn(self):
        """用 shell 重定向启动 bluetoothctl。

        实测：Popen(stdin=PIPE) + write 的方式 bluetoothctl 会立即退出、
        命令不生效（ActiveInstances 恒为 0）；
        而 `bluetoothctl < scriptfile &` 能正常执行并保持广播。
        """
        with self._lock:
            if self.proc and self.proc.poll() is None:
                try:
                    self.proc.kill()
                    self.proc.wait(timeout=2)
                except Exception:
                    pass
            try:
                script_path = os.path.join(HERE, ".mta_adv_script")
                with open(script_path, "w") as f:
                    f.write(self._script())
                # 关键：bluetoothctl 读到 EOF 就会退出，而它一退出
                # BlueZ 立即注销该客户端持有的广播（ActiveInstances 归 0）。
                # 所以用 `(cat script; sleep N) | bluetoothctl` 让 stdin 保持打开，
                # 进程才能常驻、广播才能持续。
                self.proc = subprocess.Popen(
                    ["bash", "-c",
                     f"(cat {script_path}; sleep 86400) | bluetoothctl"],
                    stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                    start_new_session=True)
                log(f"[ADV] 广播已下发（stdin 保活）pid={self.proc.pid}")
            except Exception as e:
                log("[ADV] 启动失败:", e)

    def _watch(self):
        """守护广播：进程退出 或 实例数归零 时重新下发。

        注意 ActiveInstances 只在「确认已归零」时才触发重发，
        且重发后要等待一会儿再复查，避免刚下发就误判。
        """
        zero_strikes = 0
        while not self._stop.wait(4.0):
            if self.proc is None or self.proc.poll() is not None:
                log("[ADV] bluetoothctl 进程已退出，重新下发")
                self._spawn()
                zero_strikes = 0
                time.sleep(3)
                continue

            n = self.active_instances()
            if n == 0:
                zero_strikes += 1
                log(f"[ADV] 实例数为 0（连续 {zero_strikes} 次）")
                if zero_strikes >= 2:
                    log("[ADV] 广播未生效，重新下发")
                    self._spawn()
                    zero_strikes = 0
                    time.sleep(4)
            else:
                zero_strikes = 0

    def start(self):
        self._spawn()
        threading.Thread(target=self._watch, daemon=True).start()

    @staticmethod
    def active_instances():
        try:
            out = subprocess.run(
                ["gdbus", "call", "--system", "--dest", "org.bluez",
                 "--object-path", ADAPTER_PATH,
                 "--method", "org.freedesktop.DBus.Properties.Get",
                 "org.bluez.LEAdvertisingManager1", "ActiveInstances"],
                capture_output=True, text=True, timeout=5).stdout
            m = re.search(r"0x([0-9a-fA-F]+)", out)
            if m:
                return int(m.group(1), 16)
        except Exception:
            pass
        return -1

    def stop(self):
        """退出时显式 advertise off，让 BlueZ 释放广播实例。

        注意：实例属于 bluetoothd，仅杀子进程不会释放计数；
        计数泄漏会让后续注册被静默丢弃（SupportedInstances 只有 1）。
        """
        self._stop.set()
        with self._lock:
            if self.proc and self.proc.poll() is None:
                try:
                    self.proc.stdin.write("advertise off\nquit\n")
                    self.proc.stdin.flush()
                    self.proc.wait(timeout=3)
                    log("[ADV] 已发送 advertise off")
                except Exception:
                    self.proc.kill()
            self.proc = None


# ==================== WSS 协议 ====================
def make_ack(msg_id, name, payload=None):
    s = f"ack:{msg_id}:{name}"
    if payload is not None:
        s += "?" + json.dumps(payload, separators=(",", ":"))
    return s


def parse_ws(text):
    m = re.match(r"^(\w+):(\d+):(\w+)(?:\?(.*))?$", text)
    if not m:
        return None
    payload = None
    if m.group(4):
        try:
            payload = json.loads(m.group(4))
        except Exception:
            return None
    return {"type": m.group(1), "id": int(m.group(2)),
            "name": m.group(3), "payload": payload}


def insecure_ctx():
    ctx = ssl.create_default_context()
    ctx.check_hostname = False
    ctx.verify_mode = ssl.CERT_NONE
    return ctx


def download_zip(url, ctx, outdir):
    log("[HTTP] GET", url)
    req = urllib.request.Request(url)
    with urllib.request.urlopen(req, context=ctx, timeout=180) as resp:
        data = resp.read()
    log(f"[HTTP] 收到 {len(data)} 字节")
    os.makedirs(outdir, exist_ok=True)
    saved = []
    with zipfile.ZipFile(io.BytesIO(data)) as zf:
        for info in zf.infolist():
            if info.is_dir():
                continue
            name = os.path.basename(info.filename)
            out = os.path.join(outdir, name)
            base, ext = os.path.splitext(out)
            n = 1
            while os.path.exists(out):
                out = f"{base}_{n}{ext}"
                n += 1
            with zf.open(info) as src, open(out, "wb") as dst:
                dst.write(src.read())
            log(f"[ZIP] 解出 {name} -> {out} ({info.file_size} B)")
            saved.append(out)
    return saved


async def run_wss(host, port, outdir):
    import websockets

    ctx = insecure_ctx()
    url = f"wss://{host}:{port}/websocket"

    ws = None
    for attempt in range(1, 21):
        try:
            log(f"[WSS] 连接 {url} (第 {attempt} 次)")
            ws = await websockets.connect(url, ssl=ctx, open_timeout=8,
                                          close_timeout=5)
            log("[WSS] 已连接")
            break
        except Exception as e:
            log(f"[WSS] {type(e).__name__}: {e}")
            await asyncio.sleep(1.5)
    if ws is None:
        log("[WSS] 连接失败，放弃")
        return

    counter = 99
    try:
        while True:
            try:
                raw = await asyncio.wait_for(ws.recv(), timeout=120)
            except asyncio.TimeoutError:
                log("[WSS] 等待超时")
                break
            if isinstance(raw, bytes):
                raw = raw.decode("utf-8", "replace")
            log("[WSS] <<", raw)

            msg = parse_ws(raw)
            if msg is None:
                log("[WSS] 无法解析，忽略")
                continue
            if msg["type"] != "action":
                continue

            name, nid = msg["name"], msg["id"]

            if name == "versionNegotiation":
                v = PROTOCOL_VERSION
                if msg["payload"]:
                    v = min(msg["payload"].get("version", PROTOCOL_VERSION),
                            PROTOCOL_VERSION)
                ack = make_ack(nid, name, {"version": v,
                                           "threadLimit": THREAD_LIMIT})
                log("[WSS] >>", ack)
                await ws.send(ack)

            elif name == "sendRequest":
                p = msg["payload"] or {}
                task_id = p.get("taskId") or p.get("id") or ""
                log(f"[REQ] 文件={p.get('fileName')!r} 数量={p.get('fileCount')} "
                    f"大小={p.get('totalSize')} 类型={p.get('mimeType')!r}")
                ack = make_ack(nid, name)
                log("[WSS] >>", ack)
                await ws.send(ack)

                if p.get("catShareText") is not None:
                    log("[TEXT] 文本分享：", repr(p["catShareText"]))
                else:
                    dl = f"https://{host}:{port}/download?taskId={task_id}"
                    loop = asyncio.get_running_loop()
                    try:
                        files = await loop.run_in_executor(
                            None, download_zip, dl, ctx, outdir)
                        log(f"[OK] 已保存 {len(files)} 个文件")
                    except Exception as e:
                        log(f"[ERR] 下载失败: {type(e).__name__}: {e}")

                counter += 1
                st = ("action:%d:status?" % counter) + json.dumps(
                    {"taskId": task_id, "id": task_id,
                     "type": STATUS_OK, "reason": "ok"},
                    separators=(",", ":"))
                log("[WSS] >>", st)
                await ws.send(st)
                await asyncio.sleep(1.5)
                break
            else:
                log(f"[WSS] 未知动作 {name}，回空 ACK")
                await ws.send(make_ack(nid, name))
    except Exception as e:
        log(f"[WSS] 异常: {type(e).__name__}: {e}")
    finally:
        try:
            await ws.close()
        except Exception:
            pass


# ==================== 后续管线 ====================
def connect_wifi(ssid, psk, retries=8):
    """连接手机热点。

    手机写 P2pInfo 时热点往往刚创建、尚未被 NetworkManager 扫到，
    直接 connect 会报 rc=10 "未发现 SSID"。因此先 rescan 再重试。
    """
    log("[WIFI] 目标 SSID:", repr(ssid))
    for attempt in range(1, retries + 1):
        # 触发一次主动扫描，让 AP 列表刷新
        try:
            subprocess.run(["nmcli", "dev", "wifi", "rescan"],
                           capture_output=True, timeout=15)
        except Exception:
            pass
        time.sleep(3)

        cmd = ["nmcli", "dev", "wifi", "connect", ssid]
        if psk:
            cmd += ["password", psk]
        try:
            r = subprocess.run(cmd, capture_output=True, text=True, timeout=75)
            if r.returncode == 0:
                log(f"[WIFI] 第 {attempt} 次尝试：连接成功")
                return True
            err = (r.stderr or r.stdout).strip().replace("\n", " ")[:140]
            log(f"[WIFI] 第 {attempt}/{retries} 次失败: {err}")
            # 已保存过该连接且密码变化时，先删除旧配置再试
            if "已存在" in err or "already" in err.lower():
                subprocess.run(["nmcli", "connection", "delete", ssid],
                               capture_output=True, timeout=15)
        except Exception as e:
            log(f"[WIFI] 第 {attempt} 次异常: {e}")
        time.sleep(2)

    # 最后兜底：手动建一份配置连（workaround for DIRECT-* 热点）
    log("[WIFI] nmcli 连接失败，尝试手动创建连接配置")
    try:
        subprocess.run(["nmcli", "connection", "delete", "mta-p2p"], capture_output=True)
        subprocess.run(
            ["nmcli", "connection", "add", "type", "wifi",
             "con-name", "mta-p2p", "ssid", ssid],
            capture_output=True, timeout=20)
        subprocess.run(
            ["nmcli", "connection", "modify", "mta-p2p",
             "wifi-sec.key-mgmt", "wpa-psk", "wifi-sec.psk", psk],
            capture_output=True, timeout=20)
        r = subprocess.run(["nmcli", "connection", "up", "mta-p2p"],
                           capture_output=True, text=True, timeout=75)
        if r.returncode == 0:
            log("[WIFI] 手动配置连接成功")
            return True
        log("[WIFI] 手动配置失败:", (r.stderr or "").strip()[:120])
    except Exception as e:
        log("[WIFI] 手动配置异常:", e)
    return False


def go_ip():
    try:
        r = subprocess.run(["ip", "route"], capture_output=True,
                           text=True, timeout=10)
        for line in r.stdout.splitlines():
            if line.startswith("default via") and "192.168.49" in line:
                return line.split()[2]
    except Exception:
        pass
    return "192.168.49.1"


def pipeline_loop():
    handled = None
    while True:
        time.sleep(0.5)
        with _pending_lock:
            info = _pending["info"]
        if not info or info is handled:
            continue
        handled = info
        ssid = info.get("ssid")
        psk = info.get("psk", "")
        port = info.get("port")
        if not ssid or not port:
            log("[PIPE] P2pInfo 不完整，跳过")
            continue
        if not connect_wifi(ssid, psk):
            log("[PIPE] WiFi 连接失败")
            continue
        time.sleep(2)
        host = go_ip()
        log(f"[PIPE] GO = {host}:{port}，开始 WSS")
        try:
            asyncio.run(run_wss(host, int(port), OUT_DIR))
            log("[PIPE] 本次传输结束")
        except Exception as e:
            log(f"[PIPE] 异常: {type(e).__name__}: {e}")


# ==================== 主流程 ====================
def main():
    global LOCAL_MAC

    # 读本机 BLE 地址；失败则重试几次（bluetoothd 可能刚重启）
    for attempt in range(1, 6):
        try:
            props = dbus.Interface(bus.get_object(BLUEZ, ADAPTER_PATH),
                                   DBUS_PROP_IFACE)
            LOCAL_MAC = str(props.Get("org.bluez.Adapter1", "Address"))
            break
        except Exception as e:
            log(f"[WARN] 读取 BLE 地址失败（第 {attempt} 次）: {e}")
            time.sleep(1.0)

    log("[INIT] 本机 BLE 地址:", LOCAL_MAC)
    log("[INIT] 保存目录:", OUT_DIR)

    # ---- 关键：必须让适配器 Connectable=true，否则手机能扫到却连不上 ----
    # BlueZ 的 Connectable 是只读派生属性：设置 Discoverable=true 会一并打开它。
    try:
        props = dbus.Interface(bus.get_object(BLUEZ, ADAPTER_PATH), DBUS_PROP_IFACE)
        props.Set("org.bluez.Adapter1", "Powered", dbus.Boolean(True))
        props.Set("org.bluez.Adapter1", "Pairable", dbus.Boolean(True))
        props.Set("org.bluez.Adapter1", "Discoverable", dbus.Boolean(True))
        time.sleep(0.5)
        conn = bool(props.Get("org.bluez.Adapter1", "Connectable"))
        disc = bool(props.Get("org.bluez.Adapter1", "Discoverable"))
        log(f"[ADAPTER] Powered=True Pairable=True Discoverable={disc} Connectable={conn}")
        if not conn:
            log("[WARN] Connectable 仍为 False —— 手机能扫到但无法连接！")
            log("[WARN] 请尝试：bluetoothctl 里执行 'discoverable on' 或重启 bluetoothd")
    except Exception as e:
        log("[WARN] 设置适配器属性失败:", e)

    app = Application(bus)
    gatt_mgr = dbus.Interface(bus.get_object(BLUEZ, ADAPTER_PATH),
                              GATT_MANAGER_IFACE)
    mainloop = GLib.MainLoop()
    advertiser = Advertiser()

    # 启动前检查广播实例占用：本机 SupportedInstances=1，
    # 若已被泄漏实例占满，本次广播会被静默丢弃（手机搜不到）。
    used = Advertiser.active_instances()
    if used > 0:
        log(f"[WARN] 检测到已有 {used} 个广播实例被占用（上限 1）")
        log("[WARN] 这会导致本次广播被丢弃。请先执行：")
        log("       sudo systemctl restart bluetooth")
        log("[WARN] 仍将继续，但可能搜不到设备。")

    threading.Thread(target=pipeline_loop, daemon=True).start()

    def on_gatt(*_):
        log("[GATT] RegisterApplication OK")
        advertiser.start()
        log("")
        log("=" * 70)
        log("  就绪 —— 手机刷新设备列表，选择「MTA-Debian」发送文件")
        log("  自动流程：收凭据 -> 连热点 -> WSS 应答 -> 下载解压")
        log("=" * 70)

    gatt_mgr.RegisterApplication(
        app.get_path(), {},
        reply_handler=on_gatt,
        error_handler=lambda e: (log("[GATT] 注册失败:", e), mainloop.quit()))

    try:
        mainloop.run()
    except KeyboardInterrupt:
        pass
    finally:
        log("[EXIT] 停止广播并释放实例…")
        advertiser.stop()
        left = Advertiser.active_instances()
        log(f"[EXIT] 剩余活动实例: {left}（0 为正常）")


if __name__ == "__main__":
    sys.exit(main())
