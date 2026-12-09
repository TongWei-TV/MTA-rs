"""抓取附近 BLE 广播的完整字段，用于分析 MTA/互传各机型的编码格式。"""
import asyncio
import sys
from bleak import BleakScanner

DURATION = int(sys.argv[1]) if len(sys.argv) > 1 else 30


def dump(dev, adv):
    print("=" * 70)
    print(f"MAC   {dev.address}  (details: {dev.details})")
    print(f"name  {dev.name!r}  local_name  {adv.local_name!r}  rssi={adv.rssi}")
    print(f"uuids {list(adv.service_uuids or [])}")
    sd = adv.service_data or {}
    for u, v in sd.items():
        # 同时打印 hex 和可打印 ASCII（点号代替不可打印字符）
        ascii_repr = "".join(chr(b) if 32 <= b < 127 else "." for b in v)
        print(f"  SD  {u}")
        print(f"      len={len(v)}  hex={v.hex()}")
        print(f"      ascii={ascii_repr!r}")
    md = adv.manufacturer_data or {}
    for comp, v in md.items():
        ascii_repr = "".join(chr(b) if 32 <= b < 127 else "." for b in v)
        print(f"  MFR 0x{comp:04x}  len={len(v)}  hex={v.hex()}  ascii={ascii_repr!r}")
    print(flush=True)


async def main():
    seen = {}
    def cb(dev, adv):
        seen[dev.address] = (dev, adv)

    scanner = BleakScanner(detection_callback=cb)
    await scanner.start()
    try:
        await asyncio.sleep(DURATION)
    finally:
        # 本机接收应用也在用同一适配器，stop 偶尔撞上 InProgress；不影响已收集的数据。
        try:
            await scanner.stop()
        except Exception as e:
            print(f"[warn] scanner.stop: {e}", flush=True)
    print(f"total devices: {len(seen)}")
    for addr, (dev, adv) in sorted(seen.items()):
        dump(dev, adv)


asyncio.run(main())
