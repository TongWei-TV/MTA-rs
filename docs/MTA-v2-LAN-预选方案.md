# MTA v2 LAN 预选方案（基于 nekodrop 实现研究）

> 状态：**预选方案 / 尚未实现**
> 调研日期：2026-12-07 ~ 2026-12-08
> 参考项目：`https://github.com/zheznanohana/nekodrop`（`app/client/MtaEngine.cs`，2342 行）
> 目的：为「网卡不支持 P2P 模式时走普通 IPv4 局域网」提供一条可落地的技术路线。

---

## 0. 背景与结论摘要

MTA-Linux 当前实现的是经典 MTA v1 / CatShare 流程：BLE GATT（服务 `9955`，特征 `9954` 只读 / `9953` 只写）→ 交换 `P2pInfo{ssid, psk, mac, port, freq}` → 电脑建 P2P GO 或加入手机的 `DIRECT-*` 热点 → WSS/HTTPS 传输。

`PROGRESS.md §18.9–19` 记录了本机的硬阻塞：`wlp2s0` 不支持 P2P 模式，普通 AP 冒充 P2P GO 时手机连上热点但不连 WSS（CatShare 接收端不接受普通 AP），因此发送链路被明确禁用。

nekodrop 从 v2.3.3 起实现了另一条路线，正式名称为 **MTA v2 over LAN**：

- **不需要 P2P、不建组、没有 ssid/psk/P2pInfo**；
- 双方必须在**同一个已有局域网**（普通 Wi‑Fi 或网线）；
- **BLE 只做控制面**（发现、ECDH 密钥交换、传递对方 LAN IP 和端口）；
- 文件数据走**同网段的 WSS 信令 + HTTPS `/download` 拉模式**；
- 实测支持 OPPO / 一加 / 真我双向互传（小米澎湃 OS 广播 v1，只能发现不能发）。

**结论**：v2 LAN 路线能绕开 P2P 网卡限制，但 BLE 层与 v1 完全不兼容，本质是新增一条平行协议栈，不是改参数。可以先接收后发送，分阶段实现。

---

## 1. nekodrop MTA v2 实现详解

所有行号均指 `app/client/MtaEngine.cs`（除非另有说明）。

### 1.1 总体分层

```
BLE（控制面）
  ├─ 广播/扫描：8881（PC 接收广播）、3333/3334（PC 发送扫描手机）、v1 3331（只发现）
  └─ GATT 9999：9898/9897 读公钥，9896 写握手与 LAN 路由，9895 notify 状态
        │  ECDH P-256 → AES-128-CBC 加密敏感字段
        ▼
WSS + HTTPS（数据面，同一 LAN）
  ├─ wss://<对方IP>:<port>/websocket   信令
  └─ https://<对方IP>:<port>/download?taskId=...   ZIP_STORED 文件流
```

### 1.2 BLE 发现

#### PC 作为接收方（手机 → PC）

`StartReceiverAsync()`（:588-711）：

- 广播 `0x8881`（`IsDiscoverable=true, IsConnectable=true`），仅用于被发现；
- 广播 `0x9999`（`IsDiscoverable=false, IsConnectable=true`），作为 GATT 服务。

`0x9999` 特征：

| UUID | 属性 | 作用 |
|---|---|---|
| `9898` | Read | `{"state":0/1,"key":<ECDH公钥SPKI-Base64>,"version":"10014","isFast":0,"pv":4}` |
| `9896` | Write \| WriteWithoutResponse | 手机写握手包 + LAN 路由 offer |
| `9895` | Notify | PC 回 `"ready"` / `"6"` / `"cancel"` / `wlan_accept` JSON |
| `9984` | Notify | 占位 |
| `9998` | Read | 返回空 |

`9898` 的 `key` 由 `RefreshRxKey()`（:729-748）生成，`state=1` 表示忙（已有会话）。

#### PC 作为发送方（PC → 手机）

`StartScanner()`（:274-312）：Active 扫描 + Extended Advertising，4 秒周期 `PrunePeers()`（Peer TTL 14 s）。

`OnAdvertisementReceived()`（:336-444）只解析 AD Type `0x16`（Service Data）：

- **`0x3333`**：≥14 字节 ASCII 身份串，`Parse3333()`（:563-577）格式 `<12位hex>-r|sr-...-11-<flags>`；`flags & 0x18 == 0x08 → OPPO`、`== 0x10 → realme`，`flags & 0x02 → tablet`。
- **`0x3334`**：UTF-8 设备名。

必须同时有名字才入库。ColorOS 会把 12 位 hex 掩码成 `000000000000` 且 RPA 每 5–15 秒轮换，稳定 ID 用 `mta11:<hex>`，掩码后用 `SHA256(小写名|kind)` 前 6 字节兜底（:385-399）。

> **广播里没有 IP**。IP 由 GATT `9896` 写传递（见 1.3）。

#### MTA v1 兼容发现（仅发现，不传输）

`UuidAdv3331 = 00003331-0000-1000-8000-008123456789`（注意 base UUID 非标准），`ProbeV1Async()`（:452-531）：RSSI ≥ −75 才探测，每地址每 2 分钟一次，连 GATT `9955` 读 `9954` 得 `{"state":N,"mac":"..."}`，标 `ReceiveOnly=true`、`protocol="mta1"`，`SendFiles()` 直接拒绝（:243-248）。

> 这里的 v1 是 OPPO 系旧广播，**不是小米**。小米互传在 nekodrop 里是独立引擎（mDNS + Lyra + KCP）。

### 1.3 连接建立：ECDH + GATT 下发 LAN 地址

#### 密钥派生（:825-828、:1255-1260、:1658-1685）

```
双方各自生成 ECDH P-256 临时密钥对
公钥 → SubjectPublicKeyInfo → Base64，放 "key" 字段
shared = DeriveRawSecretAgreement(peer.PublicKey)
aesKey = ASCII(Base64(shared))[0..16]   ← 非 SHA/HKDF，直接取 Base64 字符串前 16 字符
AES-128-CBC / PKCS7，固定 IV = ASCII("0102030405060708")，Base64 输出
```

#### PC 发送（谁发文件谁是 TLS 服务器）

`RunSendV2Async()`（:1219-1498）：

1. `PickLocalIpv4(null)` 选本机 LAN IP（:1718-1754）：跳过 Loopback/Tunnel/Hyper-V/VMware/VirtualBox/WSL、169.254、非私网；优先有默认网关或名为 `nekodrop` 的网卡；有 peerHint 时按掩码选同网段。
2. `BindLanListener` 优先绑定 **38771–38779**（:56、:1695-1708），全占用才随机端口。
3. 连手机 BLE，读 `9897` 拿公钥做 ECDH。
4. 写 `9896` 握手包：`{key, version:Enc("10014"), pv:4, isFast:0, number, type, device_name, random_code}`（:1436-1449）。
5. **blind LAN offer**（:1453-1473）：每 1.5 秒写一次 `{"wlan":"wlan","ip":Enc(localIp),"port":Enc(boundPort)}`，最多 30 次，直到手机连上 `/websocket`。注释说明这是为绕过 WinRT 缺失 9898 CCCD。
6. 手机作为客户端连 PC 的 WSS。

#### PC 接收（手机是 TLS 服务器）

`OnRxWrite9896()`（:789-926）分两段：

1. 带 `key` 的握手：解析公钥 + 加密的 `device_name/vender/device_type/number`，可选 `ip` hint → 建 `ReceiveSession`，Notify `"6"`，触发 `IncomingHandshake` 事件（供 Relay 预热），8 秒未开始下载则过期。
2. 路由 offer：解密 `ip`/`port`，校验 `IsPrivateIpv4`（10/8、172.16-31、192.168），`PickLocalIpv4(host)` 找同网段 IP，找不到就 Notify `"cancel"`；有 `wlan` 字段则回 `{"wlan":"wlan","wlan_accept":true,"ip":Enc(本地IP)}`（:908-917）；随后 PC 作客户端连 `wss://{host}:{port}/websocket`。

> **没有 LAN vs P2P 判断**：`wlan` 只是"WLAN 路径"协商标记，无 else 分支建组。无 LAN 时直接报 `mta.err.noLan`。

### 1.4 传输协议

#### 消息格式与握手序列

UTF-8 WebSocket 文本帧，`kind:index:action?JSON`（`ParseWire`，:1823-1830）：

```
[Server] action:0:wlanBandwidth?{}
[Client] ack:0:wlanBandwidth?{"speed":"10.00"}   ← ColorOS 约 1 秒内不发就关连接
[Server] action:1:versionNegotiation?{"versions":[1],"version":1}
[Client] ack:1:versionNegotiation?{"version":1,"threadLimit":1}
[Server] action:2:sendRequest?{id,senderId,senderName,fileName,fileCount,number,totalSize,mimeType,wlan:true}
[Client] ack:2:sendRequest                        ← 用户同意后
[Client] GET /download?taskId=...
[Client] action:100:status?{taskId,id,type:1|2|3,reason:...}
[Server] ack:100:status
```

- `status.type`：1 成功 / 2 失败 / 3 拒绝。
- 服务端 3.5 秒兜底强发 `versionNegotiation`（:1329-1337）。
- 与 v1 差异：v2 多 `wlanBandwidth` + UDP 测速阶段；发送方由服务端主动发 `versionNegotiation`（v1 是接收方发），`threadLimit` 从 5 变 1。

#### UDP 带宽探测

接收端在 `port+1` 绑 `UdpClient`（:902-904）；发送端 WS 连上后发 360 个 1400 字节 UDP 包到 `remoteIp:(boundPort+1)`（:1305-1321）；速率填进 `wlanBandwidth` ack 的 `speed`（:1788-1808）。

#### TLS / 路径 / ZIP

- 自签 ECDSA P-256 / CN=NekoDrop（:1687-1693），TLS 1.2/1.3，客户端 `RemoteCertificateValidationCallback => true` **完全不校验证书**，信任靠 BLE + ECDH。
- 路径只有 `/websocket`（需 `sec-websocket-key`）和 `/download?taskId=`（taskId 不符 403），其余 404。
- ZIP：单个 `ZIP_STORED`（method=0），**无应用层分片**，一条 HTTPS 响应流推完。
  - 发送侧 `ZipStoredPlan`（:2084-2273）：零临时文件、双 256 KiB 缓冲重叠磁盘读与 TLS 写、Slicing-by-8 CRC32、支持 ZIP64。
  - 接收侧 `TryStreamUnpackStoredZipAsync()`（:1964-2055）：边下边解，`.part` 临时文件原子改名，缩略图 HTTPS 拉取有严格 SSRF 校验。

#### 性能常量

TCP 优先端口 38771–38779（UDP `port+1`）；`NoDelay=true`、发送缓冲 1 MiB；WS 帧缓冲 64 KiB、单帧上限 256 KiB；ZIP 块 256 KiB ×2；Peer TTL 14 s；会话 8 s 过期、用户确认 45 s、发送总超时 10 min。`SetRadioYield()`（:185-217）在 AirDrop 传输时暂停 MTA 的 BLE 扫描/广播，避免 combo 网卡 BT-Coex 抢占。

### 1.5 关键结论

1. BLE 广播**不含 IP**；IP/端口经 GATT 9896 用 ECDH 派生的 AES 密钥加密传递。
2. 全程强制同 LAN（私网 IPv4 校验 + 同网段选网卡），**无 P2P 建组代码**。
3. 谁发文件谁是 WSS/HTTPS 服务器；TCP 38771–38779；ZIP_STORED 单流。
4. v1/v2 双栈：v2 完整收发，v1 只发现不能发。
5. mtapy/CatShare 仅被致谢为 v1 BLE 身份参考，仓库无 CatShare 代码。

官方描述佐证：[README](https://github.com/zheznanohana/nekodrop)、[CHANGELOG v2.3.3](https://github.com/zheznanohana/nekodrop/blob/main/CHANGELOG.md)、[Android-and-LocalSend wiki](https://github.com/zheznanohana/nekodrop/blob/main/docs/wiki/Android-and-LocalSend.md)。

---

## 2. 与 MTA-Linux 现状的对比

| 维度 | MTA-Linux（v1 / CatShare） | nekodrop MTA v2 |
|---|---|---|
| 网络 | 必须 P2P GO（`p2p_group_add`）或连手机 `DIRECT-*` 热点 | **同一普通 LAN/Wi‑Fi，无 P2P** |
| BLE 广播 | 服务 `3331` + ServiceData `0132/0100`（或 `01ff/ffff`） | 广播 `8881`；扫描 `3333`(身份)/`3334`(名称) |
| GATT 服务 | `9955` | `9999` |
| 特征 | `9954` 读状态、`9953` 写 P2pInfo | `9898/9897` 读公钥、`9896` 写握手+IP、`9895` notify、`9984`、`9998` |
| 凭据 | `P2pInfo{ssid,psk,mac,port,freq}` | `{ip,port}`（AES 加密），**无 MAC** |
| 加密 | ECDH → AES-256-**CTR**，仅加密 ssid/psk/mac | ECDH → `Base64(shared)[:16]` → AES-128-**CBC**，加密所有敏感字段 |
| WSS 握手 | 手机发 versionNegotiation，threadLimit=5 | 服务端发 wlanBandwidth + UDP 测速，再 versionNegotiation，threadLimit=1 |
| ZIP | 全内存 `zip_store` | 流式 ZIP_STORED + ZIP64 + Slicing-by-8 CRC32 |
| 双栈 | 无 | v2 完整收发 + v1 只读发现 |

**BLE 层完全不兼容**：v2 手机不会读 `9954`/写 `9953`，v1 手机不认 `9999/9896`。须新增平行协议栈，旧 v1 接收链路可保留。

---

## 3. 预选实现方案

### 3.1 模块清单

建议新增 `*_v2` 模块与 v1 并存，由配置/自动探测选择，不原地替换。

| 层 | 新增/改造 | 内容 | 风险点 |
|---|---|---|---|
| `mta-linux-core` | `constants.rs` 扩展 | v2 UUID：`8881/9999/9898/9897/9896/9895/9984/9998`、扫描 `3333/3334`；端口 `38771..38779`、UDP `port+1` | 避免与 v1 `3331` 混淆 |
| `mta-linux-core` | `protocol.rs` / `sender.rs` / 新 `receiver_v2.rs` | wlanBandwidth ACK 主动发（带 speed）、versionNegotiation threadLimit=1、v2 sendRequest 字段（无 `file[]`，有 `number/wlan`）、status type 1/2/3、计数从 100 起 | v2 状态机与 v1 "收方只应答"语义不同 |
| `mta-linux-io` | **新 `crypto_v2.rs`** | P-256 ECDH → `base64(shared)[..16]` → AES-128-CBC/PKCS7，IV `b"0102030405060708"` | 与 .NET `Convert.ToBase64String` 必须逐字节一致；写向量测试 |
| `mta-linux-io` | **新 `gatt_v2.rs`**（peripheral） | bluer 导出 9999（9898/9897 read、9896 write、9895 notify、9984、9998）与 8881 广播；处理 `"ready"`、`"6"`、`wlan_accept`、`cancel` | BlueZ 两个广播实例并存可能触发 `PROGRESS.md:125-141` 的实例上限问题 |
| `mta-linux-io` | **新 `ble_client_v2.rs`**（central） | 扫描 3333/3334、RPA 稳定 ID（SHA256 名字\|kind）、品牌位解析；连 9999 读 9897、写 9896（含盲写 LAN offer 循环） | ColorOS 掩码 `000000000000`；`PROGRESS.md §18.10` 的 `ServicesResolved` 事件订阅坑可复用 |
| `mta-linux-io` | **新 `lan.rs`** | 枚举非虚拟 UP 网卡，按对端 IP + 掩码选同子网地址，排除 APIPA/WSL/Hyper-V 等，对应 `PickLocalIpv4/IsPrivateIpv4` | 多网卡/VPN 选错 IP 是高频故障；无 LAN 时须明确提示 |
| `mta-linux-io` | `wsframe.rs` 复用 + **新 `wss_v2.rs`** | 客户端：主动 `ack:0:wlanBandwidth`、UDP 突发测速、versionNegotiation、下载、status；服务端：`/websocket` + `/download`、sendRequest、盲 offer 触发 | UDP 包必须打到 `port+1`；手机 1 秒内没收到 wlanBandwidth ACK 会关连接 |
| `mta-linux-io` | 新 `zip_stream.rs` / 复用 `zip_store` | 接收：流式 ZIP_STORED 落地（前缀/CRC/ZIP64/坏中央目录兜底）；发送：现有 `zip_store` 可用，建议改流式 | 大文件 ZIP64；文件名清理沿用 `sanitize/unique_path` |
| `mta-linux-io` | `p2p_go.rs` 保留但降级 | v2 路径不调用 `start_group`；P2P 检测仅用于 v1 发送 | 不要在 v2 LAN 模式弹"网卡不支持 P2P" |
| `mta-linux-sender` | `service.rs` 改造 | 新增 `SendMode::{P2p, LanV2}`；P2P 不可用 → LAN v2 自动降级；装配顺序改为选 LAN IP → BLE → ECDH → WSS server → 9896 init + 盲 offer → 会话 | 流程与现有"先建 P2P 组"完全不同；UI 文案要重写 |
| `mta-linux-receiver` | `service.rs` 改造 | 同时维护 v1 GATT(9955) 与 v2 GATT(9999/8881) 注册/广播生命周期；按 v1/v2 分流到 `wss::handle_p2p_with` 或 `wss_v2::run_session` | 双广播实例/蓝牙重启重注册（`PROGRESS.md:865-934`）需统一管理 |
| `mta-linux-gtk` | `send_panel.rs` / 设置 | P2P 不支持时不再 `show_unsupported()` 直接终止，改为提示"将走 LAN v2，请确认同网"；显示 LAN IP / 协议标签 / 速度 | 用户须理解"同一 Wi‑Fi"新前提 |

### 3.2 分阶段路线

#### 阶段 0：协议取证与离线仿真（1–2 天，无需新硬件）

1. 抓 OPPO/一加/真我 v2 手机广播：确认 `3333/3334` 长度、身份串格式、品牌位、RPA 周期；确认是否发 `8881/9999`。可移植 `ScanDiagnosticsAsync` 的脱敏报告思路（MtaEngine.cs:1507-1640）。
2. 用假的 WSS 服务验证：PC 连手机 WSS、UDP `port+1` 突发是否可达、防火墙是否需放行 38771–38779。
3. `crypto_v2` 向量测试：用 .NET 生成的样本反解，确保 `base64(shared)[..16]` 逐字节一致。
4. **真机验证**：借一台 v2 手机抓一次广播（仅只读）。

#### 阶段 1：v2 接收（手机 → PC，2–4 天）

1. `gatt_v2.rs`：注册 9999/8881；9896 收握手 → ECDH → AES-128-CBC 解密 → notify `"6"` → 收加密 `wlan/ip/port` → 回 `wlan_accept`。
2. `wss_v2::run_session`：连 `wss://host:port/websocket` → **主动发 `ack:0:wlanBandwidth?{"speed":...}`** → 版本协商 → sendRequest → 用户确认（复用 `SessionCtl`）→ HTTPS `/download` → 流式 ZIP_STORED 落地 → `action:100:status` type 1/3。
3. 与 v1 接收服务并存，统一广播/GATT 注册生命周期。
4. **必须真机验证**：① 手机是否认可 BlueZ 的 GATT 属性与 notify 时序；② 手机是否 1 秒内要求 wlanBandwidth ACK；③ 自签证书是否被接受；④ 双栈广播并存是否导致 bluetoothd 重启；⑤ OPPO/一加/真我各一台。

#### 阶段 2：v2 发送（PC → 手机，LAN fallback 主路径，3–5 天）

1. `ble_client_v2.rs`：3333/3334 扫描 + 稳定 ID + 品牌位；连 9999 读 9897 公钥。
2. `lan.rs` 选 IP；绑定 38771..38779；`rcgen` 自签 + rustls server 复用 `sender_transport.rs`；WSS server 发 `action:0:wlanBandwidth`、UDP 突发到手机 `port+1`、版本协商、sendRequest、流式 ZIP、status。
3. 9896 写 init payload，再盲写 `{"wlan":"wlan","ip":…,"port":…}`（1.5s × 30）直到手机连 WSS。
4. `mta-linux-sender::run` 改为 P2P 不可用 → LAN v2 自动降级；保留 P2P 给 v1 设备。
5. **必须真机验证**：① 手机互传接收界面接受"普通 LAN IP + 端口"；② 盲写 9896 的频率/次数是否够；③ ZIP 中央目录/编码兼容性（`PROGRESS.md:477-509` 的教训）；④ 并发约 2 MB/s 是否可接受；⑤ 防火墙（TCP + UDP port+1）。

#### 阶段 3：产品化与 UI（2–3 天）

- 设置项：「发送模式 自动/P2P/LAN v2」「允许 LAN v2 接收」；发送面板改为"P2P 不支持 → 同网提示并走 LAN"。
- 防火墙自动配置（仿 nekodrop 38771–38779 规则）；RSSI 低时停止探测/扫描；BLE `SetRadioYield` 类似机制。
- **必须真机验证**：真实网络（AP 隔离、访客网、双网卡、VPN/代理、WSL 虚拟网卡）下网卡选择；长时间稳定性（广播泄漏/重连）。

#### 阶段 4：兼容性与双栈收尾（持续）

- v1 只发广播手机（蔚来等）的 `mta1` 只读发现移植，与 v1 接收链路合并展示。
- 品牌覆盖扩展（vivo/荣耀待实测）；脱敏 BLE 诊断导出。
- 安全审查：`RemoteCertificateValidationCallback => true` 仅适用于可信 LAN，UI 明示风险。

### 3.3 可行性判断

- **可行性：中高**。v2 不要求 P2P 网卡，正好命中当前阻塞；现有 WSS 状态机、wsframe、TLS、ZIP、通知桥接约 50–60% 可复用。
- **工作量定位**：不是 patch，而是新增一条平行协议栈，核心新增 5 个模块（`crypto_v2/gatt_v2/ble_client_v2/lan/wss_v2`）+ core/sender/receiver/gtk 改造；预计约 1–2 周工程时间（不含真机调试）。
- **最大不确定性**不是代码，而是：① 目标手机是否与 PC 同 LAN 且无 AP 隔离；② 9896 盲写/9895 notify 时序是否被具体 ColorOS 版本接受；③ BlueZ 下 v1/v2 双广播共存。这三项必须先真机验证，再决定"v2 完全替代 v1 发送"还是"v1/v2 按设备自动选择"。
- **取舍建议**：优先 v2 接收（复用已跑通的 v1 接收 UI/筛选路径，风险最低），v2 发送作为第二阶段 LAN fallback。

---

## 4. 开放问题

1. 目标机型清单里哪些是 MTA v2（OPPO/一加/真我）、哪些是 v1（小米/蔚来）？需要实机抓包确认。
2. 手机端是否真的接受"普通 LAN IP + 端口"作为 WSS 地址（nekodrop 实测可以，但本机机型未知）？
3. BlueZ 下 9955 与 9999/8881 双 GATT 应用能否同时导出并广播？`PROGRESS.md:125-141` 记录过实例上限问题。
4. `9896` 盲写是 Windows 特有的 workaround（WinRT 无 CCCD）；BlueZ 有 CCCD，是否还需要盲写、频率多少，需真机验证。
5. 单卡并发模式下 PC → Android 约 2 MB/s（nekodrop 文档），是否可接受？

---

## 5. 参考来源

- nekodrop 仓库：https://github.com/zheznanohana/nekodrop
  - `app/client/MtaEngine.cs`（核心实现，2342 行）
  - `docs/wiki/Android-and-LocalSend.md`
  - `CHANGELOG.md` v2.3.3（"MTA v2 over LAN"）
- 本项目：`PROGRESS.md §18.9–19`（AP fallback 失败与 P2P 检测）、`实现说明书.md`（v1 协议分析）
- est/mtapy（v1/CatShare 参考）：https://github.com/est/mtapy
- 互传联盟官方定位（P2P 标准）：https://baike.baidu.com/item/互传联盟/23691123

> 本文档仅为预选方案记录。所有代码细节以 nekodrop 仓库当前 `main` 分支为准；实现前需重新核对行号与字段。
