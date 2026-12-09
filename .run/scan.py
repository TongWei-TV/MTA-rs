import asyncio, sys
from bleak import BleakScanner


async def main():
    seen = {}

    def cb(dev, adv):
        sd = dict(adv.service_data or {})
        key = dev.address
        info = (dev.name, adv.local_name, adv.rssi, sd)
        if seen.get(key) != info:
            seen[key] = info
            print("DEV", dev.address, "name=", dev.name, "local=", adv.local_name,
                  "rssi=", adv.rssi, flush=True)
            for u, v in sd.items():
                print("   SD", u, len(v), v.hex(), flush=True)

    scanner = BleakScanner(detection_callback=cb)
    await scanner.start()
    await asyncio.sleep(8)
    await scanner.stop()
    print("total", len(seen))


asyncio.run(main())
