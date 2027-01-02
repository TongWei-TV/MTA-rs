# 待办 / 已完成记录（2026-12-06）

## 📌 待办（2026-12-27）

- [ ] **尝试使用标准方法：已有凭据 Join-a-Group** —— 当前接收端 `mta-rs/crates/mta-rs-io/src/wifi.rs:50-79,98-174` 只用 `nmcli` 普通 STA profile（且硬写 `802-11-wireless.bssid` + `hidden yes`），未用 wpa_supplicant 的 P2P 协议（`p2p_connect`/`p2p_prov_disc`）。目标是探索在已有 GO 的 SSID+PSK（及 P2P Device Address）时，走标准 P2P Join-a-Group 路径连接发送端 GO，替代/兜底当前硬锁 BSSID 的 STA 连接，解决红米 `66:ca:c4:6f:08:13`（P2P Device Address，非 group BSSID）导致的 `未找到 Wi-Fi 网络`。需要验证 wpa_supplicant P2P client 实例如何与现有 GO helper、NetworkManager 共存（或统一接管），以及如何复用已有凭据而不触发 WPS/PIN 交互。

## 📌 2026-12-25 TODO 记录：红米 Note 11T Pro+ 扫描/发送问题更正

- 用户记录："红米 Note 11T Pro+ 扫描/发送问题，实际修复内容有误，实际做的对应扫描不到红米的修复全撤回了，实测红米手机重启之后扫描正常，我判断大概率是红米手机的问题，不是项目识别方法的问题。"
- 结论：**扫描不到红米**与项目识别方法无关，大概率是红米手机自身状态问题（重启即恢复）；此前为绕过该现象引入的识别/放宽方案（`fcc0`+`fdaa` 备用识别、私有 UUID 补充识别、去掉 9955 依赖等）均属误判下的无效改动，已全部撤回（代码核查：`mta-rs/crates/mta-rs-io/src/scan.rs` 与 `mta-rs/crates/mta-rs-core/src/constants.rs` 均无相关残留）。
- 区分：**发送方向**的 `P2pInfo.mac` c0 修复与凭据 1→0 重发已真机验证成功，属有效修复，不在撤回范围；本更正只针对"扫描不到红米"的识别方法结论。
- `TODO.md` 内相关历史章节已就地标注更正（第 127、297、307、319 行起始各节），保留原文仅供追溯，不再作为项目结论。

## ✅ 已完成

- [x] 应用图标换成用户 SVG：白底蓝字 `#2b65ec`，圆角。
- [x] 托盘图标：正常蓝底白字、异常灰底白字 `#77767b`，均圆角。
- [x] 托盘改用内嵌 ARGB `IconPixmap`（22/48px），不再依赖图标主题缓存。
- [x] `install-user.sh` 安装新应用图标；每次都增量构建 release。
- [x] 默认下载目录 `<XDG下载>/MTAShare`（本机 `~/下载/MTAShare`）。
- [x] 启动 / 改设置 / 落盘前自动创建目录。
- [x] 旧配置 `~/下载` → `~/下载/MTAShare` 自动迁移。
- [x] 迁移与托盘颜色单测；workspace 16 tests 全过。

## ✅ 已验证

- [x] 应用菜单图标 / 通知图标为新 logo。
- [x] 托盘正常蓝、异常灰；`ActiveInstances=1` 时 `Status=Active`。
- [x] 旧配置升级后目录变 `~/下载/MTAShare`，目录自动创建。

## ✅ 已验证

- [x] 蓝牙被 GNOME 软阻塞时，托盘「蓝牙被软阻塞」，服务等待不退出。
- [x] 通知/托盘「解锁蓝牙」通过 GNOME session D-Bus 解除，无需 root；
      实测 soft 1→0、Powered on、ActiveInstances=1。
- [x] 蓝牙状态过渡（off-enabling）等真正 on 后再注册广播。

## ✅ 文件发送 · 阶段 1（设备发现 + 发送面板）

- [x] `mtapy-io::scan`：BLE central 按主服务 `00003331` 过滤，
      兼容魅族/小米两种 ServiceData 名称布局，RSSI 排序，去重推送。
- [x] `scan-probe` 真机验证：发现 2 台设备（童炜的魅族 -54dBm、xiaomi5 -60dBm）。
- [x] `mtapy-gtk::send_panel`：文件参数唤起、设备列表、刷新/取消、选中反馈。
- [x] `MtaReceive.desktop`：加 `%F`、`MimeType=*`、[Desktop Action send]，
      文件管理器右键「使用 MTA 发送」。
- [x] `app.send-files` 备用动作（文件选择框）。
- [x] `SendIntent` channel 预留给后续传输层（P2P GO / WSS）。
- [x] workspace `cargo test --workspace` 全过（22 tests）。
- [x] 修复面板发现不了设备：`spawn_scan` 起专用线程 + tokio runtime，
      实测 GUI 进程收到 2 台设备（童炜的魅族 -56dBm、xiaomi5 -68dBm）。
- [x] 过滤本机广播，避免把自己列为设备。

## ✅ 真机验证记录

- [x] 真机发文件：接收/拒绝、进度、完成通知。
- [x] 文件管理器右键「使用 MTA 发送」唤起发送面板（需重装 desktop 文件）。
- [x] 真机 BLE 扫描结果在发送面板中的显示（scan-probe 已验证底层）。

## ✅ 发送阶段 2（已实现，待真机验证）

- [x] 应用启动默认 hidden；`--settings` 显式开设置；`--hidden` 兼容保留。
- [x] `mtapy-core::sender` 发送状态机 + sendRequest 模型（12 core tests）。
- [x] `mtapy-io::crypto` ECDH P-256 + AES-256-CTR + base64（4 tests）。
- [x] `mtapy-io::sender_transport` 自签 TLS + WSS/HTTPS + ZIP_STORED
      （端到端集成测试通过）。
- [x] `mtapy-io::ble_client` 读 CHAR_STATUS / 写 CHAR_P2P。
- [x] `mtapy-io::p2p_go` wpa_cli P2P GO 建组。
- [x] `mtapy-sender` crate 装配层 + GTK 发送进度通知。
- [x] workspace 42 tests 全过；release 构建成功。

## ✅ 待真机验证

- [x] BLE 写 P2pInfo 凭据 → 手机连上 WSS → 下载 ZIP → status 完成。
- [x] 发送进度/完成通知的实际显示。
- [x] P2P 能力检测：选设备发送时若网卡不支持 P2P，直接提示并退出
      （AP fallback 已放弃：手机不接受普通 AP 冒充 P2P GO）。

## ✅ 重命名 mta-linux（2026-12-06）

- [x] 二进制 / app id / desktop / D-Bus service / 图标 / 配置目录全部改为 mta-linux。
- [x] 旧配置 `~/.config/mta-receive/config.json` 自动迁移到 `mta-linux`（不覆盖新配置）。
- [x] install-user.sh 清理旧版安装痕迹；自启项去重。
- [x] 23 tests 全过；release 构建成功；desktop-file-validate 通过。
- [x] 新 app id 实测：文件唤起面板，发现 3 台真机设备。

## 操作

```sh
pkill -f "$HOME/.local/bin/mta-linux" 2>/dev/null || true
cd ~/DSH-Tauri/MTA-LINUX/mtapy-rs && ./install-user.sh
```

## ✅ 已修：红米 Note 11T Pro+ 传文件卡一半（2026-12-15 二次修复，已真机验证成功）

### 问题现象
- 红米向本机发 jpg（`Screenshot_2026-12-14-23-42-45-911_..._1.jpg`，totalSize=554821），本机进度条卡住、手机端发送进度也卡在一半，最终失败，文件未落盘。
- 任务 taskId=14709，发送方 `童炜的Redmi Note 11T Pro+`；证据在 `/home/television/mta-linux.log:142-159`。

### 根因（两端同一个问题）
- 数据其实已全部到齐：本机 body 收到 555163 字节 ≈ 554821 + 342 字节 chunk 帧开销；约 6 秒传完，恰在 23:58:37 WiFi 掉线瞬间完成。
- 本机 `http_get` 在 chunked 模式不解析终止块，傻等 TCP close（`got==0`）；红米响应头**没有 `content-length`、没有 `connection: close`**（对比魅族成功案例两者都有），WiFi 掉线后收不到 EOF → `read()` 阻塞 180s → 超时判失败 → 只发 `type:2`，没保存。
- 手机端"进度卡一半"是因为字节早已发完、在等本机成功确认 `type:1`，而确认一直没来（最后收到的是失败 type:2）。
- 进度条不动的连带原因：无 `content-length` → `total=0` → `pct` 恒 0、decile 不递增。

### 修复方案（2026-12-15 已实施，3 处）
- [x] `mtapy-rs/crates/mtapy-io/src/wss.rs` `http_get`：读循环每块用 `decode_chunked(&body).is_ok()` 检测真实终止块，收齐即结束，不再傻等 EOF/TCP close。用完整解码而非裸搜 `0\r\n\r\n`，避免二进制数据里恰好出现该字节序列导致误判截断。
- [x] `http_get` 加 `expected_total: u64` 参数（来自 sendRequest 的 `totalSize`），无 `content-length` 时兜底进度分母并上报 100%，修复进度条不动。
- [x] ~~`wss.rs` 成功确认逻辑放宽（解出文件数<expected 仍回 type:1）~~ **已撤销**：真机日志证实这是投机补丁；真因是 `files_of` 解析不到红米的平铺字段，放宽成功确认会让真·部分传输误报成功，属垃圾方法，已回退。

### 二次修复（2026-12-15 晚，真机日志定位到真因）
- 用户反馈"传了几次，最后一次成功"，日志 `/home/television/mta-linux.log:254-317`：
  - 上次 chunked 修复生效：`chunked 数据收齐（解到终止块）`，body 555159 字节、解压出 554821 字节文件（与 `totalSize=554821` 一致），**文件完整落盘**。
  - 但仍回 `type:2`：`[ERR] 文件未收齐: 1/0` —— `expected_count=0`。
- **真因**：`protocol.rs::files_of()` 只读 payload 的 `file[]` 数组；魅族发 `file[]`，红米只发平铺 `fileName`/`fileCount`/`totalSize`/`mimeType`（日志 :254 可见无 `file` 字段）→ `metas` 空 → `expected_count=0` → 文件收齐仍判 1/0 失败。
- [x] **在责任层修复** `mtapy-rs/crates/mtapy-core/src/protocol.rs::files_of()`：只读平铺 `fileName`/`fileCount`/`totalSize`/`mimeType` 构造单个 `FileEntry`，**不解析 `file[]` 数组**（用户 21:39 定稿："没必要单文件匹配，totalSize 足够了，不要再解 file 数组字段了"）。多文件（fileCount>1）时 `totalSize` 是总和、不能当单文件大小 → size 置 0。
- [x] **分母用权威 `fileCount`**（用户 21:01 指出 payload 里有 `fileCount`）：`wss.rs:794` 原用 `metas.len()`（依赖 `files_of()`，修前为 0）；改为优先读 payload 的 `fileCount`（日志里 `数量=Some(1)` 一直有值），缺字段才回退 `metas.len()`。这样预期文件数不再依赖文件条目解析是否成功。
- [x] **字节级收齐校验用 `totalSize`**（用户 21:09/21:11 确认"收完/收齐就用 fileCount + totalSize 两个字段"）：日志四组会话证实 `totalSize` = 解压后各文件字节数之和（红米单 554821、魅族单 858720、红米双 554821+10865=565686、魅族双 530583+858720=1389303），但不等于 chunked 解码后 zip 字节数（那是容器开销 + HTTP framing）。`wss.rs` 成功确认条件改为 `received_count == expected_count && received_bytes == total_size`；遍历落盘文件 `metadata.len()` 求和，`total_size=0` 时跳过字节校验。加 `[CAP][CHECK]` 日志打印两者比对。未用 chunked 解码字节数作基准（需扣 ZIP 容器开销，没必要）。
- [x] **用户 21:20 两点反馈修正**：
  1. 术语混淆：日志"chunked 数据收齐（解到终止块）"改"chunked 传输结束（解到终止块），停止读取（不再等 TCP close；数据是否收齐由 fileCount + totalSize 判定）"——chunked 终止块只管传输层读完，收齐判定仍靠 fileCount + totalSize。
  2. 假"大小不符"：日志红米双文件 `[ZIP] 解出 2 个文件，其中 1 个大小不符`，但 `totalSize` 与字节和相等。根因 `files_of` 平铺、fileCount>1 时把 `totalSize`(总和) 强加给单条目 → mismatch_count 报假不符。修：`protocol.rs::files_of` 在 fileCount>1 时 size 置 0（未知）。
- [x] **用户 21:39 定稿：取消单文件匹配**：`wss.rs` 曾加 `per_file_ok`（按 `file[]` 里每个 size 做大小多重集比对）；用户明确"没必要单文件匹配，totalSize 足够了，不要再解 file 数组字段了" → 已撤销整段，`wss.rs` 不再解析 `file[]`，`files_of` 也删掉 `file[]` 解析分支。成功条件最终为 `文件数==fileCount && 字节和==totalSize`。清理 `wss.rs` 里从 `fileName##` 重建 metas 的死代码。
- [x] `wss.rs` 撤销投机补丁（见上），根因修复后 1==1 正常走 `type:1` 成功确认。
- [x] 加单测 `files_of_uses_flat_fields_only`（红米平铺：单文件 size=totalSize；多文件 size=0）。
- 编译验证：`cargo build -p mtapy-core --offline`、`-p mtapy-io --offline` 均通过（环境：CARGO_HOME=项目内 .cargo，PKG_CONFIG_PATH=项目内 .pkgconfig；整 workspace 因缺 GTK pango/cairo 系统库无法在此沙箱编译）。未跑测试（AGENTS.md 约束）。

### 边界 / 规范
- 本机日志无手机 App 内部进度状态，"手机在等确认"为协议推断；"数据全部到达"是硬数据。
- 遵守 investigate-first + AGENTS.md：诊断阶段未改代码；修复只改上述责任层，未跑测试（cargo test 需用户明确允许）。
- **真机已验证**：用户反馈传了几次、最后一次成功；日志确认文件完整落盘（554821 字节 = totalSize），此前失败仅是误判 type:2。二次修复后 `files_of` 正确解析红米字段，将回 type:1 成功确认。

## ✅ 已修：capability 误报"网卡或能力发生变化"（2026-12-15 晚）
- 现象：日志 `21:14:34 [CAP] 网卡或能力发生变化（flags 0x03 → 0x03），更新记录并触发广播重配` —— flags 没变却报变化。
- 根因：`capability.rs::compare()` 用整个 `CapabilityRecord` 的 `==`，其中 `NicInfo.mac` 参与比对；rtw_8822be 驱动每次初始化随机化 MAC（记录 `7a:65:40:24:d6:f0` → 当前 `42:43:42:c8:fe:85`），其余字段全一致 → 判 Changed，日志只打 flags 掩盖了真正差异。
- [x] 修：`compare()` 忽略 `mac`，只按 version/flags/ifname/driver/modalias/supports_5g 判定；仅 MAC 变化时返回 `Unchanged`（不重配广播）。`refresh()` 时用 `update_noise_only()` 把最新 MAC 写回记录但不触发重配。保持 `compare()` 纯函数无副作用。
- [x] 单测 `compare_detects_nic_and_capability_changes` 更新：仅 MAC 变化 → `Unchanged` + `!needs_adv_refresh()`。
- 编译验证：`cargo +stable build -p mtapy-io --offline` 通过。

## ✅ 已收口：红米 Note 11T Pro+ 扫描/发送问题（2026-12-15 记录；修复见 P2pInfo.mac；2026-12-25 更正）

> **2026-12-25 用户实测更正（扫描不到红米）**：之前为"扫描不到红米"做的所有识别/放宽修复（`fcc0`+`fdaa` 备用识别、私有 UUID 补充识别、去掉 9955 依赖等）**实际内容有误，已全部撤回**；实测红米手机重启后扫描正常，用户判断大概率是**红米手机自身问题**，不是本项目识别方法的问题。以下为历史记录，其中扫描相关"根因/修复"结论不再作为项目结论，仅保留供追溯；红米发送方向的 `P2pInfo.mac` c0 修复与凭据重发修复仍有效（见后文真机验证）。

### 问题现象
- 本机打开发送面板选设备时，列表里没有红米，只有魅族。
- 证据 `/home/television/mta-linux.log:160-186`：00:16 扫描只出现 2 个地址
  （`65:0B:F4:81:6A:58`、`4F:92:6F:F5:DB:5E`），两者 ServiceData 完全相同：
  - UUID `00000100` 的 27B 名字帧：`ascii="277bb645d4................."`（10B 设备 ID `277bb645d4` + 15B 名字"童炜的魅族" UTF-8）；
  - UUID `00000332` 的 6B 品牌帧：`ascii="733c24"`，brand=50=魅族。
- 两个地址设备 ID 相同 → `scan.rs:325-327` 按 id 去重合并成 1 台 → `[SEND-PANEL] 列表更新: 1 台设备`。全程无红米广播。

### 抓包结论（2026-12-15 已验证，根因确认）
用 `dbus` Python 脚本 `mtapy-rs/capture_adv.py` 订阅 BlueZ `ObjectManager` 抓到红米原始广播（btmon 需 root、sudo 不可用，故走 D-Bus）：
- 红米 `FC:D9:08:90:93:4A` / `童炜的Redmi Note 11T Pro+` **确实在广播**，RSSI -50 dBm，信号很强。
- 其 Service UUIDs：`00001800/1801/1849/184c/1855`、`00009955`、`0000fcc0`、`0000fdaa` —— **没有 `00003331`**！
- 其 ServiceData：
  - `0000ffff-...` = `00000000000000002920e7aba5e7829ce79a845265646d69200901`（小米/catshare 布局，含 UTF-8 `...Redmi ` 名字）；
  - `00001b1e-...` = `292000000000`（6B 品牌帧）；
  - `0000fdaa-...` = `830cf3e7aba5e7829ce79a845265646d6920834e6f7465203131ff`（含 `Note 11`）。
- 魅族广播则带 `00003331-...` 主服务 → 命中 `is_mta_uuids` 硬门槛 → 能被发现。
- **对照实验铁证**：`MTA_ADV_SERVICE_UUID=0xfdaa ./target/release/scan-probe 12` → 立刻发现 2 台（红米 `童炜的Redmi` -50dBm + 魅族）；默认 UUID 只发现 1 台魅族。确认 `scan.rs:122-125` 的硬门槛把红米过滤掉了。

### 根因（2026-12-15 晚修订，依据拆包文档纠正早期结论）
早期"红米完全不发 `00003331`"的结论**不准确**。`hisdocs/小米互传广播.md:90-98` 证实小米与魅族发同一套 MTA 结构：`00003331-0000-1000-8000-008123456789` ADV + 品牌帧 + SCAN_RSP 名字帧。抓到的红米数据用文档一对照全部对得上：`00001b1e`=`292000000000` 是 6B 品牌帧（brand=0x1e=30→项目映射"小米"、flags=0x1b 低两位=5G+加密，文档第 17/48 行明确以此为例）；`0000ffff`=`0000000000000000`+`2920`+`童炜的Redmi `+`01` 是 27B SCAN_RSP 名字帧（8B 零+2B ID+15B 名字+1B 标志，文档第 56-63 行）。项目 `brand_from_uuid_str` / `name_from_service_data` 本就按小米布局实现。真正卡点在发现阶段：`scan.rs:290-294` 的 `DiscoveryFilter.uuids` 和 `scan.rs:123-125` 的 `is_mta_uuids` 只认 `00003331`；红米 MTA 广播受状态门控（`v1/a.v()` 三个反条件、`l==true` 时重复请求被静默丢弃、空闲降频 1000ms，文档第 95/168 行），扫描窗口内没拿到带 `00003331` 的 ADV → 被过滤。

### 后续结论（2026-12-19；2026-12-25 更正，本项不再作为待办）
- **备用识别已全部撤回（2026-12-25 更正）**：为"扫描不到红米"做的 `fcc0`+`fdaa` 备用识别等修改，实际修复内容有误、已全部撤回；实测红米手机重启后扫描正常，用户判断大概率是**红米手机的问题，不是项目识别方法的问题**。上文"根因/硬门槛"分析仅作历史记录，不代表当前项目结论。
- **发送方向的修复与此无关**：见后文《确诊 + 修复：P2pInfo.mac 填错地址》（2026-12-18）。根因是 `P2pInfo.mac` 应填 P2P Device Address（c0），而不是 group BSSID（c2）；修复后红米发送已真机验证成功。
- 以下为历史方案记录，均已放弃/不执行：

### 旧方案（已放弃）
- [x] ~~把主服务门槛放宽到小米私有族（`0xfdaa`/`00009955`/`0000ffff`）~~ **已废弃**：`0xfdaa` 是私有 GATT 服务 UUID 且随机型变化，硬编码成发现门槛是垃圾方法（误判 + 不稳定）。`MTA_ADV_SERVICE_UUID=0xfdaa` 仅作过诊断验证，不作为修复方向。
- [x] **manufacturerData `0x038F` 辅助发现：用户决策——暂不引入项目**。属小米私有协议、与 MTA 不兼容，引入即"垃圾方法"，避免。仅在诊断时可参考匿名 mfg=911 包判断红米是否在附近。
- [x] **品牌帧无需改**：`00001b1e` 已被 `brand_from_uuid_str` 解析出 brand=30，项目 `brand_to_type` 映射显示为"小米"（非"Redmi"，映射表所致），不影响发现。

### 边界
- 抓包用 `capture_adv.py`（BlueZ D-Bus，免 root），原始日志见 `mtapy-rs/adv_capture2.log`，可复现。
- 认知依据：`hisdocs/小米互传广播.md`、`hisdocs/小米凭据规则.md`；后者是连接阶段（G/M/P/transfer_mode），印证 P=2 与魅族协议同构 → 问题收敛在发现阶段。
- 遵守用户原则：**不引入私有协议辅助方法，避免垃圾方法**；未改任何代码、未跑测试（AGENTS.md 约束：cargo test 需用户明确允许，可编译）。

## ✅ 已收口：本机模拟红米 chunked 响应 → 魅族21 额外通信观测（2026-12-15，实验完成 + 代码已清理）
- 需求（用户 22:36）：本机模拟红米的 chunked 响应（既无 content-length 也不保证 connection: close），向魅族21发送文件，看过程中魅族21是否有额外数据通信。
- 真机跑了两轮，结论：
  - 第一轮跑的是旧二进制（已装 21:46 < 改动 22:42），环境变量没生效 → 无效。用户新增硬性规则并写入 AGENTS.md：**需重装才能生效时先提醒用户安装**。
  - 第二轮重装新二进制（22:53）后 `MTA_SEND_XIAOMI_HEADERS=1` 生效（日志 :133 + :256 `模式=xiaomi`），但发送端 `[EXP][DL-EXTRA] 859812` ≈ 发出的 858880 + 932（chunked framing 开销），且完整接收端日志 23:02 无任何 `[EXP][DL-EXTRA] 收到对端数据` hexdump → **是读到自发送数据的 loopback 回显，不是魅族21额外通信**。
  - 23:02 接收端日志证明传输完整成功（魅族21→本机）：:386 chunked 收齐、:424 解出 858720 字节 = totalSize、:425 `[CHECK] 1/1 + 858720/858720`、:427 回 type:1。
- **实验代码已全部清理**（用户 23:07 "清掉吧"）：`sender_transport.rs` 恢复 `read_http_request`，删除 `read_http_request_detailed`、`xiaomi_style`/`MTA_SEND_XIAOMI_HEADERS` 开关、`serve_download` 的 `extra_io` 参数与不 shutdown 分支、两处 `[EXP][CONN-EXTRA]`/`[EXP][DL-EXTRA]` 观测、`AtomicU64`/`Ordering` 导入。编译通过（`cargo +stable build -p mtapy-io --offline`，无 warning）。未跑测试。

## ✅ 已修：action 帧序号（2026-12-15 23:14，已修复）
- 用户观察："魅族21的 action 帧序号自增，status 帧并非固定 100；本项目 status 固定 100，且前两帧序号 +2 而非 +1。"
- 调查结论（只读，未改代码）：
  - 帧格式 `action:<帧序号>:<name>[?json]`，帧序号 = APK `TransferFrame.s()` 进程内静态自增 `(e+1)%10000`（1–9999，跨会话不自零），仅用于请求↔ACK 配对；文档里的 `action:100` 是抓包样本不是常量（`docs/通信方法与数据构造规则.md:347,353,356,661`）。`100` 源头是旧 python-mtapy 接收方从 99 起递增（`hisdocs/实现说明书.md:243`），非 APK 规则。
  - **status 固定 100 根因**：`mtapy-rs/crates/mtapy-io/src/wss.rs:658` `let mut counter: u32 = 99;`，四处 status 发送（:780 拒收 / :909 中断 / :931 成功 / :954 未收齐）都 `counter += 1` → 首次 99+1=100。
  - **前两帧 +2 根因**：`mtapy-rs/crates/mtapy-core/src/sender.rs:75-83` `SenderProtocol::new()` 预占 `msg_id=next_frame_id()`(1) 和 `status_id=next_frame_id()`(2，从未用于发帧)，`make_status()`(:179) 又用新 id 覆盖 status_id → 1→3 跳号。真机是 93→94（+1，docs 6→7 也是 +1）。
  - 日志实测帧序号：本机发送 1 → 3（+2）；魅族21 跨会话 92→93→94（全局 +1），其 status=92（非固定 100）；本机接收端回 status=100。
  - 修法（用户 23:12 授权后按此实施）：(a) 把 `sender.rs:14` 的 `next_frame_id()` 提升为 `pub`，`wss.rs` 四处 status 改用共享自增，删掉本地 counter/99；(b) 删 `sender.rs` 的 `status_id` 字段与 `new()` 里的预占，`make_status()` 用局部 `let id = next_frame_id()`，使 versionNegotiation=N、sendRequest=N+1。
  - ACK 回显对端 id，容忍任意帧序号 → 属保真/一致性修正，非功能破坏。
- **已实施**（用户 23:12 "改"）：
  - 共享帧序号源移到 `mtapy-core/src/protocol.rs`：新增 `pub fn next_frame_id()`（进程内 static `FRAME_SEQ`，`(e+1)%10000`），发送端/接收端共用；`lib.rs` 已 `pub use protocol::*` 导出。
  - `sender.rs` 删掉本地 `FRAME_SEQ`/`next_frame_id`、`status_id` 字段及 `new()` 里预占的第二个 id；`make_status()` 改用局部 `next_frame_id()` → versionNegotiation=N、sendRequest=N+1，消除 +2 跳号。
  - `wss.rs` 删掉 `let mut counter = 99`，四处 status（拒收/中断/成功/未收齐）改用 `next_frame_id()`，不再固定 100。
  - 编译通过：`cargo +stable build -p mtapy-io --offline`（含 mtapy-core 重编），无 warning；未跑测试（AGENTS.md）。
  - 后续用户已重装新构建；后续真机互传（红米、魅族双向）均正常完成，帧序号修正随新二进制生效。

## ✅ 已修：扫描列表等名字帧到齐再列入（2026-12-16 09:29）
- 用户 09:25 "改成等名字帧到齐再列入设备列表吧"。
- 背景：发现设备时先出现 4 个 `00000332-...` 占位行（只有 6B 品牌帧，没有名字），随后名字帧到齐收敛成 1 台 `60:14:A6:CA:3E:BB`。`scan.rs` 原逻辑在只有品牌帧时就列入，靠后续名字帧覆盖更新。
- 改法（`mtapy-rs/crates/mtapy-io/src/scan.rs::inspect_device`）：
  - 遍历 ServiceData 时，凡 `data.len() >= 25` 即置 `has_name_frame = true`（各厂商名字帧布局不同：魅族 10B hex 前缀 / 小米 8B 零+2B 魔数，统一用长度判定，不挑厂商）。
  - 返回前若 `!has_name_frame` 直接 `return None`，先不列入。
  - Bluer `discover_devices_with_changes()`（`.cargo/registry/src/.../bluer-0.17.4/src/adapter.rs:204-239`）在设备属性变化（含名字帧到达）时会重发 `DeviceAdded`，下一轮 `inspect_device` 再列入，不会永久丢失。
- 兼容性确认：红米/猫共享名字帧前 10B 非 hex（`docs/通信方法与数据构造规则.md:598-599`），提不到 `dev_id`；`has_name_frame` 只靠长度判定、不依赖 ID，这些设备照样能被列入（合并键回退到 MAC/名字），不会永久排除。
- 编译通过：`cargo build -p mtapy-io --offline`（无 warning）；未跑测试（AGENTS.md）。**需重装生效**：`install-user.sh` 装新构建后再跑，观察列表不再闪现 `00000332-...` 占位行。

### 阈值对齐 APK 拆包规则（2026-12-16 09:56）
- 用户要求按 `hisdocs/拆包.md:39-44`「接收端的解析细节」：`MutualSendingActivity.n0()` 遍历 getServiceData，长度 > 26 才视为名字帧、取 `data[10..25]` 当设备名。
- `mtapy-rs/crates/mtapy-io/src/scan.rs::inspect_device` 两处 `data.len() >= 25` 改为 `data.len() > 26`（has_name_frame 门控 + dev_id 提取条件），与 APK 逐字对齐。
- 注释同步更新：点明各厂商布局差异但 APK 只读 [10..25]；修正上一轮 hex dump 例子（原始字节 `00 00 … 00 29 20`，dump 成 hex 才是 `00000000000000002920`，按 ASCII 解读不是 hex digit）。
- 编译通过 `cargo build -p mtapy-io --offline`，无 warning；未跑测试（AGENTS.md）。需重装生效。

## ✅ 已修：扫描去重主键改为纯名字（2026-12-16 11:12）
- 用户 11:11 "按这个改吧"，依据 `hisdocs/设备扫描显示规则.md` 拆包结论：魅族互传 APK 的 `p3/c.equals`（`p3/c.smali:135-172`）只比名字帧解出的 `b` 字段（名字），地址/品牌/图标/状态都不参与；前导字节（主广播 6B value / 名字帧 [0:10]）根本不读。
- 改法（`mtapy-rs/crates/mtapy-io/src/scan.rs`）：
  - 删掉 `FoundDevice.id: Option<String>` 字段及 `new()` 里的 `id: None`。
  - `inspect_device` 删掉 dev_id 提取块（原 `:195-203` 按 ASCII hex 解名字帧前 10B），改为注释指向 `docs/通信方法与数据构造规则.md` §1.3 注④（前导字节只作取证、不用于身份判断）。
  - 扫描循环 key 由 `d.id.clone().unwrap_or_else(|| d.address.clone())` 改为 `d.name.clone()`（纯名字），新对象覆盖旧的、同名 MAC 轮换归并成一条。
- 效果：与刚写入文档的"前导字节不用于身份判断/合并键"约定一致；魅族不再靠前导 hex 前缀合并，改靠名字；红米/catshare 本就提不到 ID，行为不变（靠名字合并、MAC 轮换归并）。
- 编译通过：`cargo build -p mtapy-io --offline` + `cargo build -p mtapy-sender --offline`，无 warning；未跑测试（AGENTS.md）。work space 全量构建因缺 `pango` 系统库失败（环境问题，与改动无关）。
- **需重装生效**：`install-user.sh` 装新构建后再跑，观察同一台手机 MAC 轮换后列表不出现两行、且与前导 hex 前缀取值无关。

## 🔍 诊断：扫描一直 0 台、开关一次蓝牙后才扫到（2026-12-16 13:14）
- 用户报："[SCAN] 发现 MTA 设备…" 一直扫不到，开关一次本机蓝牙才扫出来。日志 `/home/television/mta-linux.log` 13:08–13:10。
- 时间线（实证）：
  - 13:08:23 起共 9 轮 `[SCAN] 发现 MTA 设备…`（每轮 6s，spawn_scan_named(Duration::from_secs(6))，send_panel.rs:415），全部 `列表更新: 0 台设备`。
  - 全程 **0 条 `[CAP][SCAN-SD]`**（scan.rs:150，收到 DeviceAdded 且读到 ServiceData 才打）——证明根本没收到设备的 ServiceData/DeviceAdded，不是"收到但解析丢"。
  - 13:09:59 `PowerState=off-blocked`（用户关蓝牙）→ 13:10:01 `off-enabling` → 上电边沿触发广播重注册。
  - 13:10:09 第 10 轮扫描：立刻出现 18 条 `[CAP][SCAN-SD]`（4 个 BLE 地址，27B 名字帧 `277bb645d4… 小米的手机` + 6B 品牌帧 `733c24`），13:10:10 `列表更新: 1 台设备`。
- 排除的假说：
  - 不是"没上电"：13:08:24 日志 `蓝牙已就绪（PowerState=Some("on"))`，scan_devices:290 的上电检查也通过。
  - 不是"名字帧门控太严/去重主键改坏"：开关后同一份代码立刻扫到，且名字帧 27B 满足 `>26`；门控/主键改动行为正常。
  - 不是"广播没注册"：13:08:24 广播注册成功、实例数=1。
- 根因：BlueZ 适配器进入"PowerState 显示 on、但 LE discovery 不出设备"的卡死态；开关蓝牙让 BlueZ 销毁并重建发现会话（adapter 上电边沿）后恢复。属于 BlueZ/适配器的 discovery 状态机问题，触发点是本进程同时在同一 adapter 上做 LE 广播（advertising）+ LE 发现（scan），16:xx 前几轮反复 Start/StopDiscovery（每轮 6s 后 drop(events) 触发 single-session token 的 StopDiscovery）可能把 BlueZ discovery 卡住。软件侧无重试/自愈：failed 只在建流失败时上报，discovery 卡住时流正常建立、静默 0 设备直到 deadline。
- 状态：本轮只诊断、未改代码；后续按 15:13/15:44/16:45 授权去掉 BlueZ UUID filter 并加 `SCAN-DEV`/`SCAN-SUMMARY` 日志（见下文），未实现自动自愈。

## 💡 规范选型：系统接口 vs bluer 包装（2026-12-16 14:43，未改代码）
- 用户问："使用系统现有接口做设备扫描再过滤和自己包装Rust API进行扫描再过滤，哪个更规范？"
- 结论：两者**不是标准 vs 野路子**——bluer 就是 BlueZ 官方 Rust 绑定，底层都是 D-Bus 调同一套 BlueZ 接口（SetDiscoveryFilter/StartDiscovery/PropertiesChanged）。项目已显式选 bluer（`hisdocs/PROGRESS.md:169-177` 记 6 条 bluetoothctl 子进程方案的坑），`Cargo.toml:19` bluer 0.17.4 features=["bluetoothd","id"]。
- bluer 的过滤（`scan.rs:297-302` SetDiscoveryFilter UUIDs/Le/RSSI）+ 应用层 `is_mta_uuids`（scan.rs:101-108）是**双过滤**，本身符合规范。
- 真问题不是"规范与否"，是：① BlueZ discovery filter 全局跨客户端共享、多客户端 OR 合并易互相干扰；② 128-bit 3331 过滤条件的可靠性。去掉 UUID 过滤只留应用层过滤=少一层依赖，但仍是同一个 BlueZ discovery 会话，不能修复"开关蓝牙才恢复"的卡死。
- 项目里已有 dbus/zbus 直接用户（advertising.rs、bluez_monitor.rs、gatt.rs），"绕开 bluer 直接用 dbus"技术上可行，但只为改扫描而重写 D-Bus 层收益低；且项目文档明确否定 bluetoothctl 子进程方案。
- 结论：规范上 bluer 已是正确选择；若要绕开全局 filter 干扰，改法是不设 UUID filter（保留应用层 is_mta_uuids），不是换底层库。根治卡死仍需自愈（重启发现会话）。

## 💡 兼容性顾虑：底层方法未来跨设备更差（2026-12-16 14:44，未改代码）
- 用户担心："使用更底层的方法，未来到其他设备上兼容性更差"。
- 结论：担心成立，且**反向印证保留 bluer**。bluer 是 BlueZ 官方绑定，替上层吸收了跨版本/跨架构兼容细节，例如 `adapter.rs:792-795` 针对 32-bit ARM 上 bluetoothd 反序列化 bool 崩溃的 WORKAROUND（默认值省略 bool）；`session.rs:82-119` 的 SingleSessionToken 多客户端引用计数避免互相 StopDiscovery。若自己裸调 D-Bus 需重造这些兼容性处理。
- 项目实证：`docs/通信方法与数据构造规则.md:291` 记 BlueZ 5.82 `generate_scan_rsp()` 会重拼 LocalName；`PROGRESS.md:795` 记 ActiveInstances 实现差异——都在提醒 BlueZ 版本行为有差异，封装层的价值正在于此。
- 最终选型：**保持 bluer**，仅考虑"去掉 UUID filter 留应用层 is_mta_uuids"（属 API 用法微调，不涉及换底层库）；卡死靠自愈。

## 🔍 判别性实验：不设 UUID filter 看普通设备（2026-12-16 14:51，未改代码）
- 用户问："不设 UUID filter，有普通蓝牙设备但应用层过滤无 MTA 设备，是不是说明没卡死？"
- 结论：**基本能**，且比 is_discovering 判据更直接。能看到普通设备 = 射频在扫 + BlueZ 会话在跑 + D-Bus 事件在送达 → "全局 discovery 卡死"假说被否定。
- 这会修正根因：开关蓝牙同时重置 discovery 会话与 filter 状态；H1=全局 discovery 卡死、H2=filter 状态坏掉（反复 Start/Stop 后 128-bit UUID filter 匹配失效，discovery 一直正常、只是被 filter 挡住且我们没记录非 MTA 设备）。本实验可区分 H1/H2。若 H2 成立，"卡死"说法不准确，根因是 filter 可靠性。
- 两个前提：①改 filter 会触发 SetDiscoveryFilter+StartDiscovery，重启动作本身就可能冲掉坏态——不能"卡死后才去掉 filter"，应把"不设 UUID filter"做成常态配置再观察下次问题；②现在 is_mta_uuids 在最前 early-return（scan.rs:119-122）、SCAN-SD 只记录通过过滤的设备（scan.rs:150），"有普通设备"目前不可见，需先加一条不过滤的设备日志（地址/名字/ServiceUUIDs）。
- 顺带定位：不过滤后若某设备 ServiceUUIDs 含 3331 但 is_mta_uuids 判 false → 应用层 UUID 匹配 bug；若所有设备都无 3331 → 手机没在广播，PC 侧无问题。

## ✅ 已实现：去掉 BlueZ UUID filter + 加未过滤设备日志（2026-12-16 15:13）
- 用户授权 m01473："动手，先不实现自愈"。
- 改动全在 `mtapy-rs/crates/mtapy-io/src/scan.rs`：
  1. `scan_devices()`（约 :312）：`DiscoveryFilter` 删掉 `uuids: HashSet::from([effective_service_uuid()])`，只留 `transport: Le` + `rssi: Some(-90)`。启动日志改为 "[SCAN] 开始 BLE 发现（不过滤 UUID，应用层判定主服务 …）"。
  2. `inspect_device()`（约 :113）新增参数 `logged_raw: &mut HashSet<String>`；在 `is_mta_uuids()` 判 false 时打一条 `[CAP][SCAN-RAW] 非MTA设备 addr=… name=… rssi=… uuids=[…]`，每个 addr+UUID 集合只记一次。调用处（约 :351）与 `scan_devices()`（约 :339）同步加 `logged_raw`。
- MTA 判定完全交给应用层 `is_mta_uuids()`（未动），主服务 UUID 硬门槛仍在——no-filter 不影响"哪些设备进列表"，只是让被过滤设备可见、并验证扫描链路。
- 编译验证（加载 `.run/gtk-env.sh`，离线）：`cargo build -p mtapy-io --offline`、`-p mtapy-sender --offline`、`cargo build --release -p mtapy-gtk --offline` 全部通过、无 warning。未跑测试（AGENTS.md）。
- 当时安装尝试在 `sudo setcap` 处等待密码、非交互环境已 kill（AGENTS.md：安装由用户本人执行）；此后用户已多次重装新构建并真机验证，本节结论均基于新二进制日志。
- 后续日志观测（含 `[CAP][SCAN-DEV]`/`[CAP][SCAN-SUMMARY]`）确认扫描链路正常；红米发现问题的真正根因见下文《排查：本机扫描不到红米》与《确诊 + 修复：P2pInfo.mac 填错地址》。

## ✅ 已实现：跳过 BlueZ 缓存回放设备（2026-12-16 15:44）
- 用户 m01604："可以不要缓存回放吗，对本项目没用"——授权。
- 背景：15:27 日志里 `童炜的Redmi Note 11T Pro+`（FC:D9:08:90:93:4A）早已不在场却被记进 `[CAP][SCAN-RAW]`，rssi=0。根因：bluer `discover_devices()` 会先 `device_addresses()` 把 D-Bus 对象树里所有已知设备包装成 DeviceAdded 回放（adapter.rs:183-186），文档注明"may include devices currently not in range"（:199-201）；`SetDiscoveryFilter(RSSI=-90)` 只筛实时广播包，管不到缓存回放。
- 改动（`mtapy-rs/crates/mtapy-io/src/scan.rs` `inspect_device` 开头）：把 `dev.rssi()` 提到最前，`None` 直接 return None（跳过不在场设备）；后续 SCAN-RAW 与 MTA 判定统一复用这个 rssi，删掉原来的 `unwrap_or(0)`。属性晚到由 `discover_devices_with_changes` 在属性变化时重发 DeviceAdded 补上，不漏真正在场设备。
- 编译验证：`.run/gtk-env.sh` 下 `cargo build -p mtapy-io --offline`、`cargo build --release -p mtapy-gtk --offline` 通过，无 warning。未跑测试。
- 当时尚未安装新二进制（15:11 安装尝试卡在 sudo setcap，已被 kill；按 AGENTS.md 由用户本人安装）；后续用户重装后生效，20:18 日志已确认缓存回放设备不再出现。

## ✅ 已实现：跳过空 UUID 设备（2026-12-16 16:45）
- 用户 m01667："空 UUID直接filter过滤掉吧"——授权。
- 背景：15:50 日志 111 条 SCAN-RAW 有 94 条 `uuids=[]`+name=""，是周围不带 Service UUID AD structure 的普通 BLE 设备（耳机/信标/传感器），淹没判别信号。`Device.UUIDs` 是 OPTIONAL（bluer device.rs:339-343），无 Service UUID 字段即为空。
- 改动（`mtapy-rs/crates/mtapy-io/src/scan.rs` `inspect_device`，uuids 读取后）：`if uuids.is_empty() { return None; }`，空 UUID 直接跳过（必然不含 3331，不可能是 MTA）；属性晚到由 with_changes 重发 DeviceAdded 补判，不漏真 MTA。
- 编译：`cargo build -p mtapy-io --offline` 通过（.run/gtk-env.sh）。未跑测试。
- 当时未安装（按 AGENTS.md 由用户本人安装）；后续用户已重装新构建，生效。

## ✅ 已实现：统一设备日志 + 扫描结尾汇总（2026-12-16 20:01）
- 用户 m01692："日志为什么不把所有扫描到的蓝牙设备信息全部打印，最后再打印一遍MTA设备是哪些呢"；经 ask_user_question（m01705）用户选"改，空 UUID 继续过滤 (Recommended)"。
- 改动（`mtapy-rs/crates/mtapy-io/src/scan.rs`）：
  1. 新增 `log_device<'a,I>(addr, name, rssi, uuids:I, mta, logged:&mut HashMap<String,String>) where I:IntoIterator<Item=&'a bluer::Uuid>`，按地址去重、签名=name|uuids|mta（rssi 抖动不进签名），打 `[CAP][SCAN-DEV] addr=… name=… rssi=… uuids=[…] mta=true/false`。
  2. `inspect_device` 参数 `logged_raw: &mut HashSet` 改为 `logged_dev: &mut HashMap`；非 MTA 分支用 log_device(mta=false) 取代旧 SCAN-RAW；MTA 分支在名字帧解析后、return Some 前用 log_device(mta=true) 记一行。
  3. `scan_devices` 相应改名 logged_dev；循环结束 drop(events) 后打 `[CAP][SCAN-SUMMARY] 本轮发现 N 台 MTA 设备: [名字[地址](rssidBm), …]`，按 rssi/name 排序，和 UI 列表口径一致（按设备名去重）。
  4. 空 UUID 仍按 m01667 要求直接跳过，不进 SCAN-DEV。
- 编译 `cargo build -p mtapy-io --offline` 通过（.run/gtk-env.sh）；中间踩 2 个泛型错：`&HashSet<Uuid>` 传 `&[Uuid]`（改泛型 IntoIterator），`uuids.iter()` 方法不存在于泛型（改 `into_iter()`）。未跑测试。
- 当时未安装（按 AGENTS.md 由用户本人安装）；20:18 日志已确认 `[CAP][SCAN-DEV]`/`[CAP][SCAN-SUMMARY]` 生效。

## ✅ 已实现：SCAN-DEV 去掉去重，扫到就记（2026-12-16 20:05）
- 用户 m01749："不用去重，扫到就显示"——授权取消 log_device 的地址去重。
- 改动（scan.rs）：`log_device` 删掉 `logged: &mut HashMap<String,String>` 参数与签名比较/插入，每次调用直接 info!；`inspect_device` 删掉 `logged_dev` 参数（非 MTA 与 MTA 两处调用改传 5 参）；`scan_devices` 删掉 `logged_dev` 局部变量、调用处同步。每个 DeviceAdded 事件都打一行 SCAN-DEV（含属性晚到重发）。结尾 SCAN-SUMMARY 与 SCAN-SD 逐字节日志不变。
- 编译 `cargo build -p mtapy-io --offline` 通过。未跑测试；20:18 日志已确认新二进制生效。

## 🔬 排查：本机扫描不到红米（2026-12-16 20:29，investigate-first）
- 用户 m01769："开始排查扫描不到红米设备的问题"。加载 investigate-first skill：先证据后改码，未授权修复。
- **日志证据（新二进制已装，20:18 会话，含 SCAN-DEV/SCAN-SUMMARY，证据可信）**：
  - 3 轮 BLE 扫描（20:18:06 / :21 / :43），每轮 SUMMARY 都只有 1 台"童炜的魅族"。
  - 红米 `FC:D9:08:90:93:4A` 在**第 3 轮 20:18:44.148–44.258** 出现 6 条 SCAN-DEV，rssi=-48（强信号、真实在场，非缓存回放），但 `mta=false`：其 Service UUIDs 只有 `1800/1801/1849/184c/1855/fcc0/fdaa`，**无 `00003331`**。完全复现 12-15 抓包结论。
  - 魅族多个 BLE 随机地址（50:F0:…/44:7A:…/78:76:…/4A:D6:…）都带 3331 → mta=true；同名按名字去重 → 每轮 1 台。
- **症状 ≠ 原因（已分离）**：不是"扫不到红米"——红米被扫到且信号很强；真正症状是"红米未被判为 MTA、未进列表"。扫描链路健康（魅族+普通设备都在出事件），否定 discovery 卡死/滤波状态坏假说。
- **原因（TODO.md:148-149 已确认，本次日志再证）**：发现阶段 `00003331` 硬门槛（`is_mta_uuids`）挡掉红米。红米虽按小米互传广播文档发同套 MTA 结构，但受状态门控：只有 `startServer` 成功后才发 3331，空闲降频 1000ms，且 `v()` 三反条件（closed/k/l==true）任一成立即静默放弃（`hisdocs/小米互传广播.md:95,141-168`）。扫描窗口内没抓到带 3331 的 ADV → 被过滤。红米此刻发出的只是私有 GATT 服务族（fdaa/fcc0…）。
- 本轮仅排查、未改代码；**2026-12-25 更正**：该"红米不发 3331 / 需放宽识别"的结论不成立，红米重启后扫描正常，判断为红米手机自身问题；相关放宽/备用识别代码已全部撤回。

## ❌ 已撤回：小米私有 UUID 补充识别（2026-12-16 23:08；2026-12-25 更正为误判）
- 用户 m04378 提醒 OPPO/vivo/vivo 是互传联盟发起成员、广播可能特殊；核查 docs/互传联盟品牌 ID 映射表 与 hisdocs：OPPO/vivo/realme/一加走标准 `3331` + 品牌 ID 区分（OPPO 10-19、realme 11、vivo 20-29、一加 41-45），无私有 UUID 抓包证据 → **不为此规则扩展**。
- 用户经 ask_user_question 选"仍加小米分支（fdaa/fcc0 + 9955）"。
- 背景：红米 `FC:D9:08:90:93:4A` 抓包（mtapy-rs/adv_capture2.log）广播带 `fcc0`/`fdaa`、扫描响应带 GATT 服务 `9955`，但不发 `3331`，被硬门槛挡掉。
- 改动：
  - mtapy-rs/crates/mtapy-core/src/constants.rs：新增 `XIAOMI_PRIVATE_FCC0`/`XIAOMI_PRIVATE_FDAA`（小米私有 GATT 服务 UUID）。
  - mtapy-rs/crates/mtapy-io/src/scan.rs：新增 `is_mta_xiaomi_uuids()`（私有 UUID 任一 + `9955` 同时出现才命中）；`inspect_device` 的门槛改为 `is_mta_uuids || is_mta_xiaomi_uuids`；加 2 个单测（fdaa/fcc0+9955 命中、仅私有或仅 9955 不命中、9954/9953 特征值不参与）。
  - `9954`(CHAR_STATUS)/`9953`(CHAR_P2P) 是 GATT 特征值，只在连接后发现阶段可见（ble_client.rs::find_characteristic），从不进广播 → 拒绝加入门槛，属恒假死代码。
  - 误判风险高于 3331：fdaa 是私有随机型 UUID（TODO.md:153 已记"硬编码为门槛不可靠"），要求三 UUID 同时出现收窄误判面。
- 编译：`cargo build -p mtapy-io --offline` 与 `cargo build --release -p mtapy-gtk --offline` 均通过、无 warning；`cargo test -p mtapy-io --offline --no-run` 编译测试通过（仅编译，未运行，AGENTS.md）。
- 当时未安装（按 AGENTS.md 由用户本人安装），后续用户已装新构建；**2026-12-25 更正**：该兜底识别属误判下的无效修复，已全部撤回；红米重启后扫描正常，问题大概率在红米手机侧，不作为项目缺陷。

## ❌ 已撤回：兜底门槛去掉 9955 依赖（2026-12-16 23:17；2026-12-25 更正为误判）
- 用户 m04448 报"设备列表没出现红米"。确认新构建已装（mtime 23:10:28）且新逻辑在跑（日志出现 `xiaomi5` 走 3331 命中）。
- **根因（实时日志坐实，推翻"9955 稳定"假设）**：红米 `FC:D9:08:90:93:4A` 在实时扫描 38 次 SCAN-DEV 中 9955 命中 **0 次**（全部 `mta=false`，在 UUID 门槛处即 `return None`）。上一版 `is_mta_xiaomi_uuids` 要求"私有 UUID + 9955 同时出现"→ 永不触发。9955 全日志仅 2 次且都在 xiaomi5、adv_capture2.log 仅 1 次 → 极偶发，不可作门槛。
- **改法**：`is_mta_xiaomi_uuids` 改为 `fcc0` + `fdaa` **同时出现**即命中（去掉 9955）。误判面：所有抓包日志里同时带这两个 UUID 的 MAC 只有该红米，单带其一也没有 → 特征够窄。
- 名字帧门槛不二次卡住：历史抓包红米 fdaa/ffff 均为 27B（`data.len()>26`），满足 `has_name_frame`。
- 改动文件：mtapy-rs/crates/mtapy-io/src/scan.rs（函数实现 + 注释 + 2 单测改为 `xiaomi_fallback_needs_both_private_uuids`/`xiaomi_fallback_ignores_characteristics`）；SERVICE_UUID 从 import 移除（不再使用）。
- 编译全通过：`cargo build -p mtapy-io --offline`、`cargo build --release -p mtapy-gtk --offline`、`cargo test -p mtapy-io --offline --no-run`（仅编译测试，未运行，AGENTS.md）。
- ✅ 用户已安装（mtime 23:18:41）：23:27 日志确认红米 `mta=true` 进入发送面板列表，设备列表可见；但该兜底识别已撤回。
- ⚠️ **2026-12-25 最终更正**：该 `fcc0`+`fdaa` 兜底识别已全部撤回；实测红米手机重启后扫描正常，判断大概率是红米手机自身问题，不是项目识别方法的问题。红米**发送**方向的实际修复见后文《确诊 + 修复：P2pInfo.mac 填错地址》。

## 🐛 调查：本机→红米发送失败（2026-12-17，已由下文确诊并修复）
- 用户方向：红米→本机已完成（TODO.md:82-118，唯一尾巴"手机显示失败但实际成功"）；当前要打通**本机→红米**。
- 现象（~/mta-linux.log 23:28/23:42 两次）：选中红米 `FC:D9:08:90:93:4A`、模式 P2P GO → `[BLE-C] 已连接` 后三次 `等待 GATT 服务解析超时`（每次 15s、总 45s）→ `发送失败: ...等待 GATT 服务解析超时（请确认手机互传接收界面开着）`。报错文案是 ble_client.rs:85 写死的旧提示，实际非"界面"问题。
- 链路：`mtapy-sender/src/service.rs:112` 先 `ble_client::read_device_info`（connect→等 ServicesResolved→读 CHAR_STATUS 9954），在建组之前；`ble_client.rs:63-93` 等 `dev.is_services_resolved()`。
- **决定性证据**：
  1. 本机 raw 抓包（capture_adv.py）多次：红米只广播 `1800/1801/1849/184c/1855/fcc0/fdaa`（Lyra/互联通道私有 UUID + 名字帧 ffff/1b1e），**从不广播 3331**。
  2. BlueZ D-Bus 直连红米：`Connected=0`、`ServicesResolved=0`，`Connect()` 后 18 秒内始终 `ServicesResolved=0`；其对象下**无任何 GattService1** → 9955 GATT server 根本没起。
  3. 红米 logcat（PID 25830 全量）：`MiShareTileService updateTile true`（开关确实开了）、`MiShareSettingsActivity` 前台、"当前可接收所有人文件/所有人(10分钟)" UI 已开；但 `DisableManager/tryEnable/advertAll/startServer/startDifferentAccountAdvertising/after startServer` **全部为空** → 起播链从未触发。
  4. 只有 Lyra 自己的 mDNS 日志（`lyra-mdns-core ... _lyra-mdns._udp.local timeout`），说明红米走的是 Lyra/互联通道，与 MTA(3331/9955) 两套互不触发（见 hisdocs/startServer触发条件.md:35）。
- 结论：**本机→红米这条 MTA 链路需要红米起 3331+9955 MTA 接收态，但红米系统 MiShare(com.miui.mishare.connectivity) 在此机/此状态下只走 Lyra 私有通道，起不了 MTA server**。发送端扫到红米是私有 UUID 兜底（fcc0+fdaa）误纳入，连 GATT 必然超时。属协议/设备能力问题，非本机代码 bug。
- 排查过的死路（勿重试）：QS tile + 前台 MiShareSettingsActivity + "所有人(10分钟)" 全开仍无起播串；shell 无法起 MiShareSettingsActivity（miui.permission.USE_INTERNAL_GENERAL_API 拒绝）、无法 start tile service（BIND_QUICK_SETTINGS_TILE 拒绝）、无 root、`/data/data/...` 无权限；Wayland 会话无 xdotool/import 驱动 GUI（本机 shell 还在 bwrap 隔离、看不到 gnome-shell/mta-linux 进程）。
- adb 红米：`192.168.2.25:32909`（mDNS `_adb-tls-connect._tcp` 发现，旧 35481 失效；每条命令前 `adb connect` 且易掉）。
- 当时的决策记录（后已推翻）：曾以为需红米侧进入 MTA 接收态或改走 Lyra/私有通道；实际根因见下文《确诊 + 修复：P2pInfo.mac 填错地址》——`P2pInfo.mac` 应填 P2P Device Address（c0），修复后本机→红米已真机打通，不需要私有通道。

## 🧪 今晚实验：Pairable=false 能否免除红米配对且不挡文件传输（2026-12-17，已执行：假设成立）
- 目的：验证"把本机 `Pairable` 设 false，红米是否就不发配对请求、且后续 GATT/文件传输照常"。
- 前提澄清（已由 BlueZ 文档 + 本次日志确认）：
  - `Pairable` **只影响入站配对请求是否获准，不控制对端发不发**（[org.bluez.Adapter(5)](https://manpages.ubuntu.com/manpages/noble/man5/org.bluez.Adapter.5.html#1)："only affects incoming pairing requests"）。设 false 后红米可能照发、只是被拒。
  - 魅族21 本次（12-17 12:46）在无 Agent、`Pairable=true` 下**无配对**直接读写 GATT 成功 → 魅族链路不需要配对，`Pairable=false` 对它大概率无影响。
  - "Request canceled → 反复重发死循环"记录在 `Pairable=true` 时发生；**不能**推断 false 时红米会跳过配对，必须实测。
  - 红米当前在 Paired 表（`FC:D9:08:90:93:4A`），已有绑定可能直接用旧 LTK，导致 `Pairable=false` 对它无效 → 必须先删绑定。
- 注意：`ensure_connectable()` 在广播注册/重试时会把 `Pairable` 设回 true（`advertising.rs:357`、`service.rs:182/376`）。**必须在接收服务已启动、状态稳定后再改 off**，且改完立刻测，中途别触发广播重试。
- 步骤（不做任何代码改动，纯 `bluetoothctl` A/B）：
  1. [x] 确认接收服务在跑、日志在写：`tail -f ~/mta-linux.log`；确认 `bluetoothctl show | grep -i pairable` = yes。
  2. [x] 删红米旧绑定：`bluetoothctl remove FC:D9:08:90:93:4A`（输出 `Device has been removed` 即成功）；`bluetoothctl devices Paired` 确认不在列。
  3. [x] 基线（Pairable=true）：让红米向本机发 1 个小文件，记日志里 GATT 读写与配对相关行（预期：出现 `[CAP][BLUEZ-AGENT] RequestAuthorization` 或手机端弹配对）。
  4. [x] 关闭：`bluetoothctl pairable off` → `bluetoothctl show | grep -i pairable` 确认 no。
  5. [x] 实验：让红米再发 1 个小文件，记录手机端提示 + `~/mta-linux.log` 对应时段。
  6. [x] 对照魅族：同样 `Pairable=false` 下让魅族21发 1 个小文件（预期不受影响）。
- 判据：
  - 红米实验出现 `[CAP][GATT-READ][CHAR_STATUS]` + `[CAP][GATT-WRITE][CHAR_P2P]` 且文件落盘 → **假设成立**，可考虑删 `ensure_connectable()` 里的 `Pairable=true`，自动 Agent 一并评估去留。
  - 红米只反复弹配对 / 无 GATT 读写 / 文件不发 → **假设不成立**，`Pairable=true` + 自动 Agent 必须保留，恢复原状。
  - 魅族在 false 下若也失败 → 立即中止实验并恢复，`Pairable` 对开放 GATT 特征可能比预想更关键。
- 收尾（无论结果）：`bluetoothctl pairable on` 恢复；`bluetoothctl show | grep -i pairable` 确认 yes。
- 纯手机侧 A/B 实验，无需改代码或安装；由用户本人操作手机并提供日志（见下方实验结果，假设成立）。

### ✅ 实验结果（2026-12-17 21:30–21:36，假设成立）
- 前提：用户在图形界面启动接收服务（21:31:34 GATT/广播注册成功，`ActiveInstances=1`）；红米旧绑定 `FC:D9:08:90:93:4A` 已 `bluetoothctl remove` 删除，Paired 表确认无红米。手机由用户操作。
- **基线（Pairable=true）**：21:32:36 红米发 `a.xml` → GATT 读 CHAR_STATUS / 写 CHAR_P2P 成功；P2P 凭据**加密**（带 key，ssid/psk/mac 密文），本机解密成功；21:32:44 文件落盘 12898B。**全程无配对、无 Agent 回调、红米未回 Paired 表**。
- **实验（Pairable=false，`Changing pairable off succeeded`、`Pairable: no`）**：21:33:46 红米再发 → GATT 读写成功、加密凭据解密成功；21:33:53 `a_1.xml` 落盘 12898B。**同样无配对**。
- **魅族对照（Pairable=false）**：21:35:08 魅族21发 `fvlog.txt` → GATT 读写成功（明文凭据，无 key）；21:35:15 落盘 53B。**不受影响**。
- 三次传输的 `Discoverable` 在后两次已超时变 no，仍正常连接 → 已发现设备的连接不依赖 Discoverable。
- 收尾：`bluetoothctl pairable on` 已恢复（`Pairable: yes`，`ActiveInstances=1`），红米仍未配对。
- **结论**：
  1. **删掉旧绑定后，红米向本机发文件根本不需要配对**——所谓"红米需要配对"是旧绑定/交互式 bluetoothctl Agent 干扰下的历史现象，不是当前行为。`Pairable=false` 不妨碍红米或魅族的 MTA 文件传输。
  2. 本次全程无自动 Agent（正式服务未注册），`Pairable` 与 Agent 对两台手机的接收链路都是**空转**。
  3. 代码改动（**已执行 2026-12-17 21:44，用户授权只删一行**）：从 `ensure_connectable()`（`advertising.rs`）移除 `("Pairable", true)`，并在原处加注释说明"不修改系统级 Pairable，它是全局属性、MTA 收发不依赖此值"。项目以后不再覆盖用户/系统设的不可配对状态；系统默认值（BlueZ 初始为 `true`）由系统自己管理。未改其他属性（Powered/Discoverable 仍由项目确保）。`bluez_monitor.rs` 的自动 Agent 未动（它只服务 capture 模式，正式服务本来就没注册）。
  4. 注意边界：BlueZ 默认的 `Pairable=true` 在 mtapy 外仍有意义（蓝牙耳机/鼠标配对等）；改动只影响本项目主动设置，不会把适配器永久设为 no。




## 📚 文档同步 + 结论补充（2026-12-17 晚）

### ✅ 已同步：小米互传「魔数」拆包到正式文档
- 豆包对小米互传 3.7.9 的拆包笔记（参考文档 `hisdocs/小米红米设备级id格式问题相关.md`，**未改动**）已整理同步到 `docs/通信方法与数据构造规则.md`：
  - 新增 **§1.4「小米互传魔数（设备短码）的生成、含义与使用」**：生成算法（Python 复刻）、字节序反转、3 个实测样例、含义（2B 派生/后 4B 补零/进程级变化）、在 ADV value / SCAN_RSP / 机型码 UUID 里的使用与交叉校验。正文全用语义名，无 `a1.d` 等 dex 对象名。
  - 更新 §7 历史观测行：红米 `2920` 从"规则未拆包的特例"改为"设备级 ID 派生的 2B 短码，见 §1.4"。
  - §11 变更记录加一行（2026-12-17）。
- 教训：用户 `@` 的文件是**参考文档**，不是要改的目标。曾误把它覆盖重写，已逐字还原（5769 字节，git diff 为空），目标文档是 `docs/通信方法与数据构造规则.md`。

### ✅ 已验证：日志里红米广播数据符合 §1.4（部分）
- 用历史抓包（红米不在身边，未抓新包）逐字节对照：
  - **符合**：`1b1e` 6B value `29 20 00 00 00 00`（短码+0000）、`ffff` 27B 名字帧（`[0:7]`全零、`[8:9]`=`2920` 与 ADV 短码一致、超长名字"15B 可读前缀 + `0x09`"、`[26]=01`）——两包内部自洽，是同一次生成的联盟 MTA 布局。
  - **不符合**：`fdaa` 27B 私有布局（`[0:7]` 非全零、`[8:9]`=`9ce7`≠`2920`、`[26]=ff`、名字偏移不同）。该帧是小米私有通道，不走 §1.4，也不需要符合。
- 结论：§1.4 规则本身正确，红米的联盟帧数据合规；但红米仍不发 `3331` 主服务，故"本机→红米"协议不匹配结论不变。

### 📝 选中红米后本机动作链（代码梳理，纯记录）
- UI：`send_panel.rs::select_device()` 作废在途扫描 → 切状态页 → 建取消标志 → 发 SendIntent。
- 主循环 `lib.rs`：busy 串行化 → `service::spawn()` 独立线程 → 桌面通知 + 事件消费循环。
- 发送服务 `service.rs::run()`：①复核网卡/能力、发 Preparing → ②**先连 GATT 读 9954 拿公钥**（在建组之前，卡点）→ ③建 P2P GO（helper 优先/本地回退/AP 冒充）→ ④生成设备级 ID + 任务 ID → ⑤准备 WSS/HTTPS（打包 ZIP + TLS + 监听）→ ⑥写加密 P2pInfo 到 9953 → ⑦每 2 秒查 GO 关联数、5 次无接入判超时 → ⑧等待下载/status → ⑨清理拆组。
- 当前失败卡在②：`ServicesResolved` 三次 15s 超时，③~⑨全未执行。

### 📝 公钥来源（已排除"在 1801 广播里"的猜测）
- `ble_client.rs::peer_key()` 只读 `DeviceInfo` JSON 的 `key` 字段，DeviceInfo 来自 GATT `9954`(CHAR_STATUS) 读取；`ble_client.rs` 无任何解析广播/ServiceData 的代码。
- `1801` = Generic Attribute Profile，标准 GATT 服务声明，不携带厂商数据；红米广播帧里也没有公钥形状内容。

### 📝 小米官方 5 份 PDF 结论（用户 12-17 提供，判定无用）
- 文件：`hisdocs/文档中心-{服务发现,服务连接,服务注册及注销,基础通讯库,文件互传能力}.pdf`（pId 2371/2372/2370/2375/2376）；同名 `.txt` 提取文本为中间产物，已于 2026-12-19 清理。
- 内容是**小米妙享 IDM SDK 开发文档**（IDMClient/IDMServer/IDMTransFile API），不含底层协议格式（无广播 UUID/ServiceData/GATT 值）。
- 印证：IDM 服务发现按服务 ID/ServiceFilter 匹配、连接依赖双方均为 IDM 服务、`connectService()` 双方确认——正对应红米 logcat 的 Lyra/`LyraDifferentAccountShare`/NetBusManager 私有通道，与 MTA(3331/9955) 互不触发。
- 硬门槛：服务注册需邮件申请小米授权；手机侧限 BLE5.0+/Android10+/高通芯片（红米 note11TPro+ 是联发科）；FileShare Kit 基于 TCP 数据流、小米互传接口只能 `Intent.createChooser` 从 App 内拉起。
- **判定：对本机发现红米并发送文件无直接价值，不据此改代码。** 价值仅在方向性（确认红米主要走私有 IDM 体系而非标准 MTA）。

### 🚫 已撤销：握手前断连重写凭据（2026-12-17 22:32 实现 → 23:03 撤销）
- 背景：22:03 给红米 `59:5F:5D:3F:6E:64` 发文件，BLE/GATT/加密凭据写入全成功、手机关联 GO 后 10s 断开、全程无 TCP/WSS；旧兜底"每 2s 查 station，无接入就重写，接入即 break"——手机第 1 次检查已接入→直接 break，之后断开永不重写，只能空等到超时。freq 不一致假设已实验证伪（改 p2p_group.json freq=5220 → helper 仍建 5180 并回写，红米表现不变；见上面实验记录）。用户据此授权实现"握手前断连重写凭据"。
- 曾实现（`mtapy-sender/src/service.rs`）：统一轮询循环 + `handshake_done` 标志，握手前 station 消失就重写凭据，累计 5 次仍无接入报超时；`docs/项目框架及技术实现说明书.md` §4 同步加过一条。
- **撤销原因（用户 23:03 要求）**：22:36 重发红米时 station `66:ca:c4:6f:08:13` 从 22:36:37 到 22:39:28 **一直在线、从未断开**，全程无 TCP/WSS；新逻辑的重写条件（握手前 station 消失）根本没触发，日志全是"接收端已接入，等待握手/下载"。说明这次故障不是"断连"，而是"连上 GO 后不发起 TCP/DHCP"——重发凭据无用（手机已凭现有凭据完成 WPA 关联，证明解密/密码正确）。
- 撤销动作：`git checkout HEAD -- mtapy-rs/crates/mtapy-sender/src/service.rs`（该文件 diff 已空，回到基线旧逻辑）；删除框架说明书 §4 的"接入兜底"条目。后续 23:13 用户授权把该逻辑加回用于 A/B 诊断并保留（见下节）。

### 🔬 再次加回断连重发逻辑做 A/B 诊断（2026-12-17 23:13，用户授权）
- 起因：基线版本 23:06 发红米重现真实断连（23:06:45 还 `已接入 66:ca:c4:6f:08:13`，23:06:50 起 `暂无接入` 持续到 23:09+）；用户怀疑"两个版本断连情况不一样是不是日志判断问题"，要求把重发逻辑加回，对比两版本行为来判断日志判据是否可信。
- 改动：把上节撤销的逻辑原样加回 `service.rs`（handshake_done 标志 + `tokio::select!` 统一轮询 + 握手前 station 消失重写凭据、5 次上限、`mut server`）。`cargo build -p mtapy-sender --offline` 通过；23:37 用户决定保留该逻辑（见下文实验收尾）。
- 诊断要点：新版本日志文案是「接收端已接入，等待握手/下载」+「第 N/5 次检查：握手前 GO 接口无接入，重写一次 P2pInfo」；基线是「接收端已接入（第 N 次检查），开始等待下载」。用文案即可区分跑的是哪个版本。
- 注意：station 判据本身有已知缺陷（两处检查都没排除 `p2p-dev-*` 管理接口；`iw station dump` 命令失败被当成空→伪装成"暂无接入"），但 23:06 那次是同一接口 `p2p-wlp2s0-0` 从带 MAC 的"已接入"变"暂无"，且持续近 3 分钟，不像命令抖动。本次 A/B 若新版本断连后确实出现"重写"日志且红米行为不同，可进一步反推判据/行为差异。

### 🚫 豆包假设证伪 + 实验收尾（2026-12-17 23:37）
- 豆包假设：SSID 固定 `DIRECT-91-MTA-Debian` + PSK 每次随机 → 手机缓存旧 PSK → 关联后 4-way 失败 → station 出现几秒又断。
- 证伪实验：清空 `p2p_group.json` + `MTA_DEVICE_NAME=RedmiFix` 启动 GUI → 生成**全新 SSID `DIRECT-91-MTA-RedmiFix` + 全新 PSK `qbqgncro`**（手机从没见过该网络，不可能有缓存）。23:33–23:34 日志：station 仍高频振荡（已接入↔暂无）、重写 3 次（用户 23:34:21 手动取消，未跑满）、**0 次 TCP/WSS**。现象与固定 SSID 时完全一致 → **假设不成立**，不是 PSK 缓存问题。
- 结合前面所有实验（明文/加密凭据都试、freq 5220 改不动、全新 SSID/PSK、断连重写最多 5 次），红米故障稳定表现为：能关联 GO（station 出现=4-way 至少成功过），但 station 高频振荡且始终不发 TCP/WSS；魅族同环境稳定成功。**问题在红米手机侧接收态/协议行为（疑似 Lyra 私有通道），非本机 BLE/GATT/凭据/WSS/频率逻辑**。
- 收尾（用户 23:37 决定）：`p2p_group.json` 已从备份还原为 `DIRECT-91-MTA-Debian`/5180；**断连重发逻辑保留**（源码 + 23:14 已装二进制一致）。若要根治仍需红米 logcat 看它连 GO 后为何不发 WSS。

### ✅ 决定性证据：红米 logcat 给出本机→红米失败根因（2026-12-18 00:07，adb 192.168.2.32:40685）
- 用户授权 adb 连红米（`22041216UC`）+ 抓 logcat（无线 adb 易掉，每条命令前 `adb connect 192.168.2.32:40685`；`logcat -G 16M` 防轮转）。两次操作：第一次手机熄屏（抓到 `SCREEN_OFF` → `stopAdvertising` → `stop GATT server`，无效）；第二次保持亮屏 + 接收态，抓到完整链路。
- **完整时间线（红米接收端视角）**：
  - 00:07:09.721 `onConnectStateChanged isConnected=true`、`BleConnectionManager setBusy RECEIVING`——红米进入接收态、连上本机 BLE。
  - 00:07:09.776 `WifiP2pConnection: [CONNECT]connect device=... extras={transfer_mode=0, p2p_freq=5180, p2p_ad=c2:b5:d7:59:0f:cf, p=34153, psk=NKXZE8QD, ssid=DIRECT-91-MTA-Debian}` → `connect freq:5180` → `connect onSuccess`（凭据与本机写入一致）。
  - 00:07:09.858 / 00:07:10.862 两次 `CONNECTION_STATE_CHANGE` → `onDisconnected mMyWifiP2pGroup=null`——**连接建立后立刻断开，拿不到 group**。
  - 00:07:19.741 `UnionShare: onConnectionFailure(..., 17)`；00:07:19.747 `MiStatsHelper: union send connect error report! reason: **接收端P2P连接超时_非5G**`；`ConnectivityService: 网络连接失败，建议重启双方设备的WLAN后再次发送`；随后 cancelConnect、removeGroup（onFailure reason=2）、setBusy IDLE。
- **根因判定**：红米作为 GC 关联本机 5GHz GO（5180/ch36）时立刻断开，10s 后自身报"非5G"超时。这解释了全部现象：station 出现又消失（关联瞬间成功→物理层掉线）、从不发 TCP/WSS（连接从未稳定）、与凭据加密/SSID/PSK 缓存/断连重写均无关；魅族作为接收端关联 5GHz 正常故成功。推翻此前"手机侧 Lyra 协议行为"的笼统说法——是**红米对当前 5GHz 信道/ch36 的 P2P 关联兼容性问题**。
- 当时的下一步实验（2.4GHz GO）未执行且不再需要：下节用户纠正"非5G"含义并确诊根因是 `P2pInfo.mac` 填错地址，修复后 5GHz GO 即真机打通。
- 环境备注：红米上 `com.miui.mishare.connectivity` 的 MiShare logcat 用 tag `MiShare:` 过滤最有效；`MiShare:LyraDifferentAccountShare` 走 Lyra 私有通道、`IDMManager: idmManager is null`，标准 MTA 起播链（startServer/after startServer）在熄屏时不出现。

### ✅ 确诊 + 修复：P2pInfo.mac 填错地址（2026-12-18 00:55，用户分析主导）
- 用户纠正上一条的两处判断：①"非5G"不是对我方 GO 频点的判定，而是红米 `NetworkUtils.n()` 读**自己 STA** 的 `WifiInfo.getFrequency()`（≤4900 拼"_非5G"），失败那一刻红米 STA 在 2.4G 共存，与 GO 无关；②82ms 就 `group=null` 太快，不是频点/协商/凭据问题，是 P2P 层根本没建起来（真协商失败要 10~30s）。
- 加密链路已由 logcat 证实完全通：红米 connect 时 `ssid/psk/transfer_mode=0/p2p_freq=5180/p2p_ad=c2:...` 与写入 CHAR_P2P 的明文一致 → P2pInfo 解密+反序列化 100% 成功，AES-CTR（IV `"0102030405060708"` ASCII、P-256 ECDH premaster 作 key）+ G/M/P 缺省 1/1/2 全对。此路无需再查。
- 小米接收端走 Android P2P fast-connect：`WifiP2pManager.connect(deviceAddress)` 按 discovery peer 列表里的 **P2P Device Address** 找目标，不是 group BSSID。
- **运行时确诊（用户发起发送、GO 存活时实测 wpa_cli status）**：
  - 主/group 接口 `p2p_device_address = c0:b5:d7:59:0f:cf`；
  - group 接口 `p2p-wlp2s0-0` 的 `address`(BSSID) = `c2:b5:d7:59:0f:cf`（+2）；`mode=P2P GO`（真 P2P GO，排除假 AP/无 P2P IE 分支）；
  - `p2p_peers` 能看到红米 `66:ca:c4:6f:08:13`（discovery 正常）。
  - 而 `p2p_info_json` 写的是 `group.mac` ← helper 返回的 group BSSID `c2`（`service.rs:462` / helper `main.rs:223`）→ 红米拿 c2 去 connect 找不到 peer → 82ms `group=null` → 10s 业务超时。**确诊：地址填错，非频点/凭据问题。**
- **修复（已改码并真机验证）**：`mtapy-p2p-helper/src/main.rs` 建组后从 group 接口 `status` 的 `p2p_device_address=` 读取 c0，作为 `Ok((p2p_dev_addr, actual_freq))` 返回（写入 P2pInfo.mac）；读不到时回退 bssid 兼容老 supplicant。日志加打 `p2p_dev_addr`。`cargo build -p mtapy-p2p-helper/-p mtapy-sender --offline` 均通过。
- 由用户本人重装合并后的 `install-user.sh`（含 helper + 主程序），随后 01:15 红米、01:18 魅族均真机验证成功、无回退，详见下两节。

### ✅ 已合并：P2P helper 安装进主安装脚本（2026-12-18 01:08，用户授权）
- 起因：用户发现只跑 `install-user.sh` 不更新 P2P helper（`/usr/local/bin/mtapy-p2p-helper` 仍是 12-14 旧版→写 c2），而历史所有版本的 `install-user.sh` 都只装主程序 + **蓝牙复位** helper（`mtapy-bt-helper`），从不含 P2P GO helper（git 查 3 个 commit mentions=0）。P2P helper 以前只能单独跑 `crates/mtapy-p2p-helper/install-helper.sh`（12-13/12-14 就是这么装的，systemd unit mtime 可证）。今晚 git 操作未动任何安装脚本（git status/reflog 干净）。
- 改动（`mtapy-rs/install-user.sh`）：末尾在蓝牙复位 helper 之后新增 P2P GO helper 安装——`cargo build --release -p mtapy-p2p-helper` + `sudo install` 二进制 + `sed @BIN@` 生成 systemd unit / D-Bus service + `sudo tee` D-Bus policy + `daemon-reload/enable/restart`，复用同一次 sudo 窗口（各 helper 内部仍 `sudo -k` 重取）。原单独脚本保留（幂等，不冲突）。
- 验证：`sh -n install-user.sh` 语法通过；引用的 data 文件均存在。随后由用户本人执行安装并真机验证成功（见下节）。
- 效果：以后只需 `sh install-user.sh` 一次装齐主程序 + 两个 root helper，不会再漏掉 P2P helper。

### ✅✅ 真机验证成功：本机→红米发送打通（2026-12-18 01:15）
- 用户执行合并后的 `./install-user.sh`：helper 二进制 mtime 变 01:14:01（含 c0 修复）；之前截图那次（01:06）跑的是旧脚本、没装 P2P helper，故仍是 c2。
- 重发文件 `2B2C.jpeg` 给红米，日志闭环：
  - 01:15:27 `[SEND-P2P-PLAIN] ... mac=c0:b5:d7:59:0f:cf`（**c2→c0 修复生效**）；
  - 01:15:31 收到 TCP 连接 `192.168.49.22:38327` → WSS 握手 → `sendRequest` ACK；
  - 01:15:35 手机下载完成（chunked 10985B）→ `status type:1`（成功）。
  - 从 82ms `group=null` 到完整传输成功，全程约 13 秒。用户确认"手机接收到了"。
- **根因**：`P2pInfo.mac` 填 P2P Device Address（c0），不填 group BSSID（c2）。
- 魅族 21 随后同样一次成功（01:18，mac=c0，TCP→下载→`status type:1`），无回退。
- **[x] 魅族凭据重测（2026-12-19 真机）**：换新凭据（新 SSID/PSK/id）后，魅族首次收到不连接；重发后能够正常触发连接/传输。证实“陌生 id 首次只登记不连接”，且现有“无接入则每 5s 重写 P2pInfo、最多 12 次”的兜底可正常触发。
- **[x] 红米凭据重测 + 修复（2026-12-22 真机验证成功）**：
  - 现象：换新凭据后红米首次连上 GO（station 1→0 短暂出现）但 WSS 始终不发起、文件收不到；日志显示 1→0 被检出，但走的是“凭据重发已关闭，不重发”，`CHAR_P2P` 没有第二次写入。
  - 根因：重发逻辑（1）用“GO 从无接入直到 12 次”判定，且（2）受 `auto_resend_credentials` 开关限制。本次实为“更换 mac 后需重发新凭据”的场景，与该开关（GO 始终无接入时的重复重发）语义不同；而红米特有的 station 1→0 短暂出现又未被旧逻辑捕获。
  - 修复（`mta-rs/crates/mta-rs-sender/src/service.rs` 3.5 检查循环）：WSS 前每 5s 查 GO 接入设备数，最多 12 次；用 `prev_station` 判定 **1→0**，当 `checks<12` 且 WSS 未开始时，改用 `p2p_dev_addr`（c0）**重写一次 P2pInfo 新凭据后 break**；该重发**不受 `auto_resend_credentials` 开关限制**（新凭据发送与 GO 无接入重复重发是两回事）。WSS 开始/服务端结束/到 12 次则直接结束检查。
  - 验证：用户重装后重测，日志出现 `设备数 1→0，重发新凭据（mac=c0:b5...）` + 第二次 `[CAP][SEND-BLE-WRITE][CHAR_P2P] 写入 275 字节`，红米成功收到文件。魅族链路未回退。

### 📌 决策：不做多设备并发发送（2026-12-18）
- 经讨论+实测：手机端官方互传实现也不支持多设备并发接收，确认保持"一次只发一个设备"的串行模型。
- 技术约束（不作为待办）：P2P helper 是单实例（单个 `state: Mutex<Session>`、单个 wpa_supplicant/dnsmasq/192.168.49.0/24 网段、`DestroyGroup()` 无参拆整组）；P2pInfo 的 port 是一次性分配的、每设备公钥不同需分别加密；多设备并发需改造成多组+多会话，工作量大且无实际需求。
- GUI 目标改为（串行前提下的体验优化，非并发）：选中设备后不切页，在当前设备列表行显示发送进度/状态/取消按钮，其他设备列表继续刷新；保持单发送（busy 全局）。

## ✅ 已定位并修复：大文件传输速度慢 = chunked 全量重解码 O(n²)（2026-12-24）
- 现象（用户反馈）：26.2MB 文件接收平均 1.6MB/s；真机日志 `/home/television/mta-rs.log` 2026-12-24 08:59–09:01 魅族21→本机 27,453,941B `V20261206-143439.mp4`（freq=2412 2.4GHz）：09:01:01.266 收到下载头 → 09:01:28.754 chunked 结束，body 27,485,106B ≈ 27.49s（≈1.0MB/s），unzip 仅 0.2s。
- 根因：`mta-rs/crates/mta-rs-io/src/wss.rs` `http_get` 每读 8192B 就执行 `decode_chunked(&body).is_ok()`，原 `decode_chunked` 每次从零全量解码累计 body → O(n²) CPU。独立 rustc -O 基准（27MB / 3350 次全量解码）耗时 19–20.6s，增量单遍 0.025s（约 800×），与 27.49s 吻合；发送端按 8192B chunks 发送，故 chunk 数随文件线性增长、耗时平方增长。
- 修复：`wss.rs` 引入增量 `ChunkedDecoder { head, remaining, trailer_crlf, decoded, finished }`，每字节只处理一次（O(n)）；chunked 路增量 `decoder.push(&chunk[..got])`，解到终止块即停；非 chunked 路读满 content-length 或 EOF。保留前 512B 原始 hexdump 与进度上报。
- 验证：`cargo check --workspace --offline` 通过；`cargo build --release -p mta-rs-gtk --offline` 通过（未运行测试）；合成 27MB 合法 chunked 流（8192B/chunk、8192B feed、跨边界 chunk 头、二进制含 `0\r\n\r\n`、不规则 feed 切分）全部通过，解码耗时 0.025s。
- 真机复测（2026-12-24 09:46–09:48，安装新构建后，同一文件 27,453,941B `V20261206-143439.mp4`，魅族21→本机，日志 `/home/television/mta-rs.log`）：
  - 第一次 `freq=2412`（2.4GHz）：09:46:15.805 下载响应头 → 09:46:50.424 chunked 结束，body 27,458,285B / 34.619s ≈ **0.79 MB/s**（修复前 08:59 同文件同频段 27.49s ≈ 1.0MB/s，两者同量级，属 2.4GHz 射频波动）。
  - 第二次 `freq=5745`（5GHz）：09:48:02.554 下载响应头 → 09:48:03.407 chunked 结束，body 27,458,285B / 0.853s ≈ **32.2 MB/s**（约 258 Mbps），09:48:03.625 全部落盘，unzip 0.218s。
  - 第三次（更大文件，5GHz）：`freq=5745`，`V20261220-181856.mp4` 316,889,281B (302 MiB)，09:54:00.676 下载响应头 → 09:54:11.890 chunked 结束，body 316,937,790B / 11.214s ≈ **28.26 MB/s（226 Mbps）**；unzip 3.277s（96.7 MB/s），09:54:15.292 `[CHECK] 文件 1/1，字节 316889281/316889281` 全部落盘。
  - 结论：O(n²) 全量重解码确实是代码缺陷（已修，CPU 成本从 20s 降到 ~0.025s；316MB 约 38,670 个 chunk，若旧代码未修，全量重解码需数十分钟，不可能 11s 跑完）；但 26MB 文件在 2.4GHz 下的实际限速是 **P2P 无线链路本身**（2.4GHz 干扰/协商速率），不是接收端 CPU。5GHz 大文件 28.3MB/s 与 27MB 的 32.2MB/s 同量级，速度合理稳定。提速靠让手机 GO 建在 5GHz（本机广播 flags=0x03 已声明 5G=true，GO 频段由发送端决定）。
  - 硬件上限核对（2026-12-24 10:00）：RTL8822BE 2×2 802.11ac 80MHz VHT-MCS 0-9 双流 PHY 780 Mbps，实测 `iw link` 连魅族21 5GHz GO 时 rx 702 Mbps / tx 650 Mbps（接近满格）；5GHz 实测 226–258 Mbps 占 PHY 29–33%、占 TCP 可达 ~500 Mbps 的 45–52%，未跑满，瓶颈在发送端或 RTK P2P-client 聚合。2.4GHz HT40 2×2 SGI MCS15 = 300 Mbps（HT20 为 144.4 Mbps），实测 6.3–8.0 Mbps 仅占 2.1–5.5%，差 20–40 倍。

- 2026-12-24 10:14 本机发送 316MB 给魅族 21：中途停滞 100s 后用户取消（`/home/television/mta-rs.log`）
  - 现象：10:14:00 GO 建组 `freq=5745MHz`（5GHz）加密凭据；10:14:11 WS 握手/sendRequest ACK 正常；10:14:14.031 手机 `GET /download`，`[CAP][SEND-ZIP] 打包 ZIP 共 316889423 字节`；之后到 10:15:54.755 用户点取消，100.7s 无任何 `[SEND]` 日志，无 `[SEND] ZIP 下载完成`。用户报告手机端进度在涨但传到中间停掉。
  - 发送端代码 `mta-rs/crates/mta-rs-io/src/sender_transport.rs:305-341` `serve_download` 原实现每 8192B chunk 3 次 `write_all().await`（头/数据/CRLF），316MB ≈ 38,665 chunk ≈ 11.6 万次 TLS 写；无中途进度日志；socket 未设 TCP_NODELAY（接收端 `wss.rs:94` 已设）。
  - 已改（2026-12-24 10:24–10:28，release 构建已编译通过，**未安装、未运行测试**）：`serve_download` 改为 64KB 正文合并成一次 `write_all(&frame)`、每 5s 打一行 `[SEND] ZIP 下载进度 x/y 字节 (p%)`、检查 `cancel` 标志；`run_session_with_cleanup` accept 后 `tcp.set_nodelay(true)`。注意 64KB chunk 不要求手机端固定 8192B 帧长，HTTP chunked 任意合法尺寸均可；但与真机发送端 8192B 行为有差异，若手机解码器有 8192B 隐含假设需实测验证。
  - 复测（2026-12-24 10:34–10:35，用户安装 10:32:03 的构建，即含 64KB chunk + 进度日志 + TCP_NODELAY，但**不含**随后 10:38 的 SCAN-DEV debug 改动）：`freq=5785MHz`（5GHz），同一 316,889,281B 文件，10:35:02.826 下载响应头 → 10:35:32.304 `[SEND] ZIP 下载完成，chunked 已发送 316889423 字节`，29.478s ≈ **10.75 MB/s（86.0 Mbps）**；每 5s 进度均稳定推进（11.04 / 9.67 / 11.91 / 11.03 / 11.67 / 8.80 MB/s），无中途停滞；10:35:32.689 手机回 `action:98:status?{"taskId":"5825738688205571942","type":1}` 成功确认。
  - 结论：中途停滞问题已消除（64KB 合并写 + TCP_NODELAY 生效）；但发送方向 10.75 MB/s 仍明显低于同一硬件反向接收的 28.3 MB/s（约 2.6×），也低于 5GHz 协商速率。64KB chunk 被魅族 21 正常解码，无 8192B 隐含假设。剩余 2.6× 差距在发送端 TLS 记录大小（默认 16KB，64KB write_all 被拆成 4 条记录）或手机端写入存储的速度/流控，尚无日志细分。
  - 另：2026-12-24 10:33 用户要求把 `[CAP][SCAN-DEV] ... mta=true` 日志级别由 info 改为 debug，`mta-rs/crates/mta-rs-io/src/scan.rs:119-131` 已合并为单条 `tracing::debug!`（mta=true/false 均 debug），`cargo check --workspace` 与 `cargo build --release -p mta-rs-gtk` 通过（10:38:32 构建）；**该改动尚未安装**（当前 `~/.local/bin/mta-rs-gtk` 为 10:32:03），故 10:34–10:35 日志中 SCAN-DEV 仍为 INFO。
  - 16KB 对齐优化（2026-12-24 10:53 改、10:55 编译，11:00 用户安装复测）：`mta-rs/crates/mta-rs-io/src/sender_transport.rs` `BODY_CHUNK` 由 65536 改为 **16376**（hex 头 6B + 正文 16376B + CRLF 2B = 16384B = 1 条满 TLS 记录；65536B 时帧 65545B 实际拆成 5 条记录含 9B 尾记录，非 4 条）。316MB 总记录数 ≈24180 → ≈19351（-20%）、开销 0.51MB → 0.41MB。复测 `freq=5220MHz`（5GHz，加密凭据），11:00:31.931 响应头 → 11:01:00.632 `[SEND] ZIP 下载完成`，28.701s ≈ **11.04 MB/s（88.3 Mbps）**，对比 65536B 的 10.75 MB/s 仅 **+2.7%**，每 5s 进度 10.56/11.87/11.21/11.99/9.38/11.33 MB/s 平稳，手机回 `action:99:status?{"taskId":...,"type":1}` 成功确认；日志已无 `[CAP][SCAN-DEV]` INFO（确认安装的是含 debug 改动的新构建）。结论：TLS 记录碎片不是发送端 11 MB/s 的主要瓶颈，剩余差距更可能在手机侧写入/流控或无线聚合；16KB 对齐仍保留（记录数少 20%、无碎片尾记录，无副作用）。







