### 魅族互传发送端是先创建P2P GO分组再将创建的分组连接凭据发送给接收端，还是先生成凭据，再按照凭据创建P2P GO分组？
##
**先创建组，再发送凭据。** 更精确地说：BLE 连接先建立，`createGroup` 随后异步发起，而写入凭据请求的线程会被强制阻塞，等待组对象就绪后才继续（最多 5 秒）。

## 时序（全部在 `LinkSenderService` 里）

| 步 | 动作 | 位置 |
|---|---|---|
| ① | 收到 `CMD connect`（what=3），`i3/b.b(p3/a)` → `connectGatt` | `LinkSenderService$j:93-110` |
| ② | `E(bit0 support5G)` → `createGroup` 申请 | `$j:118` |
| ③ | `HttpServerService.C(ctx)` 起 WSS/HTTP server | `$j:121` |
| ④ | `createGroup.onSuccess` → `H()` → `requestGroupInfo` | `$d.onSuccess` → `H()` |
| ⑤ | `onGroupInfoAvailable(group)` → `s = group` + `w.notifyAll()` | `LinkSenderService$b:358` |
| ⑥ | GATT 读到 0x9954 → `I(mac)` **阻塞等 ④⑤** | `I():823` |
| ⑦ | 从 `s` 读 `getPassphrase()` / `getNetworkName()` → 填 `BleWifiMsg` | `I():941-951` |
| ⑧ | 写 0x9953 | `i3/b:767` |

第 ⑥ 步等待组对象的实现在 `I()` 开头：

```
synchronized(w) {
    if (s == null) {
        log("等待Go创建");
        w.wait(5000);           // ← 最多等 5 秒
        log("Go创建成功");
    }
}
```

超时则只打印 `GO NOT READY YET!!! `，然后**照样往外写一个缺 ssid/psk 的 BleWifiMsg**（只剩 `id`，可能还有 `mac`/`freq`/`port`）。这是抓包里出现"空凭据帧"的来源。

## 凭据从哪来（两种，取决于 5G）

`F(Boolean support5G)` → `createGroup` 有两个分支：

```
if (!support5G && SDK_INT >= 29) {
    new WifiP2pConfig.Builder()
        .setGroupOperatingBand(1)          // 2.4G
        .setNetworkName("DIRECT-MEIZU-share")
        .setPassphrase("89876568")         // ← 硬编码！8 位
    createGroup(channel, config, listener)
} else {
    createGroup(channel, listener)         // 框架随机生成 SSID/passphrase
}
```

所以：

- **对端 bit0（5G 位）= 0 且系统 ≥ Android 10** → `ssid="DIRECT-MEIZU-share"`、`psk="89876568"` 固定不变，**跨设备可预测**
- 其余情况 → `DIRECT-xx-xxxxxx` + 随机 8 位 psk，由 wpa_supplicant 生成

无论哪种，`I()` 都是从**已建好的 `WifiP2pGroup` 对象**里读出来的，不是先算好再拿去建组。

## 三个附带坑

1. **重试会换凭据类型**：`E()` 里 `mCreateP2pTime ≤ 3` 时每 1 秒自投递 `what=4`，而 `$j` 的 what==4 调的是 `E(Boolean.TRUE)` —— 强传"支持 5G"，于是走**无 config** 分支。即：第一次用固定凭据失败重试时，会变成框架随机凭据。
2. **魅族 21 不写 `mac`**：`I()` 里 `x3/v.c()`（`ro.product.flyme.model`）以 `"M2421"` 开头时跳过 `setMac(group.getOwner().deviceAddress)`，字段 `b` 留空。
3. **port 有哨兵值**：静态 `D` 等于 `0x3FF`(1023) 时不写 `port` 键，否则写入 —— 接收端 WSS 连哪个端口取决于这个值和 `HttpServerService` 的赋值。

一句话总结：**组先建（凭据是组创建时由框架或硬编码配置产出），`I()` 等组就绪后把 `getNetworkName()`/`getPassphrase()` 读出来，经 BLE 明文写出，接收端再拿这对凭据去 `connect` 这个 GO 组。**