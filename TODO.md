# 待办 / 已完成记录（2026-12-06）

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

## 待验证

- [ ] 真机发文件：接收/拒绝、进度、完成通知。
- [ ] 文件管理器右键「使用 MTA 发送」唤起发送面板（需重装 desktop 文件）。
- [ ] 真机 BLE 扫描结果在发送面板中的显示（scan-probe 已验证底层）。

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

## 待真机验证

- [ ] BLE 写 P2pInfo 凭据 → 手机连上 WSS → 下载 ZIP → status 完成。
- [ ] 发送进度/完成通知的实际显示。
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
