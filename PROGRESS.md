# MTA-LINUX 项目进展记录

> 最后更新：2026-12-05
> 当前目标：用 Rust（`bluer`）重写 MTA 接收方（方案 A）

---

## 1. 项目背景

把 Python 的 [mtapy](https://github.com/est/mtapy) 协议库用 Rust 重写，并做 Linux 桌面端（最终目标是 GTK4 GUI）。
详细设计见 [实现说明书.md](实现说明书.md)。

**Python 原型的作用**：在动手写 Rust 之前，用 Python + BlueZ D-Bus 打通协议链路，验证可行性、
摸清真机行为、发现协议细节。现在这个阶段**已完成**，结论见下。

---

## 2. ✅ 已验证打通的环节（真机魅族 17）

以下全部在真机上跑通过，是 Rust 实现的**事实基准**：

### 2.1 BLE 广播

手机能在互传设备列表里看到本机，名字显示为 `MTA-Debian`。

真机实测的广播结构（**与 mtapy 源码注释里的 `000001ff/0000ffff` 不同**）：

| 部分 | UUID | 长度 | 内容 |
|------|------|------|------|
| 主广播 | `00000132-0000-1000-8000-00805f9b34fb` | 6B | 设备标识（ASCII hex，如 `313337383938` = "137898"） |
| 扫描响应 | `00000100-0000-1000-8000-00805f9b34fb` | 27B | 10B 前缀(ASCII hex) + 15B 名称(UTF-8右补0) + 2B 标志(`00 01`) |

**注意**：
- 不同厂商的 6B 标识 UUID 不同（实拍到手机用 `00000132`，另一台用 `00000332`）
- **扫描响应是必需的**，缺了手机就不把设备识别为有效接收方
- 名称字段不要照抄手机自己的名字，会显示成手机名

### 2.2 GATT 服务

UUID 与 mtapy 源码完全一致：

```
Service         00009955-0000-1000-8000-00805f9b34fb
  CHAR_STATUS   00009954-...  (read)   -> DeviceInfo JSON
  CHAR_P2P      00009953-...  (write)  <- 手机下发的 P2pInfo JSON
```

### 2.3 完整 BLE 交互（**关键证据**）

真机日志原文：

```
[BLE] READ  CHAR_STATUS -> {"state":0,"mac":"C0:B5:D7:59:0F:D0"}
[BLE] WRITE CHAR_P2P  <- {"id":"137898b99b2b4ee","mac":"5e:00:10:92:ee:29",
                          "port":43255,"freq":5805,
                          "ssid":"DIRECT-dK-MEIZU 17","psk":"6BAJCG5O"}
```

**这说明**：
- 手机成功发现并连接了本机
- 读到了 DeviceInfo（明文模式，**无 `key` 字段** = 未加密）
- 下发了真实的 P2P 凭据

此外字段 `freq:5805`、`id` 是 mtapy 源码里没有的，需兼容。

### 2.4 P2P 凭据字段

手机写入的 `P2pInfo` 完整字段：

```json
{"id":"137898b99b2b4ee","mac":"5e:00:10:92:ee:29","port":43255,
 "freq":5805,"ssid":"DIRECT-dK-MEIZU 17","psk":"6BAJCG5O"}
```

- `port` 是 WSS/HTTPS 端口（每次不同）
- `mac` 是手机 P2P 接口 MAC
- GO 地址固定为 `192.168.49.1`（mtapy 硬编码，也是手机默认网关）

### 2.5 WSS 协议（在 Python 层面跑通过握手第一步）

实测发现 **mtapy 源码与我最初的假设相反**：

- ❌ 接收方**不主动发** `versionNegotiation`
- ✅ 手机（发送方）发 `action:N:versionNegotiation`，接收方只应答

正确的消息流：

```
手机 -> PC:  action:1:versionNegotiation?{"version":1,"versions":[1]}
PC  -> 手机:  ack:1:versionNegotiation?{"version":1,"threadLimit":5}
手机 -> PC:  action:2:sendRequest?{"taskId":...,"fileName":...,...}
PC  -> 手机:  ack:2:sendRequest
PC  -> 手机:  GET https://192.168.49.1:<port>/download?taskId=X
手机 -> PC:  ZIP 流
PC  -> 手机:  action:<N>:status?{"taskId":X,"id":X,"type":1,"reason":"ok"}
```

**消息格式**：`type:id:name?json`
- `type` ∈ {`action`, `ack`}
- `id` 是递增计数器（接收方从 99 起，首条 status 是 `action:100`）
- status 不是固定 `action:99`

**TLS**：自签证书，客户端需关闭 hostname 校验与证书链验证。

**ZIP**：`ZIP_STORED`（不压缩），条目名 `{index}/{文件名}`，1 MiB 分块。

---

## 3. ⚠️ 当前卡点

### 3.1 主要卡点：广播注册不稳定（Python 层面）

用 `bluetoothctl` 下发广播时，`ActiveInstances` 时而 1 时而 0，不可靠。

**已定位的具体原因**（多条，逐一记录，Rust 实现要避开）：

1. **`bluetoothctl` 读到 stdin EOF 会退出**
   → 进程一退，BlueZ 立即注销该客户端的广播
   → 解决：`(cat script; sleep N) | bluetoothctl` 保持 stdin 打开

2. **`Popen(stdin=PIPE) + write()` 方式不生效**
   → `ActiveInstances` 恒为 0，即使进程活着
   → 只有 shell 重定向 / `printf |` 管道才有效

3. **广播实例计数会泄漏，且上限只有 1**
   `SupportedInstances = 0x01`，但反复测试后 `ActiveInstances` 能累加到 4~5。
   → 泄漏后新广播被**静默丢弃**
   → 只能 `sudo systemctl restart bluetooth` 清理
   → **退出时必须显式 `advertise off`**，光杀进程不释放计数

4. **`pkill bluetoothctl` 杀的是我们自己的命令行**（字符串里含该关键词）
   → 自杀了自己，日志显示 job completed exit 143

5. **`Connectable` 属性是只读派生的**
   → 必须设 `Discoverable=true` 才会连带打开 `Connectable`
   → 否则手机能扫到但连不上（表现为"正在连接"一直转圈）

6. **bluetoothd 会被反复注册/注销搞崩**
   → 表现为 `NoReply: Message recipient disconnected`
   → 系统 systemd 会自动重启，但期间状态全乱
   → 不要在退出时 `UnregisterApplication`/`UnregisterAdvertisement`

### 3.2 次要卡点：WiFi 连接时序

```
[WIFI] rc=10 错误: 未发现 SSID 为 "DIRECT-dK-MEIZU 17" 的网络。
```

手机写完凭据那一刻，热点刚创建、NetworkManager 还没扫到。稍后扫描就能看到（信号 100）。
**解决**：先 `nmcli dev wifi rescan`，等 3 秒，再 connect，失败重试最多 8 次。
（代码里已实现，但未完整验证到成功。）

另外 `nmcli dev wifi connect` 对 `DIRECT-*` 热点可能报 `802-11-wireless-security.key-mgmt: 缺少属性`，
需要手动 `nmcli connection add` + `modify wifi-sec.key-mgmt wpa-psk`。

### 3.3 环境限制（重要）

- **DSH 沙箱的后台 job 会触发 D-Bus 策略拒绝**（`Rejected send message`），
  **必须由用户在真实终端手动运行脚本**，不能靠 agent 后台跑
- 沙箱里 `/tmp` 不持久（跨调用会消失），脚本要放工作区
- 沙箱里 `nohup &` 起的进程会被回收
- `btmgmt` 无输出（需要 root）
- `btmon` 抓包需要 root，抓不到

---

## 4. 方案 A：Rust + bluer 实现要点

### 4.1 为什么用 bluer

上面 3.1 里那 6 条坑，**大部分是 `bluetoothctl` 子进程方案的固有缺陷**。
`bluer` 是 BlueZ 官方 Rust 绑定，GATT 和广播在同一个 D-Bus 客户端里管理，能避开：

- 不需要 fork 子进程 → 没有 EOF 退出问题
- 不需要 shell 重定向 → 没有 Popen 失效问题
- GATT + Advertisement 同客户端注册 → 实测稳定（`inst=1` 持续不掉）
- 能正确 drop handle 释放广播实例 → 不会泄漏

### 4.2 bluer 关键 API

```rust
// 广播
let adv = Advertisement {
    advertisement_type: bluer::adv::Type::Peripheral,
    service_uuids: [ADV_SERVICE_UUID].into_iter().collect(),
    local_name: Some("MTA-Debian".into()),
    discoverable: Some(true),
    service_data: BTreeMap::from([(
        Uuid::from_str("00000132-...")?, vec![0x31,0x33,0x37,0x38,0x39,0x38]
    )]),
    ..Default::default()
};
let _adv_handle = adapter.advertise(adv).await?;   // drop 即自动释放
```

```rust
// GATT server（用 IO 模型更适合写特征）
let (service_control, service_handle) = service_control();
let (char_control, char_handle) = characteristic_control();
let app = Application { services: vec![Service {
    uuid: SERVICE_UUID, primary: true,
    characteristics: vec![Characteristic {
        uuid: CHAR_P2P_UUID,
        write: Some(CharacteristicWrite {
            write: true, write_without_response: true,
            method: CharacteristicWriteMethod::Io, ..Default::default()
        }),
        control_handle: char_handle, ..Default::default()
    }],
    control_handle: service_handle, ..Default::default()
}], ..Default::default() };
let _app_handle = adapter.serve_gatt_application(app).await?;
```

参考示例：`bluer/examples/gatt_server_io.rs`、`bluer/examples/le_advertise.rs`

### 4.3 需要在 Rust 里复刻的坑规避策略

| 坑 | Rust 侧做法 |
|----|------------|
| 广播实例泄漏 | 用 RAII handle，drop 自动释放；启动前先降级清理 |
| Connectable=false | 设 `discoverable: Some(true)`；或直接 Set Adapter1.Discoverable |
| 扫描响应缺失 | **优先试 `ScanResponseServiceData`**（需 `Experimental=true`，已开启）；若无效则退回 62B 分两包 |
| 退出时 daemon 崩 | 优雅 drop handle，不要暴力 kill |
| UUID 刷新干扰 | bluer 走原生 D-Bus，不受 bluetoothctl 输出淹没影响 |

### 4.4 环境前提（已就绪）

```bash
# 已执行过，确认生效
grep '^Experimental' /etc/bluetooth/main.conf   # -> Experimental = true
```

`Experimental = true` 是 `ScanResponseServiceData` 可用的前提（虽然 Python 侧实测未生效，但 Rust 侧值得再试，
也可能是 Python dbus 的序列化问题）。

---

## 5. 现有文件说明

| 文件 | 说明 |
|------|------|
| [实现说明书.md](实现说明书.md) | 设计文档：协议规范、工程结构、GTK UX、阶段计划、工程量估算 |
| [mta_receive.py](mta_receive.py) | Python 原型（BLE + GATT + WSS + 下载），**当前状态：BLE 全通，广播不稳定** |
| [gatt_only.py](gatt_only.py) | 只注册 GATT 不碰广播，用于补测 |
| [start_adv.sh](start_adv.sh) | 独立启动广播的 shell 脚本 |
| `.mta_adv_script` | bluetoothctl 广播命令脚本（由 mta_receive.py 生成） |
| `adv.c` | BlueZ `client/advertising.c` 源码，用于查 bluetoothctl 命令参数格式 |
| `pydeps/` | 工作区 Python 依赖（bleak、pytest 等） |

---

## 6. 下一步（回到 Rust）

1. 建 Cargo workspace：`mtapy-core` / `mtapy-io` / `mtapy-gtk`
2. **先做 `mtapy-core`**：把协议层（消息编解码、双状态机、模型）1:1 移植，用上游 pytest 做 golden vector
3. 再做 `mtapy-io` 的 BLE 部分：用 `bluer` 实现广播 + GATT，**重点验证扫描响应能否发出**
4. BLE 通了之后再接 WSS + ZIP 下载
5. 最后做 GTK 通知 UI

**验收标准**：手机能看到 `MTA-Debian` → 点击 → 本机打印出 `CHAR_STATUS` 读取和 `CHAR_P2P` 写入。

---

## 7. 参考

- [实现说明书.md](实现说明书.md) — 完整设计
- [est/mtapy](https://github.com/est/mtapy) — 协议基准，GPL-3.0
- [bluez/bluer](https://github.com/bluez/bluer) — 官方 Rust 绑定
- [BlueZ LEAdvertisement API](https://github.com/bluez/bluez/blob/master/doc/org.bluez.LEAdvertisement.rst) — 含 `ScanResponseServiceData`

---

## 8. 2026-12-05 更新：Rust BLE 广播已跑通（GATT 未做）

对应代码：[mtapy-rs/crates/mtapy-io](mtapy-rs/crates/mtapy-io)

### 8.1 ✅ 修掉的 bug：service data 必须是 `a{sv}`

BlueZ 解析 `ServiceData` / `ScanResponseServiceData` 时，要求 dict value 是
**variant**（内部 `ay`）。zbus 若按 `HashMap<String, Vec<u8>>` 推断，会序列化成
`a{say}`，BlueZ 在 dict entry 上取不到 `DBUS_TYPE_VARIANT` → 直接报
`Failed to parse advertisement`。

修法：属性 getter 返回 `HashMap<String, OwnedValue>`，value 用
`Value::from(Vec<u8>).try_into()` 包成 variant（见 `advertising.rs:sv()`）。

### 8.2 ⚠️ 新踩的坑：`LocalName` + 27B 扫描响应 = bluetoothd 重启

- 27B 扫描数据 + 16-bit UUID 恰好填满 31B 扫描响应上限。
- BlueZ 5.82 的 `generate_scan_rsp()` 会把 `LocalName` 再拼进 scan data
  （`bt_ad_add_name`），超长后 `bt_ad_generate()` 返回 NULL，随后 bluetoothd
  直接重启：`NoReply: Message recipient disconnected` /
  `org.bluez.Error.Failed: Failed to register advertisement`，
  `systemctl show bluetooth -p NRestarts` 递增。
- **规避：advertisement 对象只导出 Type / ServiceUUIDs / Discoverable /
  ServiceData / ScanResponseServiceData，不导出 LocalName。**
  设备名本来就在扫描数据第 10..25 字节里，手机显示不受影响。
- 验证：带 LocalName 连续注册 3 次挂 2~3 次；去掉后连续 3 次注册/注销全稳定，
  `NRestarts` 不变。

### 8.3 现状

- `adv-check`：注册主广播 + 扫描响应，Ctrl-C 显式注销；失败自动重试 4 次。
- 启动脚本：[run_adv.sh](run_adv.sh)
- 本机无法自扫自播（同适配器扫不到自己的广播），**扫描响应是否真的发出只能手机验证**。
- 旁证：扫描到附近真机魅族在发同样的 `00000332` + `00000100`(27B) service data，
  协议格式与实现一致。

### 8.4 ✅ 真机验证：手机能看到 `MTA-Debian`

2026-12-05 真机（魅族 17）互传列表里出现了 `MTA-Debian` ——
说明 D-Bus 路径的扫描响应**确实下发成功**，不需要降级到 bluetoothctl。

### 8.5 GATT server（已实现，待手机点“发送”验证）

代码：[crates/mtapy-io/src/gatt.rs](mtapy-rs/crates/mtapy-io/src/gatt.rs)

- zbus 直接导出 `GattService1` / `GattCharacteristic1` /
  `ObjectManager`，与广播共用同一 D-Bus 连接。
- `CHAR_STATUS`（read）返回 `{"state":0,"mac":"<本机 MAC>"}`。
- `CHAR_P2P`（write）解析 P2pInfo，经 mpsc 交给主循环打印。
- 注册/注销本机验证通过，`NRestarts` 不变。
- 入口：`receive` bin + [run_receive.sh](run_receive.sh)

### 8.6 ✅ 真机验证：手机读状态 + 写 P2P 成功

2026-12-05 真机日志：

```
READ CHAR_STATUS -> {"state":0,"mac":"C0:B5:D7:59:0F:D0"}
WRITE CHAR_P2P  <- {"id":"b8e14ebf6114b7","mac":"16:52:34:74:fb:23","port":46535,
                    "freq":5220,"ssid":"DIRECT-hY-童炜的魅族 21","psk":"i4QcBfMp"}
```

### 8.7 传输管线（已实现，待端到端验证）

- [wifi.rs](mtapy-rs/crates/mtapy-io/src/wifi.rs)：nmcli rescan + 重试 8 次 +
  DIRECT-* 手动配置兜底；GO 地址取默认路由或 192.168.49.1。
- [wss.rs](mtapy-rs/crates/mtapy-io/src/wss.rs)：
  - rustls 跳过证书校验（自签）→ 手写 WebSocket 握手/帧（文本、ping/pong、close）
  - `versionNegotiation` → ack；`sendRequest` → ack → HTTPS GET
    `/download?taskId=` → 解压（unzip -j）→ `action:<n>:status`
  - 下载兼容 chunked
- BLE 收到 P2P 后 spawn 后台任务，不阻塞广播/GATT。

### 8.8 WiFi 连不上的两个真因（2026-12-05 真机）

1. **NetworkManager 的 WiFi 是关的**：`nmcli dev status` 显示
   `wlp2s0:wifi:unavailable`，`nmcli radio` 显示 `WIFI 已禁用`。
   程序里已先执行 `nmcli radio wifi on`。
2. **P2pInfo 里的 ssid 与热点实际 SSID 不一致**：
   - P2pInfo：`DIRECT-hY-童炜的魅族 21`
   - 实际扫描：`DIRECT-5p-MEIZU 21`（BSSID 16:52:34:74:FB:23 一致）
   程序改为按 **BSSID** 从 `nmcli -t -f BSSID,SSID dev wifi list` 里解析真实
   SSID，再 `nmcli dev wifi connect <ssid> password <psk> bssid <mac>`。
   兜底配置也用解析后的 SSID。

### 8.9 本地假手机回归（无手机也能测 WSS）

- [mtapy-rs/crates/mtapy-io/src/bin/wss-probe.rs](mtapy-rs/crates/mtapy-io/src/bin/wss-probe.rs)
  + [.run/fake_phone.py](.run/fake_phone.py)（TLS 自签 + WS + zip）
- 验证通过：versionNegotiation → ack → sendRequest → ack → 下载 → 解压
  → `action:100:status`，文件落盘正确。
- 顺带修了 http_get：先读头，按 Content-Length 读 body（不依赖 EOF），
  chunked 兼容，超时保护。

### 8.10 `nmcli dev wifi connect` 的坑与替代

真机日志：`nmcli dev wifi connect "DIRECT-5p-MEIZU 21" ...` 每次都秒失败
“未发现 SSID 的网络”，但同一时刻 `nmcli dev wifi list` 里 SSID/BSSID 都在。

改法（[wifi.rs](mtapy-rs/crates/mtapy-io/src/wifi.rs)）：

1. 第一轮**不扫描**，直接 `nmcli connection add/modify/up` 建 `mta-p2p`
   配置并用 P2pInfo 的 ssid/bssid 激活（热点存活时间短，省 3~5 秒）；
2. 失败后按 BSSID 从扫描结果纠正 SSID 再试（最多 5 次）；
3. 配置加 `802-11-wireless.hidden yes`（定向 probe，加快激活）；
4. 传输结束 `nmcli connection down mta-p2p`，恢复原网络。

### 8.11 真机新进展（2026-12-05 22:14）

- 手机侧点击后，本机 6.1 秒连上热点：`[WIFI] 直连成功，耗时 6.1s`
- 随后 `[WSS] 连接 wss://192.168.49.1:44091/websocket`
- 日志里没有 `[WIFI] 拿到地址` → DHCP 可能未就绪就发起 WSS。
  已加：`connection up` 后轮询 `ip -4 addr` 等 `192.168.49.x`（最多 15s）。
- WSS 连接失败日志改成 `{e:#}`（打印完整错误链），便于定位 TLS/TCP 层问题。

### 8.12 关键发现：GO 不在 192.168.49.x

真机（2026-12-05 22:22）日志：

```
[WIFI] 等 DHCP 超时，当前地址: ... wlp2s0 inet 192.168.164.131/24 ...
[PIPE] GO = 192.168.49.1:44417
[WSS] 连接失败: TCP 连接 192.168.49.1:44417 失败: Connection timed out
```

- DHCP 给的地址是 **192.168.164.131/24** → GO 实际是 `192.168.164.1`，
  不是 mtapy 里硬编码的 `192.168.49.1`。
- 修法：`connect_p2p` 现在返回 DHCP 地址推导出的网关（同网段 .1），
  `handle_p2p` 直接用它，不再 `go_ip()` 猜。
- TCP connect 加 6s 超时，WSS 最多 10 次，避免卡 2 分钟。
- 新增单测：`go_host`、`parse_ipv4`。

### 8.13 ✅ 真机传输打通（2026-12-05 22:29）

关键：GO 地址 = **DHCP 默认网关**，不是同网段 `.1`。

真机路由：

```
default via 192.168.185.129 dev wlp2s0 proto dhcp src 192.168.185.131 metric 600
192.168.185.0/24 dev wlp2s0 proto kernel scope link src 192.168.185.131
```

之前猜 `192.168.185.1` → `No route to host`（ARP 不到）。改成从
`ip route show dev wlp2s0` 解析 `default via` 作为 GO。

用 `wss-probe 192.168.185.129 46655 .run/real_out` 直连真机，完整跑通：

```
<< action:4:versionNegotiation?{"version":1,"versions":[1]}
>> ack:4:versionNegotiation?{"threadLimit":5,"version":1}
<< action:5:sendRequest?{...fileName:"80ef71f5....pdf", totalSize:368084}
>> ack:5:sendRequest
[HTTP] 收到 368695 字节
[ZIP] 解出 .run/real_out/80ef71f5528d4a6aa7f002948aab9c5f.pdf
>> action:100:status?{"taskId":"...","type":1,"reason":"ok"}
```

- 若路由里没有 default，`wss.rs` 会并发扫描 /24 网段找开着的端口。
- 下一步：跑 `run_receive.sh` 走完整自动流程（BLE→WiFi→WSS→落盘）。

### 8.14 ✅✅ 端到端完整跑通（2026-12-05 22:34）

`./run_receive.sh` → 手机发送 → 自动完成：

```
[WIFI] 拿到地址: 192.168.106.131
[WIFI] GO 网关 = 192.168.106.242
[WSS] 扫描发现在线主机: 192.168.106.242
[WSS] 已连接
[WSS] << action:6:versionNegotiation?...
[REQ] 文件=309b3f8d....pdf 大小=692037
[HTTP] 收到 693018 字节
[ZIP] 解出 received_files/309b3f8d....pdf
>> action:100:status?{type:1,reason:"ok"}
[PIPE] 本次传输结束
[WIFI] 已断开 mta-p2p
```

接收文件：6 页 PDF，692 KB。

小 bug（已修）：`profile_up` 已返回网关，`connect_p2p` 又套了一次
`go_host()` → 日志里 `GO = 192.168.106.1`（错），靠 WSS 的 /24 扫描兜住。
现在直接把网关原样返回；扫描仍保留作兜底。解压成功后删除临时 zip。

### 8.15 真机连续多次传输：成功 + 4 个收尾修复

真机日志（.run/ttt.txt）：连续 3 次发送全部成功，含 7 MB PNG；
WiFi 1.7~6s，WSS 秒连，下载 7 MB 约 0.3s。

修掉的问题：

1. `[OK] 已保存 N 个文件` 统计错：之前把 `received_files/` 整个目录都数进去，
   导致第二次显示 2、第三次显示 3。现在先解压到临时目录 `.mta_tmp_*`，
   再搬到目标目录并逐个打印，只统计本次解出的文件。
2. 重名文件会被覆盖 → 现在 `name_1.ext`、`name_2.ext`，不丢数据。
3. 临时 zip 解压成功后删除。
4. 心跳读 `ActiveInstances` 用了 `u16`，但 BlueZ 里是 `byte(y)`，
   于是永远“读不到”。改成 `u8` 后正常显示实例数；>1 会提示泄漏，
   启动前也检查一次并提示 `sudo systemctl restart bluetooth`。
5. 去掉 5 分钟空闲自动退出（常驻，只 Ctrl-C 退出）——第一次“无反应/超时”
   很可能就是程序已自动退出、广播没了。

### 8.16 多文件传输：zip 中央目录偏移异常

真机 3 文件（7.29 MB）下载成功，但 unzip 报：

```
warning: 7278715 extra bytes at beginning or within zipfile
(NULL central directory offset)
```

原因：手机生成的 zip，EOCD 里“中央目录偏移”是 0（写入时没回头修正）。
unzip 仍能解出文件，但退出码非 0，旧代码直接判失败。

修法：

1. `normalize_zip()`：按 EOCD 的 `cd_size` 反推真实 CD 起点，写回偏移，
   再交给 unzip（有单测）。
2. unzip 退出码非 0 但已解出文件时，只告警，继续搬文件。

### 8.17 zip 解压到底怎么修（2026-12-05 22:56）

最新真机日志证实：之前的 `normalize_zip` **误改**了 EOCD 偏移
（`10925 -> 7289640`），把好 zip 改坏，unzip 只解出 1 个 0 字节文件。

新策略（[wss.rs](mtapy-rs/crates/mtapy-io/src/wss.rs)）：

1. 先用 `unzip` 原样解；
2. 用手机 `sendRequest.file[]` 里声明的 `name → size` 校验；不全/有空文件 → 换 `7z e`；
3. 还不行才 `normalize_zip` 修偏移再 unzip；
4. 仍有大小不符 → 保留 zip 供排查，日志打印期望 vs 实际；
5. 只有全部条目大小匹配才删 zip。

本地假手机 3 文件（22/5000/1500 B）验证通过。

### 8.18 ✅ 真机多文件最终通过

2026-12-05 22:58 用户确认：手机发送成功、接收文件正常（3 个文件全部解出）。
**接收端主链路（BLE → GATT → P2P 热点 → WSS → 下载 → 解压）完成。**

### 8.19 下一步

1. GTK4 通知 UI（当前是 CLI `receive` bin）。
2. 文本分享（`catShareText`，目前只打印日志）。
3. 加密模式（DeviceInfo 带 `key` 字段、P2P 数据加密）——真机默认未启用。
4. 工程整理：`mtapy-io` / `mtapy-gtk` 分 crate，`receive` 拆成库 + 薄 bin。

---

## 9. 工程结构（2026-12-05 拆分）

```
mtapy-rs/
  crates/
    mtapy-core/      # 协议核心：UUID 常量、type:id:name?json 编解码、
                     # P2pInfo / DeviceInfo / FileEntry、ack/status
    mtapy-io/        # I/O：advertising / gatt / wifi / wss（下载+解压）
                     # bins: adv-check, obj-inspect, wifi-probe, wss-probe
    mtapy-receiver/  # 装配层 + CLI bin `receive`（run_receive.sh 用）
    mtapy-gtk/       # GTK4 界面（占位，待实现）
```

- `cargo test --workspace`：core 6 个、io 4 个测试全过。
- `run_receive.sh` 不变，仍指向 `mtapy-rs/target/debug/receive`。
- rustls provider 换成 `aws_lc_rs`，构建无警告。

---

## 10. 2026-12-05 晚间：GTK4 前端（通知 + 托盘，无常驻窗口）

布局选型：**方案 A 纯通知、无主窗口**（用户选定）。服务状态用
GNOME 的 AppIndicator 扩展显示托盘图标；手机发来文件时不弹窗，
只在系统通知里给「接收 / 拒绝」。

### 10.1 分层

```
mtapy-core        # 协议（新增 status 的 type/reason 变体）
mtapy-io          # + events.rs（Request/Progress/Saved/Failed/Rejected/Text）
                  # + wss::run_session(ctl) 支持询问用户、进度回调
mtapy-receiver    # + service.rs：事件/命令通道，CLI 与 GTK 共用
mtapy-gtk         # 通知（GNotification）+ 托盘（ksni/SNI）+ 设置窗口
```

- `mtapy-receiver::service::run()`：BLE 广播 + GATT + 30s 心跳 + P2P 管线。
- 询问用户走 `DecisionHub`（oneshot，按 taskId 匹配，120s 超时按拒绝）。
- 用户拒绝：`ack` 后发 `action:<n>:status?{type:3,reason:"user refuse"}`。
- 进度：`http_get` 增加回调，150ms 节流；UI 再按 800ms 节流通知更新。
- CLI `receive` 改为打印服务事件，仍默认自动接收。

### 10.2 GTK 前端行为

- 启动后无窗口；`gtk::Application` + `hold()` 常驻。
- 收到 `sendRequest` → 通知（urgent，按钮「接收」「拒绝」）。
  - 点接收：同一 id 更新为「正在接收 45% · 1.0/2.3 MB」。
  - 点拒绝：撤回通知。
  - 完成：同 id 变「接收完成」，按钮「打开目录」，常驻消息中心。
  - 失败/文本分享各有通知；文本可一键复制（app.copy-text）。
- 设置里可开「自动接收」（默认关），勾选后不再询问，直接下载。
- 托盘菜单：状态行 / 打开下载目录 / 设置… / 退出。
  - 图标：装了应用图标就用自己的，否则退回 `bluetooth-active-symbolic`。
  - 出错/广播丢失 → `NeedsAttention` + 警告图标 + 通知。
- 设置窗口（唯一窗口）：自动接收、下载目录、开机启动、设备名、版本。
- 下载目录默认 XDG `~/Downloads`，不再用 cwd 下 `received_files`。
- 退出时先发 `Shutdown`，服务注销广播/GATT 后再 `app.quit()`（4s 兜底）。

### 10.3 构建 / 安装

系统当前只有 GTK4 运行库，**没有 dev 头**；用无 root 的 sysroot 方案：

```sh
# 已生成：.gtk-sysroot（dev 包解包 + .pc 前缀改写 + .so 软链）
cd mtapy-rs
./install-user.sh        # 构建 release，装到 ~/.local/bin + apps + icons
```

- `.run/gtk-env.sh`：本地 cargo/rustup + GTK sysroot + dbus `.pc` 的构建环境。
- 若哪天装了 `libgtk-4-dev libadwaita-1-dev`，删掉 `.gtk-sysroot` 也能正常构建。
- 开发：`./run_gui.sh`（前台，首次会开设置窗）；`./run_gui.sh --hidden` 只留托盘。
- 桌面入口 `io.github.mtalinux.MtaReceive.desktop`：`DBusActivatable` +
  `X-GNOME-UsesNotifications`，带「设置 / 打开下载目录」动作。
- 托盘依赖已启用的 GNOME 扩展 `appindicatorsupport@rgcjonas.gmail.com`。

### 10.4 已验证 / 待真机

已验证：

- `cargo test --workspace` 全绿（core 6 + io 4）。
- 本机假手机 WSS 回归：协商 → ack → 下载 → 解压 → status ok。
- `mta-receive --hidden` 启动成功：BLE 广播注册、托盘
  `org.kde.StatusNotifierItem-*` 出现在 StatusNotifierWatcher。
- release 构建（18 MB）同样通过启动/托盘/优雅退出；`app.quit` 动作 →
  日志「广播已注销 / GATT 已注销」→ 进程 exit 0 → ActiveInstances=0。
- 设置窗口能构建并打开（Adwaita PreferencesWindow）。

待真机验证：

- 手机发送时通知按钮显示（GNOME 对按钮数量的裁剪需实测）。
- 接收/拒绝按钮动作、进度更新、完成通知。
- 自动接收开关、开机启动。

已知限制：

- 服务启动失败后不能原地重启，需退出重开；托盘会显示「接收服务未运行」。
- 托盘图标自定义需要跑过 `install-user.sh`（装图标并更新缓存）。
- 通知未做权限检测；若用户在设置里关了本应用通知，只有托盘状态可用。

### 10.5 修复：应用菜单启动无效（2026-12-06）

症状：应用菜单点「MTA 接收」无窗口、无托盘；把 `.desktop` 里的
Exec 命令复制到终端执行却正常。

根因：

1. `DBusActivatable=true` 但**没有安装 D-Bus service 文件**
   （`~/.local/share/dbus-1/services/<app-id>.service`）。
   GNOME 菜单走 D-Bus 激活，找不到 service → 静默失败；
   终端直接跑 Exec 绕过 D-Bus，所以正常。`gio launch` 有时会回退
   Exec，行为不一致，掩盖了问题。
2. 已安装的 `.desktop` 里 Exec 被写成了 `... --hidden %U`。
   即使回退到直接启动，也只会静默进托盘、不开窗。
3. 托盘图标用自定义 SVG（`icon_name = app-id`）时，部分 Shell/扩展
   组合解析不到 → 图标空白，看起来「没有图标」。

修法：

- 新增并安装 `data/io.github.mtalinux.MtaReceive.service.in`。
- 主菜单 Exec 恢复为纯二进制路径（不带 `--hidden`）；`--hidden`
  只用于 autostart 文件。
- 托盘固定使用主题自带 `bluetooth-active-symbolic`（应用图标只给
  通知和桌面入口用），不再依赖自定义图标的缓存/解析。
- 验证：私有 D-Bus session 里 `gtk-launch io.github.mtalinux.MtaReceive`
  → 自动启动（service 文件生效）→ 设置窗打开 → `app.quit` 正常注销。

重装即可生效：

```sh
cd mtapy-rs && ./install-user.sh
```

如果旧实例还在跑，先退出它（托盘菜单「退出」），再点菜单。

> 2026-12-06 00:38 用户确认菜单/托盘正常；新需求见 [TODO.md](TODO.md)。

---

## 11. 2026-12-06：新图标 + MTAShare 默认目录

### 11.1 图标

用户给了「互传」SVG path，最终定稿：

- 主色 `#2b65ec`，圆角方底色块。
- 应用图标（桌面 / 通知 / 设置窗）：白底 + 蓝字。
- 托盘正常：蓝底 + 白字；异常：灰底 `#77767b` + 白字。
- 源文件：[data/icons](mtapy-rs/crates/mtapy-gtk/data/icons)
  - `mta-app-icon.svg`
  - `mta-tray-normal.svg`
  - `mta-tray-offline.svg`
- 托盘不依赖图标主题：SVG 预渲染成 22/48 px ARGB32 原始像素
  （`*.argb`），`include_bytes!` 进 [tray.rs](mtapy-rs/crates/mtapy-gtk/src/tray.rs)，
  通过 StatusNotifierItem 的 `IconPixmap` 发送；GNOME 扩展的
  `argbToRgba()` 与生成的 A,R,G,B 顺序一致。
- `install-user.sh` 把应用图标装到
  `~/.local/share/icons/hicolor/scalable/apps/io.github.mtalinux.MtaReceive.svg`。
- 图标已内嵌到 `tray.rs` / GTK 资源中，早期预览图（`docs/icon-preview/`）已从仓库移除。
- 单测：托盘 22/48 尺寸、蓝色/灰色中心像素各一条。

### 11.2 默认下载目录

- 默认 `<XDG下载>/MTAShare`（本机即 `~/下载/MTAShare`）；`~/Downloads`
  不存在，不采用字面路径。
- 启动、设置里改目录、落盘前三处都会 `create_dir_all`。
- 旧配置迁移：`download_dir` 等于 XDG 下载根或 `~/Downloads` 时，
  自动改成 `<下载>/MTAShare` 并写回；自定义路径不动。
- 路径比较做词法归一化（消 `.`/`..`），并加了 4 条迁移单测。

### 11.3 顺带修的构建问题

- `.run/gtk-env.sh` 用 `${BASH_SOURCE:-$0}` 定位自身，source 时不再算错根目录。
- `RUSTFLAGS` 不再带前导空格，避免 cargo 指纹变化触发全量重编。
- `install-user.sh` 每次都跑 `cargo build --release`（增量），
  避免复制旧二进制。

### 11.4 验证

- `cargo test --workspace`：16 个测试全过。
- fake HOME 安装：桌面 Exec 无 `--hidden`、D-Bus service、新 SVG 图标均正确。
- 托盘 `IconPixmap` 属性实测为 `a(iiay)` 两档 22/48，字节为 ARGB。
- 旧配置迁移单测通过；fake HOME 实跑后配置变为 `.../Downloads/MTAShare`。
- 注意：当前系统 `Adapter1.Powered=false`，启动会进异常态（灰图标）；
  真机验证前先打开蓝牙。

### 11.5 GNOME 关闭蓝牙导致 rfkill 软阻塞

现象：GNOME 快捷设置里关蓝牙后，`bluetoothctl power on` 报
`org.bluez.Error.Failed`；先用 `bluetoothctl power off` 再 on 则正常。

原因：GNOME 的蓝牙开关会设置 **rfkill soft block**
（`/sys/class/rfkill/rfkill3/soft=1`，`Adapter1.PowerState=off-blocked`）。
rfkill 是内核级开关，BlueZ 的 `Set Powered=true` 只能改适配器电源，
清不掉软阻塞。`bluetoothctl power off` 只改 Powered，不动 rfkill，
所以 off→on 能成。

修（已做）：服务启动不再因蓝牙不可用直接退出，而是每 3s 轮询：

- `PowerState=off-blocked` → 发 `Event::WaitingBluetooth{blocked:true}`，
  托盘灰图标 + 提示「GNOME 快捷设置里把蓝牙关再开，或 sudo rfkill unblock bluetooth」。
- 其他不可用 → 提示「等待蓝牙开启」，打开后自动继续。
- 蓝牙可用后照常注册 GATT/广播，无需重启应用。

验证：蓝牙 `on` 后启动 → `ActiveInstances=1`，托盘 `Status=Active`（蓝）。

用户侧修 rfkill 的两个办法：

```sh
sudo apt install rfkill && sudo rfkill unblock bluetooth
# 或
sudo sh -c 'echo 0 > /sys/class/rfkill/rfkill3/soft'
```

### 11.6 GNOME 的蓝牙开关到底做了什么（2026-12-06）

GNOME 控制中心/快捷设置里的蓝牙开关不是 shell 命令，是两层 D-Bus：

1. `org.bluez.Adapter1.Powered`（libgnome-bluetooth）：
   等价 `bluetoothctl power on/off`，只控适配器电源。
2. `org.gnome.SettingsDaemon.Rfkill.BluetoothAirplaneMode`
   （gnome-settings-daemon 的 gsd-rfkill）：
   落到 `/sys/class/rfkill/rfkillN/soft`，即 rfkill soft block。

GNOME 快捷设置关蓝牙时两层一起写，所以之后单独
`bluetoothctl power on` 报 `org.bluez.Error.Failed`；
`power off` 再 `power on` 不碰 rfkill，所以能成。

对应 D-Bus 调用（会话总线，**普通用户即可，不需要 root**）：

```sh
gdbus call --session --dest org.gnome.SettingsDaemon.Rfkill \
  --object-path /org/gnome/SettingsDaemon/Rfkill \
  --method org.freedesktop.DBus.Properties.Set \
  org.gnome.SettingsDaemon.Rfkill BluetoothAirplaneMode "<false>"
```

设为 false 后 gsd 自动 unblock 并把适配器重新上电。

因此最终没有用 pkexec/root：应用在「蓝牙被软阻塞」时发通知
（按钮「解锁蓝牙」）+ 托盘菜单「解锁蓝牙」，点击后调上面这个
session D-Bus 属性，服务轮询到 `PowerState=on` 自动继续注册 GATT/广播。

实测（2026-12-06）：

```
soft=1 -> 应用等待、托盘 NeedsAttention
点解锁（app.unblock-bluetooth）：
soft=0, Powered=yes, PowerState=on, Discoverable=yes
ActiveInstances=1，广播注册成功
```

注意：`Properties.Set` 第三个参数必须是 **variant**（签名 `ssv`）；
直接塞 bool 会变成 `ssb`，SettingsDaemon 返回 UnknownMethod。

---

## 12. 2026-12-06 晚：订阅 PropertiesChanged —— 关蓝牙后托盘不再误报「正常」

### 12.1 现象

GNOME 里关掉蓝牙好几分钟，托盘仍保持蓝色「蓝牙广播中」。

### 12.2 根因

同一时刻实测：

```
Adapter1.Powered                      = false
Adapter1.PowerState                   = "off-blocked"
LEAdvertisingManager1.ActiveInstances = 1
```

BlueZ 的 `ActiveInstances` 实现是（[.run/advertising-5.82.c:1749](.run/advertising-5.82.c#L1749)）：

```c
instances = queue_length(manager->clients);   // 只是“已注册的广告客户端数”
```

它**不反映适配器电源**：关适配器时 bluetoothd 不注销客户端，等重新上电再接回去，
所以恒为 1。而心跳只读这个数（[service.rs:157-165](mtapy-rs/crates/mtapy-receiver/src/service.rs#L157-L165)），
`wait_bluetooth` 的电源判断只在启动时跑一次，运行期没人看 `PowerState`。

托盘当时 tooltip 是「蓝牙广播中 · 保存到 …」，这句只可能来自 `Event::Ble{Some(1)}`，
反证心跳在跑、读到的就是 1 —— 问题在判据，不在心跳。

### 12.3 修：订阅 PropertiesChanged（心跳代码不动）

`service::run` 在注册广播后 spawn `watch_bluez`
（[service.rs:129](mtapy-rs/crates/mtapy-receiver/src/service.rs#L129)），
订阅 `/org/bluez/hci0` 上的 `org.freedesktop.DBus.Properties.PropertiesChanged`，
只关心两类属性：

| 接口 | 属性 | 用途 |
|---|---|---|
| `org.bluez.Adapter1` | `Powered` / `PowerState` | 蓝牙总开关；`off-blocked` = rfkill 软阻塞 |
| `org.bluez.LEAdvertisingManager1` | `ActiveInstances` | 广播实例数（0 / 1 / 泄漏） |

- 信号只带“变化了的属性”，所以每次收到都重读当前值再翻译成事件
  （`emit_current_state`，[service.rs:348](mtapy-rs/crates/mtapy-receiver/src/service.rs#L348)）。
- 订阅失败只 `warn`，30s 心跳原样保留、继续兜底。
- 新增依赖 `futures-util`（`StreamExt::next`）。

### 12.4 关键坑：心跳会把红色刷回绿色

关蓝牙时心跳仍报 `Some(1)`，GTK 的 `Event::Ble` 分支会推「蓝牙广播中」，
信号刚点亮的红托盘最多 30s 就被覆盖。按“心跳不动”的要求，在 UI 层做仲裁：

```rust
Event::Power { on: bool, blocked: bool }   // service.rs:47，只由信号发出
```

- `Event::Power{on:false}` → `bt_on=false`，托盘灰「蓝牙被软阻塞 / 等待蓝牙开启」；
- `Event::Ble` 入口检查 `bt_on`，false 直接忽略
  （[lib.rs:313-316](mtapy-rs/crates/mtapy-gtk/src/lib.rs#L313-L316)）；
- `Event::Power{on:true}` → `bt_on=true`，随后信号带的 `Ble` 按实例数刷新。

### 12.5 顺带修的

`receive` CLI 的 `match` 缺 `Event::WaitingBluetooth` 分支，本来
`cargo check -p mtapy-receiver` 就编不过。补了 `WaitingBluetooth` / `Power` 两个分支，
并在蓝牙关闭期间静默心跳，避免日志自相矛盾。

### 12.6 验证（2026-12-06，本机真机）

- 应用运行中 GNOME 关蓝牙 → 托盘 **1s 内**变灰，`Status=NeedsAttention`，
  `ToolTip="MTA 接收 · 蓝牙被软阻塞"`；等超过 30s 仍保持灰色（旧逻辑此时会被心跳刷绿）。
- 再打开蓝牙 → 自动恢复蓝色「等待手机发送」。
- 当时的 D-Bus 查询：

```
PowerState = off-blocked
ActiveInstances = 1
SNI Status = NeedsAttention
```

### 12.7 遗留（已在第 13 节解决）

托盘变绿只代表「实例数 = 1」。如果这个 1 是残留的客户端、而不是本进程注册的广播，
手机互传列表里可能仍搜不到。后续做法见 §13：上电后显式校验并重注册。

---

## 13. 2026-12-06 晚：先厘清「实例」，再实现上电后校验 + 重注册

### 13.1 「实例」到底是什么（纠正 §12 里的说法）

之前用「泄漏实例」描述不够准确。BlueZ 里的**实例（advertisement instance）**
是 `RegisterAdvertisement` 成功后在适配器上创建的一条登记记录：
一个 advertisement D-Bus 对象路径 + 注册它的那条 D-Bus 连接，
占用一个硬件广播槽位，BlueZ 把 `ServiceData` / `ScanResponseServiceData`
翻译成 HCI 命令下发给控制器发射。

`ActiveInstances` 的准确含义是（[advertising-5.82.c:1749](.run/advertising-5.82.c#L1749)）：

```c
instances = queue_length(manager->clients);
```

即 **BlueZ 中尚未移除的 advertisement 客户端数**，通常 ≈「仍活着的注册连接数」。
客户端从队列移除的条件只有四种：

| 场景 | 源码 | 是否减 1 |
|---|---|---|
| 显式 `UnregisterAdvertisement` | `client_remove` | 是 |
| 注册它的 D-Bus 连接断开（进程退出） | `client_disconnect_cb` → `client_remove` | 是 |
| 内核拒绝广播参数 | `add_client_complete` → `queue_remove` | 是 |
| 属性解析失败 | `client_proxy_added` → `queue_remove` | 是 |
| **适配器断电 / rfkill 软阻塞** | 无相关代码 | **否** |

结论：

- **关蓝牙时实例不消失是设计行为，不是泄漏**——BlueZ 断电时保留客户端记录，
  上电时由 `btd_adv_manager_refresh()` 尝试恢复发射。
- 所谓「泄漏」只在“注册连接已断但客户端记录还在”时才成立；
  本应用 `Connection::system()` 与 GATT/广播/信号订阅共用一条连接，
  进程退出即断连，正常情况下 BlueZ 会自动清理。
- 孪生属性 `SupportedInstances = max_ads - queue_length(clients)` 是**剩余槽位数**；
  本机 `max_ads=1`，故 `SupportedInstances + ActiveInstances == 1` 恒成立。

### 13.2 为什么仍要显式重注册

虽然断电后 BlueZ 会尝试恢复，但 `ActiveInstances==1` 只证明“记录还在”，
不证明记录属于当前连接、数据是最新的。为彻底消除歧义，上电后做一次
「注销 → 重注册」：

- `AdvertisementGuard::reregister()`（[advertising.rs:169](mtapy-rs/crates/mtapy-io/src/advertising.rs#L169)）：
  用本进程的对象路径 `/org/mta/advertisement0` 调 `UnregisterAdvertisement`
  （`DoesNotExist` 视为正常），等 200 ms 让槽位释放，再重新走
  `register_advertisement()` 生成新的 guard 替换自身；
- 新增 `local_addr` 字段，保证重注册时广播数据（6B 设备标识）沿用启动时的值。

### 13.3 触发：只认「关 → 开」边沿

`watch_bluez`（[service.rs:310](mtapy-rs/crates/mtapy-receiver/src/service.rs#L310)）
维护 `was_on`，只在 `PowerState` 从非 `on` 变为 `on` 时经 `mpsc` 通知主循环
（[service.rs:343-346](mtapy-rs/crates/mtapy-receiver/src/service.rs#L343-L346)），
避免 `ActiveInstances` 每次变化都重注册。主循环侧调用
`adv.reregister()`（[service.rs:175](mtapy-rs/crates/mtapy-receiver/src/service.rs#L175)）：
失败只告警并发 `Event::Error`，不中断接收服务。

注意时序：watcher 发 `Power{on:true}` 与 `Ble` 在前，`reregister()` 紧随其后。
短暂窗口内 UI 显示的实例数可能仍是旧值；200 ms 后重注册完成，30 s 心跳会校正。

### 13.4 验证

- `cargo check -p mtapy-receiver`、`cargo build -p mtapy-gtk/receiver` 全过。
- 真机路径（需要用户操作）：启动应用 → GNOME 关蓝牙（托盘变灰）→ 再开蓝牙
  → 日志应出现 `[SIG] 适配器上电边沿`、`[ADV] 上电校验：旧实例已注销（或 DoesNotExist）`
  → 手机互传列表能看到 `MTA-Debian`。这一步尚未实测。

---

## 14. 2026-12-06 晚：抓取三台手机的广播编码，定位「魅族 logo」根因

### 14.1 背景

现象：本机广播的设备名正确显示为 `MTA-Debian`，但手机互传列表里的品牌 logo/品牌名
是**魅族手机**。已知本机广播数据是照抄魅族 17 真机抓包来的
（`00000132` + `2ec757c4ed`），怀疑品牌信息来自广播里的某个 ID 字段。

用户有三台手机，逐台开关做排除实验：魅族 21、红米 Note 11 Pro+、装 catshare 的小米 5。

### 14.2 抓取方法

- 工具：[.run/scan.py](.run/scan.py)（bleak，`BleakScanner` + detection_callback），
  从 workspace 的 `pydeps` 里取 bleak：`PYTHONPATH=<root>/pydeps python3 .run/scan.py`。
- 注意：本机接收应用也在用同一适配器，`scanner.stop()` 常报
  `org.bluez.Error.InProgress`；扫描数据本身已收集到，包一层 try/except 即可。
  发现状态偶尔卡在 `Discovering=true`，用 `bluetoothctl power off/on` 复位。
- 辅助脚本：[.run/scan_full.py](.run/scan_full.py)（打印完整 service data / manufacturer data）。

### 14.3 抓取结果（三台手机的编码）

| 设备 | 广播 UUID | 主广播 ServiceData | 扫描响应 ServiceData | 名字 |
|---|---|---|---|---|
| 魅族 21 | `00000332` + `00000100` | `623865313465` = `"b8e14e"` | `62663631313134623731e7aba5e7829ce79a84e9ad85e6978f0001` | `童炜的魅族` |
| 红米 Note 11 Pro+（系统互传） | `0000fdaa`（单包 27B） | — | `830cf3e7aba5e7829ce79a845265646d6920834e6f7465203131ff` | `Redmi Note 11` |
| 红米 Note 11 Pro+（app 通道） | `00001b1e` + `0000ffff` | `292000000000` | `00000000000000002920e7aba5e7829ce79a845265646d69200901` | `童炜的Redmi ` |
| 小米 5（catshare） | `000001ff` + `0000ffff` | `2d3b00000000` | `00000000000000002d3b7869616f6d693500000000000000000001` | `xiaomi5` |

格式归纳：

- **魅族格式**：`00000132` / `00000332`（6B，ASCII hex 设备标识）+ `00000100`（27B：
  10B hex 前缀 + 15B 名称 UTF-8 补零 + 2B 标志）。本机即抄此格式。
- **小米/catshare 格式**（即 mtapy 源码注释里的 `000001ff`/`0000ffff`）：主广播 6B =
  2B 魔数 + 4B 零；扫描响应 27B = 8B 零 + 2B 魔数 + 15B 名称 + 2B 标志。
  两段里的魔数一致（小米5 是 `2d3b`，红米 app 通道是 `2920`）。
- **MIUI 新格式**：`0000fdaa` 单包 27B，直接塞 UTF-8 名称 + `ff` 结束符。

### 14.4 排除实验（关键证据）

逐台关闭互传广播后重新扫描：

| 操作 | 结果 |
|---|---|
| 关闭小米 5 的 catshare | `000001ff`/`0000ffff` + `xiaomi5` **完全消失** |
| 关闭红米 Note 11 Pro+ | `0000fdaa`（Redmi Note 11）与 `00001b1e`+`0000ffff`（童炜的Redmi）**同时消失** |
| 魅族 21 | 始终在广播（未关） |

结论：

1. 红米 Note 11 Pro+ **同时发两套广播**（系统互传 `0000fdaa` + app 通道 `00001b1e`），
   用两个不同的 BLE 随机 MAC，之前误以为是"另一台不知哪来的红米"。
2. **不能按 MAC 认设备**：BLE 隐私地址会轮换。实测同一台手机每轮的 MAC 都不同
   （魅族：`62:3F:6E` → `47:C3:22` → `42:8D:2F`；Note11：`4A:BC:D7` → `6D:5B:8E` → `6D:E8:F6`），
   而广播内容逐字节相同。设备对应只能靠广播内容 + 逐台开关实验确认。

### 14.5 品牌 logo 的根因（修正 §14 开头及前面"UUID 直接映射品牌"的说法）

用户补充的关键事实：**小米 5 的 catshare（`000001ff`/`0000ffff`）在其他手机上识别不出品牌和厂商**。

这说明：

- 不是"有 UUID/魔数就一定有品牌 logo"。品牌识别是**品牌方 app 自己的逻辑**：
  只有该品牌自己实现的互传协议格式才被自家 app 认出来并配上 logo。
- 魅族 app 能把自己的 `00000132`/`00000332` 格式识别成"魅族"；
  小米的 catshare 用 `000001ff`/`0000ffff` 格式，魅族 app 不认（显示"未识别的设备"）。
- 本机抄的是**魅族 17 的完整格式**（`00000132` + `2ec757c4ed` + 名称字段），
  所以魅族手机认出品牌（魅族 logo），而名称取 15B 名称字段（`MTA-Debian`）——
  品牌与名称解耦，正好解释用户看到的现象。

推论（§15.3 已用 A/B 实验验证并修正）：

- 换协议族确实会改变品牌显示，且品牌只在**设备列表（广播阶段）**就确定，
  与 GATT 握手无关（§15.3）。
- 映射表是**各接收方 app 自己定义的**，不是魔数的字面含义：
  红米把 `2d3b` 判成"魅族"、把 `2920` 判成"Xiaomi"；魅族对 `2d3b` 显示
  "无具体厂商"——同一魔数在不同 app 里结论不同。
- 只改 10B 前缀的 A/B 尚未做（见 §15.1 profile 机制）。

### 14.6 附带说明

- mtapy 源码注释里的 `000001ff`/`0000ffff` 被证实是**小米/catshare 格式**，
  而本项目采用魅族格式，是 2026-12-05 真机验证（魅族 17 能看到 `MTA-Debian`）后的选择。
- 本机为了做扫描曾 `power off/on` 复位适配器，导致当时的接收应用退出；
  托盘 SNI item 随后显示的是缓存/僵尸状态，需要重启应用恢复。

---

## 15. 2026-12-06 晚：广播 profile A/B 测试（MTA_ADV_PROFILE）

### 15.1 实现

内置 4 组抓包复刻的广播 profile，用环境变量 `MTA_ADV_PROFILE` 切换，免重编译：

| profile | ServiceUUIDs(主) | ServiceData UUID | 魔数 | 扫描响应布局 |
|---|---|---|---|---|
| `default`/`meizu17` | `00003331` | `00000132` / `00000100` | `2ec757c4ed` | 10B ASCII 前缀 + 名称 + `0001` |
| `meizu21` | 同上 | `00000332` / `00000100` | `bf61114b71` | 同上 |
| `xiaomi5` | 同上 | `000001ff` / `0000ffff` | `2d3b` | 8B 零 + 2B 魔数 + 名称 + `0001` |
| `redmi` | 同上 | `00001b1e` / `0000ffff` | `2920` | 同小米 |

代码位置：[constants.rs](mtapy-rs/crates/mtapy-core/src/constants.rs) 的 `AdvProfile`、
[advertising.rs](mtapy-rs/crates/mtapy-io/src/advertising.rs) 的 `make_*_service_data`。
用法：`MTA_ADV_PROFILE=xiaomi5 ./run_gui.sh`。

### 15.2 踩坑：3 个 UUID 塞进主广播会超过 31 字节

最初把真机抓包里看到的 3 个 UUID（`00003331` + 2 个 service-data UUID）
都放进主广播 ServiceUUIDs，结果 `RegisterAdvertisement` 失败
（`Failed to register advertisement`）。计算：128-bit UUID 18B + 2×16-bit UUID 6B
+ ServiceData 10B = 34B > 31B 上限。

修正：主广播只放 `00003331`（28B，符合上限）；真机的三段 UUID 出现在
**扫描响应**里，不是主广播。

### 15.3 A/B 测试结果（决定性证据）

品牌显示**出现在设备列表里（尚未连接）**——所以信息完全来自 BLE 广播阶段，
与 GATT 握手无关。这推翻了 §15 前稿和 §14.5 里"靠握手应答"的推测。

| profile | 魔数/UUID | 魅族 21 显示 | 红米手机显示 |
|---|---|---|---|
| `xiaomi5` | `2d3b` / `000001ff` | 无具体厂商 | **魅族手机** |
| `redmi` | `2920` / `00001b1e` | — | **Xiaomi手机** |

两组广播除魔数和 UUID 外完全相同（名称都是 `MTA-Debian`，主 UUID `00003331`，
标志 `0001`），却得到两个品牌显示，证明：

1. **品牌由广播里的魔数 + ServiceData UUID 决定**，且是**接收方 app 本地映射表**
   解释的结果——同一接收方（红米）把 `2d3b` 判成"魅族"、把 `2920` 判成"Xiaomi"，
   说明这张映射表是**红米 app 自己定义的**，不是魔数字面含义（否则 `2d3b` 不该是魅族）。
2. **GATT 握手无关**（显示发生在连接前），之前"抄了魅族 DeviceInfo 导致魅族"的
   推测作废。豆包帖子强调的握手阶段只影响连接后的可信识别，不影响列表图标。
3. 魅族 21 对 `2d3b`（小米 catshare 魔数）显示"无具体厂商"，而红米把它判成"魅族"——
   各家 app 的映射表互不相同且非官方标准，与豆包帖子的说法一致
   （[来源](https://www.doubao.com/thread/xXWmxkZ4B0odfwo2S)）。

### 15.4 怎么让红米显示"红米手机"

目前没有 profile 能让红米显示"红米"：`2920` 被判成"Xiaomi"（母公司品牌），
`2d3b` 被判成"魅族"。红米真机自己发的 `2920` 广播在红米 app 里大概也显示
"Xiaomi"（同品牌归属），属正常。若想让红米显示具体机型，需要找到红米 app
映射表里对应"Redmi"的魔数/UUID 组合——只能继续抓更多机型做 A/B 穷举。

### 15.5 对默认 profile 的取舍

- 默认 `meizu17`（`00000132` + `2ec757c4ed`）在魅族系（魅族 17/21）上能显示
  具体厂商，这是当初真机验证通过的组，保持默认不变。
- 想在其他品牌手机上试不同显示，用 §15.1 的 `MTA_ADV_PROFILE` 切换。

### 15.6 目标改为"不要误认厂商"：generic profile

用户诉求：设备名 `MTA-Debian` 和主机名 `HP-ProBook-445R-G6-Debian` 能正确显示很好，
但品牌被误认成魅族/小米有误导性，希望显示"Debian/Linux/未识别"。

依据 §15.3 的结论（品牌 = 魔数+UUID 经接收方 app 私有映射表解释），实现思路：
保留已验证可发现、可显示名称的魅族 UUID 族（`00000132`/`00000100`），
只把魔数换成**不在任何厂商抓包里的中性值**，让映射表查不到。

- 新增 profile `generic`（别名 `linux`/`debian`/`unknown`/`通用`/`未识别`）：
  - UUID 族同 `meizu17`（`00000132`/`00000100`，10B ASCII 前缀布局）；
  - 默认中性魔数 `deadbeef00`（10 字节 ASCII hex，明显非厂商值）；
  - 名称仍是 `MTA-Debian`（15B 字段不变）。
- 支持环境变量 `MTA_ADV_MAGIC=<hex>` 覆盖魔数（仅 generic 生效），
  自动补齐/截断到 10 个 hex 字符，便于 A/B 穷举哪个值显示"未识别"。
- 用法：
  ```sh
  MTA_ADV_PROFILE=generic ./run_gui.sh
  MTA_ADV_PROFILE=generic MTA_ADV_MAGIC=0000000000 ./run_gui.sh
  ```
- 单测已覆盖 generic 布局（前缀 `deadbeef00` + 名称 + `0001`），全过。

用户补充的参照：**真机小米5 catshare 在其他手机上就显示"未识别的设备"**，
说明"广播里魔数不在映射表里 → 未识别"这条路是可行的；generic 正是复用这个机制。

待真机验证：generic 的 `deadbeef00` 在魅族21/红米上是否显示"未识别"；
若仍显示厂商，用 `MTA_ADV_MAGIC` 换其他值继续试。

### 15.7 换魔数无效 → 品牌靠 UUID：generic 改用中性 UUID

实测（用户）：`MTA_ADV_PROFILE=generic` 下 `MTA_ADV_MAGIC=deadbeef00 / 0000000000 / aabbccddee`
三个魔数，魅族21 设备列表**都识别成魅族**。

结论修正（推翻 §15.6 的假设）：

- **魅族 app 认品牌靠 ServiceData UUID（`00000132`/`00000100`），不是 10B 魔数前缀**。
  generic 保留了魅族 UUID 族，所以魔数怎么换都是魅族。
- 结合 §15.3（红米把 `2d3b` 判魅族、`2920` 判 Xiaomi），品牌识别 = 接收方 app
  对 (ServiceData UUID + 魔数) 的查表，其中 **UUID 族是主判据**。

修正实现：

- `generic` 默认 UUID 改为中性值 `0x4242`（主）/`0x4200`（扫描）——
  非任何厂商抓包值，期望 app 映射表查不到 → 未识别。
- 新增环境变量覆盖（仅 generic）：
  - `MTA_ADV_MAIN_UUID=<hex>`：主广播 ServiceData UUID 的 16-bit 值
  - `MTA_ADV_SCAN_UUID=<hex>`：扫描响应 ServiceData UUID 的 16-bit 值
  - `MTA_ADV_MAGIC=<hex>`：魔数（仍保留）
- 用 `AdvProfile::effective_sd_uuids()` 应用覆盖；单测确认 generic UUID 不等于任何厂商值。

用户测试命令：

```sh
MTA_ADV_PROFILE=generic ./run_gui.sh    # 默认 0x4242/0x4200
MTA_ADV_PROFILE=generic MTA_ADV_MAIN_UUID=0x1234 MTA_ADV_SCAN_UUID=0x5678 ./run_gui.sh
```

待验证：中性 UUID 是否让魅族/红米显示"未识别"；若仍识别，继续用环境变量穷举。

### 15.8 derived profile：从 MAC 派生独立 UUID（避免冒用厂商 UUID）

用户问：冒用真实设备 UUID 会不会冲突？能否按设备编码生成独立 UUID？

结论：BLE UUID 是"类型标签"不是设备身份（靠 MAC 区分设备），冒用不会技术冲突，
但会触发品牌误认。实现 `derived` profile 满足"独立 UUID"的诉求：

- 从本机 MAC 用 FNV-1a 32-bit 哈希派生两个 16-bit UUID（主/扫描各一个 seed）；
- 线性探测避开所有已知厂商值（`0x0132/0x0332/0x01ff/0x1b1e/0x0100/0xffff`）
  和保留值（`0x0000/0x4242/0x4200`）；
- 同一 MAC 结果稳定、不同 MAC 不同；`local_addr` 传入 `effective_sd_uuids()`；
- 仍可用 `MTA_ADV_MAIN_UUID`/`MTA_ADV_SCAN_UUID` 覆盖。
- 本机 MAC `C0:B5:D7:59:0F:D0` 派生结果：主 `0x3cba`、扫描 `0xe579`。
- 别名 `derived`/`mac`/`派生`。用法：`MTA_ADV_PROFILE=derived ./run_gui.sh`。
- 单测验证稳定性、跨 MAC 差异、不冒用厂商值，全过；二进制已重编译。

注意：derived 与 generic 一样只改 ServiceData UUID，主服务 UUID `00003331` 不变。
§15.7 已证明红米的误认不随 ServiceData UUID 改变，故 derived 对红米大概率无效，
对魅族系应与 generic 一样显示"无具体厂商"。待用户真机验证。

### 15.9 主服务 UUID `00003331` 也可覆盖（最后一次尝试）

确认 `00003331-0000-1000-8000-008123456789` 是**真机抓包 + mtapy 源码双重确认**的
互传联盟主 UUID（三台手机 ServiceUUIDs 列表第一项都是它，尾巴 `008123456789`
非标准 SIG 基 UUID，属联盟自定义，见 §14）。

为验证红米误认是否由它导致，新增环境变量 `MTA_ADV_SERVICE_UUID` 覆盖：

- 16-bit 写法：`MTA_ADV_SERVICE_UUID=0x1234`（拼到 Bluetooth 基 UUID）
- 完整 128-bit：`MTA_ADV_SERVICE_UUID=xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx`
- 解析失败回退默认并打警告。
- 日志里 `ServiceUUIDs` 打印的是实际生效值，可确认。

用法示例：

```sh
MTA_ADV_SERVICE_UUID=0x1234 MTA_ADV_PROFILE=derived ./run_gui.sh
```

警告：改掉后手机可能不再把本机列为互传设备、也不显示 `MTA-Debian`——
这正是本次实验想确认的（`00003331` 是不是"设备能被发现"的必要条件）。
单测与二进制编译通过。

### 15.10 最终决策：主 UUID 不动，derived 设为默认

用户实测：`MTA_ADV_SERVICE_UUID=0x1234` 后**手机列表里根本看不到本机**。
结论：`00003331` 是互传设备发现的**硬门槛**，不能改——改了就没有设备名显示，
违背"能识别 MTA-Debian/HP-ProBook-445R-G6-Debian"的目标。

最终决策：

- **放弃改主 UUID**（`00003331` 保持，§15.9 的 `MTA_ADV_SERVICE_UUID` 覆盖仅留作实验）。
- **默认 profile 改为 `derived`**：从本机 MAC 派生独立 ServiceData UUID，
  不冒用任何厂商 UUID，同时保留可发现性（`00003331`  intact）与设备名显示。
- `default` 别名现在指向 `derived`；旧 `meizu17` 仍可用
  （`MTA_ADV_PROFILE=meizu17`）。
- 本机派生值：主 `0x3cba` / 扫描 `0xe579`。

预期：魅族系显示"无具体厂商"（品牌不再误认），红米仍可能显示"魅族"
（§15.7 已证明红米误认不随 ServiceData UUID 变化，属其 app fallback，
只能接受或清缓存）。用户已确认此取舍。

单测与二进制编译通过。

---

## 16. 文件发送：阶段 1 — BLE 设备发现 + 发送面板（2026-12-06）

用户诉求："开始文件发送实现"。范围确认：先做**设备发现 + 发送面板**，
传输链路（P2P GO / WSS / HTTPS）留到下一步；集成到现有 `MtaReceive`
应用（不新建 binary/app id）；P2P 建组未来用 wpa_cli/wpa_supplicant。

### 16.1 新增 `mtapy-io::scan`（BLE central）

- `crates/mtapy-io/src/scan.rs`，按 `ADV_SERVICE_UUID=00003331-...` 做
  `DiscoveryFilter.uuids` 硬过滤（§15.9 已证明这是互传设备发现门槛）。
- 兼容两种 ServiceData 名称布局：
  - 魅族：`10B ASCII hex 前缀 + 15B 名称 + 2B 标志`（27B，本项目 derived/generic 同款）；
  - 小米/catshare：`8B 零 + 2B 魔数 + 15B 名称`（25B）。
- `name_from_service_data()` 纯函数解析 + 单测；`decode_name()` 过滤控制字符，
  防止把魔数二进制误当名称。
- `scan_devices(duration, tx)` 开 6 秒发现会话：
  - `discover_devices_with_changes()` 拿 DeviceAdded/属性变化；
  - 按 MAC 去重、RSSI 降序排序、1s 限流推送 `Vec<FoundDevice>`；
  - UI channel 关闭或超时自动停。
- `FoundDevice { address, name, rssi }`，名称优先 ServiceData，其次 BlueZ 名。
- 新增 `scan-probe` 二进制便于真机调试。

### 16.2 真机验证（scan-probe 5 秒）

```
INFO [SCAN] 发现 MTA 设备（主服务 00003331-...）…
发现 2 台 MTA 设备：
  - 童炜的魅族 | 7B:CB:FA:19:5B:59 | -54 dBm
  - xiaomi5    | 53:9E:20:86:27:A7 | -60 dBm
```
连续多次推送结果一致，说明过滤/解析/去重/RSSI 全部正常。

### 16.3 新增 `mtapy-gtk::send_panel`（发送面板）

- `crates/mtapy-gtk/src/send_panel.rs`：`adw::ApplicationWindow` 任务面板，
  含 HeaderBar、ListBox（boxed-list）、StatusPage（发现中/无设备/失败/已选）、
  底部 [刷新][取消]。
- 设备行可点击（`ActionRow::set_activatable`），图标用
  `bluetooth-symbolic` / `go-next-symbolic`，副标题显示 MAC + RSSI。
- 刷新启动新一轮扫描（generation 计数作废旧轮结果），关闭窗口也让在途结果作废。
- 支持多种文件追加：`present()` 对已存在面板累加文件并去重。
- 选中设备 → `SendIntent { device, files }` 通过 `Ui::send_tx` channel 发出；
  当前传输层未接入，仅在日志打印并发一条"已选择发送设备"通知作为占位。

### 16.4 应用集成

- `gtk::Application` 改用 `gio::ApplicationFlags::HANDLES_OPEN` 构造，
  `connect_open` 接收文件管理器 `%F` 传来的 `GFile` 列表 → 打开面板。
- 注册 `app.send-files` 动作：`gtk::FileDialog::open_multiple` 作为备用入口
  （没有文件管理器传参时也能选文件）。
- `Ui` 新增 `send_panel: RefCell<Option<SendPanel>>` 和 `send_tx: Sender<SendIntent>`。

### 16.5 桌面入口

`io.github.mtalinux.MtaReceive.desktop.in` 更新：
- `Exec=@BIN@ %F`；`MimeType` 覆盖文本/图片/音视频/PDF/压缩包/octet-stream
  （用具体类型而非 `*`，`desktop-file-validate` 通过）；Keywords 加「发送」；
  `Actions=send;settings;open-folder;`，`[Desktop Action send] Name=使用 MTA 发送`。

注意：需重新运行 `install-user.sh` 才会把新 desktop 文件装到
`~/.local/share/applications` 并刷新数据库。

### 16.6 测试与构建

- `cargo test --workspace`：22 tests 全过（scan 3 个新单测 + 原 19 个）。
- `cargo build -p mtapy-gtk` 与 `cargo build -p mtapy-io --bin scan-probe` 均成功。
- 下一步（阶段 2）：wpa_cli P2P GO → 自签 TLS WSS 服务端 → ZIP_STORED 打包
  → 发送协议状态机 → 进度/完成通知。

### 16.7 修复：发送面板发现不了设备（tokio runtime 缺失）

用户实测截图：面板能打开（"发送到… · 1 个文件 32 KB"），但设备列表空白。

根因：`scan_devices()` 在 GTK 侧用 `glib::spawn_future_local` 直接 await，
而 bluer/dbus-tokio 与 `tokio::time` **必须有 tokio runtime 上下文**。
在无 runtime 的 GLib main context 里 future 静默失败，channel 直接关闭 → 空列表。
`scan-probe`（`#[tokio::main]`）正常，所以排查时对比两者才发现。

修复：
- `mtapy_io::scan` 新增 `spawn_scan(duration) -> Receiver<ScanMessage>`：
  内部起专用线程 + `tokio::runtime::Builder::new_current_thread().enable_all()`，
  与接收服务 `service::spawn` 的线程 + runtime 模式一致；
- `ScanMessage::{Devices, Failed}` 把列表和错误都送回 UI，失败不再静默；
- GTK `send_panel` 改为 `spawn_scan()` + `glib::spawn_future_local` 收消息；
- 顺手过滤本机自己的广播（`name == DEVICE_NAME`），避免本机同时广播+扫描时
  把自己列进设备列表。

验证（debug GUI，带文件参数，模拟文件管理器唤起）：
```
INFO [OPEN] 收到 1 个文件参数
INFO [SEND-PANEL] present: 1 个文件
INFO [SCAN] 发现 MTA 设备（主服务 00003331-...）…
INFO [SEND-PANEL] 收到扫描消息: Devices([童炜的魅族 -56dBm, xiaomi5 -68dBm])
INFO [SEND-PANEL] 列表更新: 2 台设备
```
设备名/RSSI 正确，持续每秒刷新。`cargo test --workspace` 22 tests 全过，
release 构建成功。

**需要用户操作**：本次沙箱不允许覆盖 `~/.local/bin/mta-receive`（只读文件系统），
请在真实终端重新运行 `./install-user.sh`，并安装新的 desktop 文件，
之后文件管理器右键唤起的就是修复后的版本。

### 16.8 用户确认

用户实测（重装新二进制后）：**可以看到设备了** ✅。
阶段 1（BLE 设备发现 + 发送面板）验收通过。

下一阶段待做：wpa_cli P2P GO → 自签 TLS WSS 服务端 + HTTPS `/download`
→ ZIP_STORED 打包 → 发送协议状态机 → 进度/完成通知。

---

## 17. 统一重命名为 mta-linux（2026-12-06）

用户决定：收发合一后 `mta-receive` 名字不合适，全部改成 `mta-linux`：
二进制、app id、desktop、D-Bus service、图标、配置目录，全部一起改。

### 17.1 改动清单

- 二进制 target 名：`mta-receive` → `mta-linux`（`mtapy-gtk/Cargo.toml`）。
- Application id / D-Bus 名：`io.github.mtalinux.MtaReceive` →
  `io.github.mtalinux.MtaLinux`（`lib.rs::APP_ID`、`tray.rs` 改用 `crate::APP_ID`）。
- 用户可见文案：应用名「MTA 接收」→「MTA 互传」（托盘、设置、通知、关于页）。
- 数据文件重命名：
  - `io.github.mtalinux.MtaLinux.desktop.in`（`Icon` 同步改）
  - `io.github.mtalinux.MtaLinux.service.in`（`Name` 同步改）
  - 图标 `mta-app-icon.svg` → `mta-linux-app-icon.svg`
- 配置目录：`~/.config/mta-receive` → `~/.config/mta-linux`，
  `load()` 启动时把旧 `config.json` 复制过来（新文件已存在则不覆盖），
  单测 `migrates_legacy_config_once` 覆盖复制/不覆盖两种情况。
- 自启：`set_autostart(true)` 时删除旧 app id 的 autostart desktop，
  避免新旧两个托盘并存；`Name=` 也改成「MTA 互传」。
- `install-user.sh`：装新名字，并 `rm -f` 清理旧二进制/旧 desktop/旧 service/
  旧图标/旧自启项；提示配置目录迁移。
- `run_gui.sh`：`BIN=.../mta-linux`。

### 17.2 验证

- `cargo test --workspace`：23 tests 全过（新增配置迁移单测）。
- `cargo build --release -p mtapy-gtk`：成功，`target/release/mta-linux`。
- `desktop-file-validate` 通过。
- 新 app id 带文件参数启动：
  `[OPEN] 收到 1 个文件参数` → 面板打开 → `[SEND-PANEL] 列表更新: 3 台设备`
  （全是真机，本机广播已被过滤）。
- 沙箱里 `~/.config` 只读，迁移逻辑用单测在 /tmp 验证；
  真实环境首次启动会自动把旧配置搬到 `~/.config/mta-linux`。

**需要用户操作**：重新运行 `./install-user.sh`（装新二进制和 desktop，清旧文件）。

---

## 18. 阶段 2：发送传输链路 + 默认隐藏启动（2026-12-06）

### 18.1 默认隐藏启动

- `run()` 不再根据 `--hidden` 决定是否弹设置窗口；**默认静默启动**，
  接收服务在托盘/后台运行。
- 新增 `--settings` 显式打开设置；`--hidden` 保留兼容（等同默认行为）。
- 自启 desktop 去掉 `--hidden`；菜单 [Desktop Action settings] 用 `--settings`。
- 删除不再使用的 `Ui.hidden` / `first_activate` 字段。

### 18.2 mtapy-core：发送协议状态机

- `protocol.rs` 新增 `SendRequest` 模型（对齐上游字段 taskId/senderId/
  senderName/fileName/mimeType/fileCount/totalSize/file），
  `version_action` / `send_request_action` / `status_of`。
- 新增 `sender.rs`：`SenderProtocol` 无 IO 状态机（Initial → SentVersion →
  SentRequest → WaitingDownload → Completed/Rejected/Failed），
  每步产出 `Step::{SendVersion,ReadyForRequest,SendRequest,WaitForDownload,
  Done,AckUnknown,Ignore}`；未知 action 回 ACK 不改状态。
- 12 个 core 单测（3 个发送侧新增）。

### 18.3 mtapy-io：加密 + 传输

- `crypto.rs`：P-256 ECDH（`p256` 0.14）+ AES-256-CTR（`aes`/`ctr` 0.10）
  + base64；IV 固定 `0102030405060708`；只加密 ssid/psk/mac，port 明文；
  对端无 key 时不加密（真机默认）。4 个单测含双方 ECDH 一致性。
- `wsframe.rs`：RFC6455 帧编解码抽成共享模块；`wss.rs` 改用共享实现。
- `sender_transport.rs`：自签证书（`rcgen`）+ rustls TLS server +
  WSS `/websocket` + HTTPS `/download`；ZIP_STORED 打包（CRC32 自实现，
  条目名 `{序号}/{文件名}`）；**端到端集成测试**：本地起服务 → TLS 客户端
  WS 握手 → versionNegotiation ACK → sendRequest ACK → HTTPS 下载 ZIP →
  status 完成，全链路通过。
- `ble_client.rs`：BLE central 读 CHAR_STATUS（DeviceInfo/公钥）、
  写 CHAR_P2P（P2pInfo，带前导字节兼容）。
- `p2p_go.rs`：wpa_cli P2P GO 建组（p2p_group_add → p2p_peers 等手机加入 →
  p2p_get_passphrase → 本机 IP）；P2P 未启用时给清晰错误。
- `scan.rs` 的帧辅助已迁到 `wsframe.rs`。

### 18.4 mtapy-sender：装配层

新 crate `mtapy-sender`，`service::run(SendJob)`：
1. P2P GO 建组并等手机加入；
2. BLE 连接收方、读 DeviceInfo、按 key 加密 P2pInfo 并写 CHAR_P2P；
3. 启动 WSS/HTTPS 服务（端口由 OS 分配）；
4. 进度/完成/拒绝/失败通过 `Event` channel 上报；
5. 结束后移除 P2P 组；`spawn()` 用独立线程 + tokio runtime（同接收服务）。

### 18.5 GTK 集成

- `Ui` 的 `send_tx` consumer 不再只打印占位：收到 `SendIntent` →
  `mtapy_sender::service::spawn()` → 用 `notify.rs` 新函数显示
  「正在发送 / 进度 / 完成 / 失败」通知（同一 id `mta-send`）。
- 发送面板选设备后真正开始发送流程。

### 18.6 验证

- `cargo test --workspace`：42 tests 全过（core 12 + gtk 7 + io 22 + sender 1）。
- `cargo build --release -p mtapy-gtk`：成功。
- WSS/HTTPS 端到端集成测试通过（本地模拟手机）。
- 默认隐藏启动：进程只打接收服务日志，无设置窗口路径。

**待真机验证**：P2P GO 建组（本机 wpa_supplicant 当前未启用 P2P，
`wpa_cli ping` 不通，需在真实环境以 p2p_disabled=0 启动）、
BLE 写凭据、手机下载与完成通知。

### 18.7 面板状态反馈

面板不再显示「传输链路将在下一步接入」占位文案；选择设备后显示
「正在建立 P2P 连接…」，之后由真实事件（准备 / 等待手机 / 进度 / 完成 / 失败）
逐条刷新。手机端调试采集功能已按用户要求彻底移除。

### 18.8 真机阻塞点（已被 18.9 的 AP fallback 解决）

本机 wpa_supplicant 的 `wpa_cli` 连不上，真 P2P GO 建组失败，
是发送在第一步卡住的原因。18.9 通过 NetworkManager AP fallback 绕过。

### 18.9 AP fallback：绕过网卡不支持 P2P 的限制

用户确认：`iw list` 的 Supported interface modes 只有
`IBSS/managed/AP/AP-VLAN/monitor`，**没有 P2P**。同时用户观察到
"手机间 P2P 热点在第三台手机 WiFi 列表里和普通 WiFi 没区别"。

关键结论（修正 §18.8 的过度悲观判断）：WiFi P2P GO 在无线层面就是
WPA2-AP，非 P2P 客户端可以连接（Stack Overflow / HackTricks 确认）。
所以不需要网卡支持 P2P 模式——用普通 AP 冒充 P2P GO 即可。

改动 `p2p_go.rs`：
- `start_group()` 先试真 P2P GO（`start_p2p_group`），失败则回退
  `start_ap_fallback()`（NetworkManager AP 模式，无需 hostapd）。
- AP SSID 格式 `DIRECT-XX-<主机名>`：本机实测 `DIRECT-255-HP-ProBook-4`，
  后缀从主机名 hash 得到，名字截 12 字符；PSK 随机 8 位。
- NM 配置：`mode=ap band=bg key-mgmt=wpa-psk ipv4.method=shared`，
  连接名 `mta-linux-ap`；`ipv4.method=shared` 让 NM 自己跑 DHCP。
- `stop_group()` 用 static `AP_ACTIVE` 判断清理 AP 还是 P2P 组。
- 等客户端：优先读 NM dnsmasq 租约文件；超时未连上不致命，
  让 BLE 写凭据后手机自己来连。
- 新增 `p2p-probe` 二进制调试用。

实测（p2p-probe 8s）：
```
WARN [P2P-GO] 真 P2P 建组失败，回退普通 AP: wpa_cli 无法连接…
INFO [AP] 用 NetworkManager 开热点（回退模式）…
INFO [AP] 热点已启动: DIRECT-255-HP-ProBook-4（PSK vyJsNuTM）
```
SSID 格式正确。`cargo test --workspace` 44 tests 全过，release 构建成功。

**待真机验证**：手机 CatShare 接收端是否会连这个普通 AP
（它可能被实现成只认 P2P peer）。若不行，再考虑让手机热点反向连接。

### 18.10 修复 BLE 连接失败 "target object was either not present or removed"

用户实测：选设备发送后报 `发送失败: the target object was either not present or removed`，
接收端无反应。用 `ble-probe` 复现定位：

- `dev.connect()` 返回 Ok，但 `dev.services()` 报 "GATT services have not
  been resolved for that Bluetooth device"；
- 注册 `dev.events()` 流后再连接，收到 `ServicesResolved(true)` 信号，
  `services()` 立刻正常，读到完整 DeviceInfo（含对端 ECDH 公钥）。

根因：bluer 的 `services()` 内部等 `ServicesResolved` D-Bus 信号，
若连接前没订阅 `dev.events()`，信号会被漏掉 → 服务永不解析 → 超时/对象消失。

修复 `ble_client::read_device_info()`：连接前先 `dev.events().await`
订阅并**保持 stream 存活**；连接后循环 `is_services_resolved()` +
`events.next()` 等待信号（15s 超时，带友好提示）。

真机验证（ble-probe）：
```
INFO [BLE-C] 已连接 67:79:33:A6:C2:32
INFO [BLE-C] CHAR_STATUS <- {"state":0,"key":"MFkw...","mac":"b2:e2:35:cd:56:a0","catShare":7}
INFO [BLE-C] CHAR_P2P -> {"freq":2412,"key":"MFkw...","mac":"uKpHE...","port":46321,
                          "psk":"66pO...","ssid":"ntEv..."}
WRITE OK
```
读 DeviceInfo + 写加密 P2pInfo 全链路通过。`cargo test --workspace` 42 tests
全过，release 构建成功。

### 18.11 修复端口不匹配 + BSSID 错误 + BLE 偶发对象消失

用户实测：手机不自动连热点，手动连上也没反应；面板显示
"正在建立 WIFI P2P 组…" → "发送失败: the target object was either not present or removed"。
状态文本表明跑的是旧二进制，但排查中又发现两个真实 bug：

1. **端口不匹配**：`free_port()` 分配端口后立即释放，写进 P2pInfo 给手机；
   但 `serve_session()` 用 `bind:0` 监听**另一个随机端口** → 手机连不上。
   修复：`SenderConfig` 加 `port` 字段，`serve_session()` 监听
   `bind:port`（即写入 P2pInfo 的那个端口）；集成测试同步改为预分配端口。
2. **P2pInfo.mac 错误**：写的是手机 peer MAC，但接收方按 BSSID 精确连热点，
   应该写 **GO/AP 自己的 BSSID**。修复：`p2p_go` 新增 `own_bssid()`，
   从 `ip -o link show dev <ifname>` 的 `link/ether` 取本机 MAC；
   AP fallback 的 `GroupInfo.mac` 改为它。删除不再用的 `first_dhcp_client()`。
3. **BLE 偶发对象消失**：BlueZ 设备对象在手机切换 WiFi 状态时可能被移除。
   `read_device_info()` 加 3 次重试（重连间隔 800ms），
   `read_device_info_once()` 保持 §18.10 的事件订阅修复。

`cargo test --workspace` 42 tests 全过，release 构建成功。
**下一步**：用户需重装新二进制再测；若仍不自动连热点，
问题在手机 CatShare 接收端是否接受普通 AP（非 P2P 网络）。

### 18.12 等待手机连接阶段的可观察性改进

用户实测：BLE 写凭据成功（面板显示"凭据已写入，等待手机连接 10.42.0.1:33163"），
但手机连上热点后没连 WSS，60s 后超时。说明问题在手机侧是否使用
BLE 写入的 P2pInfo 去连 WSS。

改动：
- WSS/HTTPS 监听地址由 `config.bind`（热点 IP）改为 `0.0.0.0:port`，
  避免绑定单 IP 导致手机落到 10.42.0.x 任一地址都连不上。
- accept 超时 60s → 120s；错误文案改为明确提示
  "手机需连上热点后由互传 App 连接本机 WSS，手动连 WiFi 不会自动触发"。
- 每个 TCP 连接尝试打日志 `[SEND] 收到 TCP 连接来自 <addr>`。
- 面板 `WaitingReceiver` 事件增加 ssid/psk，显示完整热点信息：
  "凭据已写入：WiFi DIRECT-XX-... 密码 xxxxxxxx，等待手机连接 IP:port…"，
  方便手动连接验证。

`cargo test --workspace` 43 tests 全过，release 构建成功。
**结论**：手动连热点不会触发 CatShare 的 WSS 连接——它只会处理自己
通过 BLE 收到的 P2pInfo。下一步需确认手机是否真的处理了我们写的
CHAR_P2P（真 P2P 网络类型校验可能拒绝普通 AP 的 SSID/PSK）。

### 18.13 修复 le-connection-abort-by-local：BLE 优先于 AP 启动

用户实测（新二进制）：`BLE 连接失败: le-connection-abort-by-local`。
根因：WiFi 网卡切到 AP 模式后，组合无线芯片（WiFi+BT 共享）中断 BLE 连接。

修复：把流程从「建 AP → BLE」改成「预生成凭据 → BLE 写入 → 启动 AP」：
- `p2p_go::prepare_ap()`：只生成 SSID/PSK/BSSID/IP，不启动热点；
- `p2p_go::activate_ap()`：用预生成的凭据真正启动 NM 热点；
- `start_ap_fallback()` 复用这两个函数（兼容 p2p-probe）；
- `mtapy-sender::run()` 重写顺序，BLE 阶段失败时不启动 AP、直接返回。
另外 `read_device_info()` 重试次数 3→4，每次重试前主动 `dev.disconnect()`
清理残留连接（le-connection-abort-by-local 的常见诱因），退避递增。

`cargo test --workspace` 43 tests 全过，release 构建成功。

### 18.14 修复 AP 被其它 WiFi 抢占 + IP 错误

用户实测面板显示 "等待手机连接 10.110.233.131:34693"，但手机手动连热点
仍无反应。排查发现 `wlp2s0` 实际连的是 `童炜的魅族21`（DHCP 拿到
10.110.233.131），是 **station 模式连着手机热点**——我们的 AP 在会话
期间被 NetworkManager 自动切走了，而且写进 P2pInfo 的 IP 是旧的 station IP。

修复：
- `activate_ap()`：设置 `connection.autoconnect=yes` +
  `autoconnect-priority=999`，并在启动 AP 前临时把其它 802-11-wireless
  连接的 autoconnect 关掉（`disable_other_wifi_autoconnect()`），
  结束时 `restore_wifi_autoconnect()` 恢复。
- `activate_ap()` 启动后等 `local_ip()` 变成 `10.42.x` 才返回。
- `prepare_ap()` 的 IP 固定写 `10.42.0.1`（NM shared 默认网关），
  不再读当时的旧 station IP。
- 集成测试端口分配加 100ms 缓冲，避免并发测试偶发端口冲突。

`cargo test --workspace` 43 tests 全过（连跑 3 次稳定），release 构建成功。

### 18.15 修正顺序竞态：AP 必须先于 BLE 写凭据启动

用户实测（IP 已正确 10.42.0.1）：手机连上热点后两端都没反应。
发现 §18.13 引入的顺序错误：

之前改成「预生成凭据 → 写 BLE → 启动 AP」，但协议规定手机收到
P2pInfo 后会**立即**按其中的 SSID/PSK 去连热点。此时 AP 还没启动，
手机连接失败就放弃了——这是"手动连热点也没反应"的直接原因。

修正为「生成凭据 → **启动 AP** → 等 3s 芯片稳定 → BLE 写凭据（带 4 次重试）→ WSS」。
保留 §18.13 的 BLE 重试（清理残留连接）来克服 WiFi 切 AP 时的
le-connection-abort-by-local。`read_device_info()` 的重试仍在。

`cargo test --workspace` 43 tests 全过，release 构建成功。

---

## 19. 放弃 AP fallback，改为 P2P 能力检测 + 明确提示（2026-12-07）

用户实测：AP 热点起来了、凭据写入了、IP 也正确（10.42.0.1），
但手机连上热点后始终不连 WSS 端口。结论：CatShare 接收端不接受
普通 AP 冒充 P2P GO 的方式，**放弃 AP fallback 路线**。

改动：
- `p2p_go.rs` 完全重写：
  - 新增 `supports_p2p()`：用 `iw list` 的 Supported interface modes
    检查是否含 `p2p`；本机（wlp2s0）检测为不支持，单测验证。
  - 新增 `unsupported_message()`：给用户看的明确提示
    「无线网卡 wlp2s0 不支持 WiFi P2P 模式，无法向手机发送文件。
     请用支持 P2P 的网卡（如 USB WiFi 网卡）后重试。」
  - `start_group()` 在不支持 P2P 时**直接返回错误**，不再回退 AP。
  - 删除所有 AP fallback 代码：prepare_ap / activate_ap /
    start_ap_fallback / disable_other_wifi_autoconnect / restore /
    random_direct_suffix / random_psk / NM 相关辅助函数。
  - 真 P2P 路径保留并修正：P2pInfo.mac 用 GO 组接口的 BSSID。
- `mtapy-sender::run()` 简化为 P2P-only 流程，
  建组失败即 `Event::Failed` + `Finished`，面板显示明确错误。
- 删除 `p2p-probe` 调试二进制（AP fallback 已不存在）。

`cargo test --workspace` 42 tests 全过，release 构建成功。

### 19.1 修正 P2P 检测误判（start_p2p_device）

用户实测：重装后 LEAK 走的不是"网卡不支持 P2P"提示，而是
`wpa_cli p2p_group_add 失败`，说明 `supports_p2p()` 返回了 true/None。

根因：`iw list` 后段 "software interface modes" 里有 `* start_p2p_device`，
旧的解析方式截取范围过宽，把它当成硬件 P2P 支持。

修复：抽出纯函数 `parse_iw_modes()`，只解析
`Supported interface modes:` 下面紧挨着的 `*` 列表，遇到第一个非 `*` 行即停。
新增两个单测：含 `start_p2p_device` 的软件段不算 P2P；真 `p2p` 模式算。
本机检测仍为不支持，4 个 p2p_go 单测全过。

### 19.2 前置检查前移到面板打开时 + iw 路径修复

用户要求：选择文件唤起发送面板时**立刻**检测 P2P 支持，不支持就直接
显示提示，不扫描设备、不进发送流程。

改动：
- `send_panel::present()` 打开面板时先调用 `supports_p2p("wlp2s0")`，
  不支持则 `panel.show_unsupported()`，跳过 `refresh()`（不启动 BLE 扫描）。
- `PanelState` 加 `blocked: Cell<bool>`：`show_unsupported()` 置位后
  `refresh()` 和 `show_status()` 都被屏蔽，避免提示被后续状态覆盖。
- 修复 `supports_p2p()` 找不到 `iw` 的问题：Debian 上 `iw` 在
  `/usr/sbin/iw` 不在 PATH，改为依次尝试 `iw` → `/usr/sbin/iw` → `/sbin/iw`。
  单测 `detects_current_card_without_p2p` 改为严格断言 `Some(false)`。

实测（debug GUI 带文件参数）：
```
INFO [SEND-PANEL] present: 1 个文件
WARN [SEND-PANEL] P2P 不可用: 无线网卡 wlp2s0 不支持 WiFi P2P 模式…
```
无 `[SCAN]` 日志，确认没有扫描设备。43 tests 全过，release 构建成功。
