# 红米 vs 其他手机：向本机发文件的通信数据比对

比对对象：
- **红米**：童炜的 Redmi Note 11T Pro+（2026-12-09，失败）
- **其他手机**：童炜的 MEIZU 17（2026-12-08，capture_run1~4 共 4 次，全部成功）

本机：HP-ProBook-445R-G6-Debian，蓝牙 C0:B5:D7:59:0F:D0，WiFi wlp2s0 (RTL8822BE, downstream 驱动，支持 P2P)

---

## 一、端到端链路逐阶段对照

| 阶段 | 魅族 17（成功） | 红米 Note 11T Pro+（失败） | 差异判定 |
|---|---|---|---|
| ① 扫到本机 | ✅（启动接收服务后） | ✅（启动接收服务后） | 相同 |
| ② BLE 配对 | ✅ 自动 Agent 同意 | ⚠️ 需自动 Agent；无 Agent 时反复弹配对码 | 红米更依赖 Agent |
| ③ GATT-READ CHAR_STATUS | ✅ `{"state":0,"mac":"C0:B5:D7:59:0F:D0"}` | ✅ 完全相同 | **相同** |
| ④ GATT-WRITE CHAR_P2P | ✅ 收到 129 字节 | ✅ 收到 158 字节 | 红米多 29 字节 |
| ⑤ P2pInfo 解析 | ✅ 成功 | ✅ 成功 | 相同 |
| ⑥ 连 Wi-Fi P2P 热点 | ✅ 直连成功 7.1~7.2s，拿到 `192.168.49.131` | ❌ DHCP 超时 → `connection up 失败: 未找到 Wi-Fi 网络` → 5 次重试全失败 | **分岔点** |
| ⑦ GO 地址 | `192.168.49.1` | 未拿到（DHCP 无地址） | 不同 |
| ⑧ WSS 握手 | ✅ `101 Switching Protocols` | ❌ 未到达 | 红米卡在⑥ |
| ⑨ sendRequest / 下载 / 解包 / 保存 | ✅ 全通，保存 PNG | ❌ 未到达 | 红米卡在⑥ |

**结论：两条链路在 ①~⑤ 完全一致，红米唯独卡在 ⑥ 连接 P2P 热点。**

---

## 二、P2P 凭据（CHAR_P2P 写入内容）逐字段对照

魅族 17（4 次，示例 capture.log）：
```json
{"id":"137898b99b2b4ee","mac":"5e:00:10:92:ee:29","port":43163,
 "freq":5765,"ssid":"DIRECT-N9-童炜的MEIZU 17","psk":"G5JdoXz0"}
```

红米 Note 11T Pro+：
```json
{"id":"2920","mac":"66:ca:c4:6f:08:13","port":59474,
 "freq":2412,"ssid":"DIRECT-FnGrS7EpXgvWanCn","psk":"S5s0CiJHbZtatEG7",
 "G":1,"M":1,"P":2,"transfer_mode":0}
```

| 字段 | 魅族 17 | 红米 | 说明 |
|---|---|---|---|
| id | 16 位十六进制串 `137898b99b2b4ee` | 纯数字 `2920` | 格式不同，程序按字符串处理，无影响 |
| mac | `5e:00:10:92:ee:29` | `66:ca:c4:6f:08:13` | 均为 P2P GO 的 BSSID |
| port | 43163 / 42703 / 38119 / 41923 | 59474 | 随机端口，无影响 |
| **freq** | **5765（5GHz / ch149）** | **2412（2.4GHz / ch1）** | ⚠️ **核心差异** |
| ssid | `DIRECT-N9-...` / `DIRECT-dK-...` | `DIRECT-FnGrS7EpXgvWanCn` | 均为 DIRECT-*，格式一致 |
| psk | 8 位 `G5JdoXz0` | 16 位 `S5s0CiJHbZtatEG7` | 均为 WPA2-PSK |
| **G / M / P** | 无 | `1 / 1 / 2` | ⚠️ 红米独有字段 |
| **transfer_mode** | 无 | `0` | ⚠️ 红米独有字段 |

**三个实质性差异：**
1. **freq 频段不同：5765(5G) vs 2412(2.4G)**
2. **红米多出 G/M/P/transfer_mode 四个字段**（程序已归为"未知字段"，不影响解析）
3. id 格式不同（不影响）

---

## 三、失败点在 Wi-Fi 层的具体表现

### 魅族（成功）
```
[WIFI] 目标热点: DIRECT-N9-童炜的MEIZU 17（BSSID 5e:00:10:92:ee:29）
[WIFI] 无线接口: wlp2s0
[WIFI] 拿到地址: 192.168.49.131
[WIFI] GO 网关 = 192.168.49.1
[WIFI] 直连成功，耗时 7.1s
[PIPE] GO = 192.168.49.1:43163，开始 WSS
```

### 红米（失败）
```
[WIFI] 目标热点: DIRECT-FnGrS7EpXgvWanCn（BSSID 66:ca:c4:6f:08:13）
[WIFI] 无线接口: wlp2s0
（30s）[WIFI] connection up 超时/异常: nmcli 超时
[WIFI] 重试 1/5：SSID = DIRECT-GNCmrSm3OVanNbJ3（扫到 12 个网络）  ← SSID 变了！
（30s）[WIFI] connection up 失败: 未找到 Wi-Fi 网络
[WIFI] 重试 2/5：SSID = DIRECT-FnGrS7EpXgvWanCn（扫到 11 个网络）
（30s）[WIFI] connection up 失败: 未找到 Wi-Fi 网络
[WIFI] 重试 3/5、4/5、5/5 … 全部失败
```

`nmcli dev status`：`wlp2s0: connecting (getting IP configuration): mta-p2p`，`ip -4 addr` 无地址。

**两个现象：**
- 第一次 30s：`getting IP configuration` 卡住（关联上了但 DHCP 无响应）
- 后续重试：扫描到的 SSID 与凭据里的不一致（出现 `DIRECT-GNCmrSm3OVanNbJ3`），且报"未找到 Wi-Fi 网络"

---

## 四、根因分析

### 核心变量：频段 5GHz vs 2.4GHz

魅族把 P2P GO 建在 **5GHz(5765/ch149)**，红米建在 **2.4GHz(2412/ch1)**。

本机 RTL8822BE 在 2.4GHz 连 P2P 热点时出现异常：
- 关联阶段能完成（`getting IP configuration` 说明已关联、进入 DHCP）
- 但 DHCP 阶段拿不到 IP；且后续扫描出现 SSID 不匹配/找不到网络

这与项目 PROGRESS.md §18.15 里记录的"wlp2s0 连着别的 WiFi、需临时关 autoconnect"以及频段/信道切换问题属于同一类 2.4GHz 兼容性坑。魅族走 5GHz 恰好绕开了。

### 次要变量
- **红米多出的 G/M/P/transfer_mode 字段**：当前程序能容错（归入未知字段），不是失败原因，但说明两家厂商的 P2pInfo 报文格式有扩展差异，值得记录。
- **配对 Agent**：红米需要自动 Agent 才能走完配对（魅族这次也是靠自动 Agent）；正式 `mta-linux` 服务没注册 Agent，只有 `capture` 模式有——这是另一个待修点（已单独在《配对排查报告》里记录）。
- **id 格式**：红米用纯数字 `2920`，魅族用十六进制串——程序按字符串处理，无影响。

---

## 五、结论与建议

1. **红米与魅族的 BLE/GATT 交互完全一致**，问题不在配对协议、不在 GATT 特征、不在 P2pInfo 解析。
2. **唯一实质分岔是 Wi-Fi P2P 频段**：魅族 5GHz 成功，红米 2.4GHz 失败。本机 RTL8822BE 在 2.4GHz 的 P2P 关联/DHCP 有兼容性问题。
3. 建议修复方向（按优先级）：
   - **让本机支持/强制 5GHz 连接 P2P 热点**（若手机 GO 在 5GHz）；红米 GO 在 2.4GHz 时需确认本机在该信道 DHCP 是否正常，可手动 `nmcli con up mta-p2p` + 抓 DHCP 包验证。
   - 排查 2.4GHz 下 `wlp2s0` 关联后 DHCP 无响应的原因（可尝试 `nmcli` 指定 `802-11-wireless.band`/`channel`，或换 DHCP 客户端/静态 IP）。
   - 检查是否有其它 WiFi 连接抢占 wlp2s0（PROGRESS §18.14 的 autoconnect 处理），确保连 P2P 时网卡独占。
   - 正式服务补上自动配对 Agent（复用 `capture` 模式的 `register_capture_agent`）。
4. **数据可用性**：两个手机的 P2pInfo 都是明文（无 `key` 字段），`transfer_mode=0`；红米独有的 G/M/P 字段建议问项目作者确认语义，可能是新版互传协议的 band/channel 提示（G=1? M=1? P=2?），若其中含频段信息，或许能用来优化连接策略。

---

## 附：原始日志位置
- 魅族成功样本：`capture.log`、`capture_run1.log`~`capture_run4.log`（工作区根目录）
- 红米本次：`bt-pair-debug/redmi_capture.log`（本次采集）、《配对排查报告.md》
- 红米上次 job 流数据：本文件第二节已抄录关键字段
