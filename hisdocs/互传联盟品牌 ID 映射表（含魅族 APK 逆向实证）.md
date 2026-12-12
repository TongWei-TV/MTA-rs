# 互传联盟品牌 ID 映射表（含魅族 APK 逆向实证）

> 结论先说：**公开渠道没有官方完整表**，但把厂商自己的互传 App 拆开，能拿到"编号区间 → 厂商/图标"的判定表。目前有两份可核对的实证：CatShare 的逆向实现（8 个单值），以及魅族 Flyme「蓝牙分享 5\.0\.30」与「魅族互传 6\.1\.14」的内置判定函数（覆盖 10–19 / 20–29 / 30–39 / 41–45 / 50–59 / 70–75 / 80–89 / 100–109 / 110–119，并对 11 与 31 单独特判）。仍然拿不到的是「ID → 品牌名字符串」这种表——没有一个已知实现里存在它。
> 
> 

## 1\. 编码位置

品牌位不在 payload 里，而在 **6 字节 service data（AD type 0x16）的 UUID 字段**：

```text
UUID = 0000 XX YY -0000-1000-8000-00805f9b34fb
             ↑  ↑
             |  └─ brand：厂商标识，1 字节，自报
             └──── flags：能力位
                    bit0 = 支持 5GHz 频段直连
                    bit1 = 支持加密（ECDH + AES/CTR）
                    bit2～bit7 = 未定义，接收端不读
```

空中字节序是小端，所以抓包看到的是 `YY XX`：只有 5G 的老实现（魅族 17 装的 5\.0\.30）是 `0x0132`、空中 `32 01`；5G \+ 加密（魅族 21 装的 6\.1\.14）是 `0x0332`、空中 `32 03`。

判定前提收敛成两条：payload 必须 6 字节，低字节落在已知品牌段（10–119，或特殊值 `0x00` / `0xFF`）。高字节只认 bit0、bit1，其余位一律忽略——某些实现会置 bit3、bit4（例如 `0x1B1E` 的高字节 `0x1B`），对结论没有影响。高字节 `0x3C` 的 `0x3CBA` 依旧排除，因为它的低字节 `0xBA` 不落在任何已知段内。

## 2\. 解包实证：魅族「蓝牙分享」5\.0\.30 与「魅族互传」6\.1\.14

两个版本同一个包名 `com.meizu.share`：5\.0\.30（应用名 Bluetooth Share，minSdk 28 / targetSdk 34）取自魅族 17；6\.1\.14（应用名 Meizu Share，targetSdk 35）取自魅族 21。都是 Flyme 的分享组件（含 `BleGattServerService`、`LinkSenderService`、`mutual.*` 互传界面），未加固、未 odex，dex 可直接反编译。两版协议骨架一致，差别只在能力位与是否启用加密。

### 2\.1 它自己报的品牌是 50

编码器：5\.0\.30 在 `com.meizu.flyme.policy.sdk.b30.a()`，6\.1\.14 在 `x3.n.a()`；UUID 都由两个硬编码字节拼出：

```java
// 5.0.30  —— com.meizu.flyme.policy.sdk.b30.a()
byte[] bArr = {0x01, 0x32};           // flags=0x01（仅 5G），brand=0x32=50

// 6.1.14  —— x3.n.a()
public static final byte e() { return (byte) 3; }
byte[] bArr = {e(), 50};              // flags=0x03（5G + 加密），brand=50
String.format("0000%s-0000-1000-8000-00805f9b34fb", hex(bArr))
```

分别对应 `00000132-…`（空中 `32 01`）与 `00000332-…`（空中 `32 03`）。品牌号 50 与 CatShare 表里"50 = 魅族"一致，属于独立第二来源的交叉验证；实测抓到的 `0x0332` 正是 6\.1\.14 这一版发出的。

### 2\.2 高字节到底是哪两位

6\.1\.14 把高字节当能力位解析，而代码里只有两个谓词，没有第三种位定义：

```java
public static final boolean g(int i) { return ((i & 255) & 1) == 1; }   // bit0
public static final boolean f(int i) { return ((i & 255) & 2) == 2; }   // bit1
```

位义由 `p3.a.toString()` 直接给出：`BlePublishInfo(support5G=…, isEncryption=…, device=…)`，即 bit0 = 支持 5GHz 直连、bit1 = 支持加密。

bit0 的实际用途是选 Wi\-Fi Direct 建组频段（见 `LinkSenderService.F()`）：对端声明支持 5GHz 时用默认配置（频段 AUTO，可落 5GHz，速率更高）；不支持则强制 2\.4GHz 并把 SSID、密码写死。

```java
if (support5G) {
    createGroup(channel, defaultConfig);                 // 频段 AUTO
} else {
    new WifiP2pConfig.Builder()
        .setGroupOperatingBand(1)                        // 1 = 2.4GHz
        .setNetworkName("DIRECT-MEIZU-share")
        .setPassphrase("89876568");
}
```

bit1 的用途是决定入网参数走不走加密（见 `i3.b.onCharacteristicRead`）：对端声明支持加密时，读到 `0x9954` 里的 EC 公钥就做 ECDH\-P256 派生共享密钥，用 AES/CTR（IV 固定 `"0102030405060708"`）加密后写 `0x9953`，密文再 Base64；不支持就明文直写。这套与 CatShare 完全同款。

要注意 `e()` 恒返回 3，也就是说魅族自家设备现在一律声明"5G \+ 加密"，这个位是能力声明，不代表本次传输真的会加密——真实是否加密仍取决于握手时对端是否给出可用的公钥。

### 2\.3 接收端的品牌判定函数

扫描到对端后，`MutualSendingActivity.n0()/o0()` 遍历 service data：

- 长度 \> 26 的帧当作**名字帧**（27 字节，`new String(data, 10, 15).trim()`）；

- 其余帧取 key（UUID 字符串）按 `-` 切开：6\.1\.14 先取 `substring(4, 6)` 得到高字节、解析两个能力位，再取 `substring(6)` 得到品牌号；5\.0\.30 只取后者，完全不看高字节；

- 再交给 `com.meizu.flyme.policy.sdk.o8.b(int)`：

```java
public static int b(int i) {          // brand id -> 设备类型
    if (i >= 10 && i <= 19) return i == 11 ? 6 : 3;   // 11 realme，其余 OPPO
    if (i >= 20 && i <= 29) return 2;                 // vivo
    if (i >= 30 && i <= 39) return i == 31 ? 7 : 1;   // 31 Redmi，其余 Xiaomi
    if (i >= 41 && i <= 45) return 4;                 // OnePlus
    if (i >= 50 && i <= 59) return 0;                 // Meizu
    if (i >= 70 && i <= 75) return 8;                 // Samsung
    if (i >= 80 && i <= 89) return 10;                // 未配图标
    if (i >= 100 && i <= 109) return 11;              // 未配图标
    if (i >= 110 && i <= 119) return 9;               // 未配图标
    return -1;
}
```

两版在这一步的差别：5\.0\.30 只认品牌号，高字节被丢弃（`0x011E` 与 `0x001E` 结果相同）；6\.1\.14 额外把 bit0 / bit1 存进 `BlePublishInfo`，供后面选频段和加密使用。`0x00` 在两版里都落到 `-1`，与"未声明厂商"的语义吻合。

设备类型再经 `y20.f(int)` 映射到图标：

|类型|图标资源|品牌|
|---|---|---|
|0|`device_meizu`|魅族|
|1|`device_xiaomi`|小米|
|2|`device_vivo`|vivo|
|3|`device_oppo`|OPPO|
|4|`device_oneplus`|一加|
|5|`device_heisai`|黑鲨（**图标在，但 ****`o8.b()`**** 从不返回 5**，只在测试构造的假设备列表里出现）|
|6|`device_realme`|realme|
|7|`device_redmi`|Redmi|
|8|`device_samsung`|三星|
|9 / 10 / 11|`device_default`|未知归属，占位图标|

### 2\.4 它的广播结构（与常见实现不同）

- Service UUID：`00003331-0000-1000-8000-008123456789`（基址不是 `…00805f9b34fb`，与 CatShare 的 `ADV_SERVICE_UUID` 逐字一致）

- Service data ①（主广播）：UUID `0x0132`（5\.0\.30）/ `0x0332`（6\.1\.14）的**品牌帧**，6 字节 = 设备 UUID 字符串前 6 个 hex 字符的 ASCII

- Service data ②（scan response）：UUID `0x0100` 的**名字帧**，27 字节 = 10 字节 UUID 片段 \+ 设备名（≤15 字节）\+ 尾字节 `0x01`

- GATT 服务：`0x9955`，特征 `0x9954`（读写，状态）、`0x9953`（通知\+写，入网参数）——与 CatShare 的 `SERVICE_UUID` / `CHAR_STATUS_UUID` / `CHAR_P2P_UUID` 逐个对上

也就是说：**两版都没有 ****`0x3333`****/****`0x3334`**** 身份串**，品牌只靠"6 字节品牌帧 \+ 名字帧"两条 service data 表达。

## 3\. 单值映射（已被实证的 9 条）

|十进制|十六进制|UUID（裸 / 5G / 5G\+加密）|空中字节（裸 / 5G / 5G\+加密）|厂商|
|---|---|---|---|---|
|10|0x0A|`0x000A` / `0x010A` / `0x030A`|`0A 00` / `0A 01` / `0A 03`|OPPO|
|11|0x0B|`0x000B` / `0x010B` / `0x030B`|`0B 00` / `0B 01` / `0B 03`|realme|
|20|0x14|`0x0014` / `0x0114` / `0x0314`|`14 00` / `14 01` / `14 03`|vivo|
|30|0x1E|`0x001E` / `0x011E` / `0x031E`|`1E 00` / `1E 01` / `1E 03`|小米|
|31|0x1F|`0x001F` / `0x011F` / `0x031F`|`1F 00` / `1F 01` / `1F 03`|Redmi（魅族 APK 特判）|
|41|0x29|`0x0029` / `0x0129` / `0x0329`|`29 00` / `29 01` / `29 03`|一加|
|50|0x32|`0x0032` / `0x0132` / `0x0332`|`32 00` / `32 01` / `32 03`|魅族|
|70|0x46|`0x0046` / `0x0146` / `0x0346`|`46 00` / `46 01` / `46 03`|三星|
|100|0x64|`0x0064` / `0x0164` / `0x0364`|`64 00` / `64 01` / `64 03`|联想（仅 CatShare 给出名字）|

## 4\. 编号区间（两处实现交叉）

|区间|归属|依据|
|---|---|---|
|10–19|OPPO 家族，11 = realme|两处一致；魅族对 11 单独配 realme 图标|
|20–29|vivo 家族|两处一致|
|30–39|小米家族，31 = Redmi|两处都认此段为小米；31 只有魅族实现单独标出 Redmi 图标|
|41–45|一加|两处一致|
|50–59|魅族|两处一致|
|60–69|**两处实现都未分配**（返回未知）|此前"中兴/努比亚"属空白推测，现有代码不支持|
|70–75|三星|两处一致|
|80–89|独立段，归属未知（魅族承认存在，但不配图标）|魅族 `o8.b()`|
|90–99|**两处实现都未分配**|此前"海信/TCL/蔚来"推测被证伪|
|100–109|独立段，名称存疑：CatShare 称联想，魅族只当"未知"|CatShare 给名、魅族不给图标|
|110–119|独立段，归属未知（仅魅族实现承认）|魅族 `o8.b()`，本次新发现|

6\.1\.14 里相关类改了名，但逻辑一致：编码器是 `x3.n`，判定函数是 `i3.f.b()`，与 5\.0\.30 的 `b30` / `o8.b()` 逐条对得上（含 11 → realme、31 → Redmi、110–119 → 9）。

## 5\. 仍然拿不到的

- **ID → 品牌名字符串**：没有哪个实现在 dex/资源里放这张表。魅族 APK 里搜不到 `xiaomi`/`oppo` 之类字面量，只有图标资源名 `device_xiaomi` 等；APP 文案也只写"支持魅族、小米、Redmi、OPPO、vivo"。

- **80–89 / 100–109 / 110–119 的真实厂商**：只能确认"这些段是合法品牌段"，没有任何实现写名字，要补只能抓包 \+ 借用官方支持列表反推。

- **黑鲨的品牌号**：图标存在（`device_heisai`）但编号缺失，判定函数里没有返回 5 的路径，说明线上黑鲨很可能报的是小米段（30–39），该图标是从未触发的遗留资源。

- `assets/supplierconfig.json` 只是空壳模板（`{"supplier":{"vivo":{},"xiaomi":{},"huawei":{},"oppo":{}}}`），不含任何编号数据。

## 6\. 两条特殊值

|值|含义|依据|
|---|---|---|
|`0x00`（例如 6 字节的 `0x0100`，与魅族 27 字节名字帧同号不同包）|未声明厂商。类原生 ROM、第三方实现常留空，扫描端显示"未知"|魅族 `o8.b()` 落 \-1；CatShare 返回 null|
|`0xFF`（如 `0x01FF`）|CatShare 自占，用于伪装成"联盟成员"被手机发现|CatShare `GattServerService`|

## 7\. 自行补齐的方法（一机一值）

1. 打开对应品牌手机的"互传/分享"开关，保持亮屏。

2. nRF Connect 扫描，展开该设备的 **Service Data**，找 6 字节、UUID 形如 `0000 0x YY` 的那条（高字节可能是 `0x00` / `0x01` / `0x03`，也可能带未定义位），记低字节。

3. 或导出 NekoDrop 蓝牙诊断：`SD[0x01XX](6B,5G=…,brand=…)`。

4. 或 `adb logcat` 过滤魅族 APK 的日志：`uuidStr … uuidArray[0] … deviceType …`（本 APK 在 `MutualSendingActivity` 里把解析结果直接打出来了）。

## 8\. 注意

- 品牌是**自报**字段，无签名，可伪造；扫描端显示"小米/OPPO"只是信任对方声明。

- 名字帧的 UUID 各家不同：魅族 `0x0100`、CatShare `0xFFFF`、小米 `0xFDAA`（SIG 成员服务表里登记给 Xiaomi Inc\. 的正式号），payload 都是 27 字节、末字节 `0x01`。接收端只能按长度（\>26 字节）分支，按 UUID 匹配会漏；只看主广播不看 scan response 会漏设备，被动扫描更是一条都拿不到。

- 高字节是能力位而非单一 5G 标记：bit0 = 支持 5GHz 直连（对端据此选 2\.4GHz 还是 AUTO 建组），bit1 = 支持加密；6\.1\.14 起魅族固定发 `0x03`。判 5GHz 用 `flag & 0x01`，判加密用 `flag & 0x02`。

- 传统广播全结构共享 31 字节，扩展广播才到 1650 字节。

## 附：配套文件

- `互传联盟品牌ID映射表.csv` —— 机器可读版，`confidence` 取值：`verified` / `verified-range` / `inferred` / `unassigned` / `speculative`。

> （注：部分内容由豆包工作 AI 生成）
