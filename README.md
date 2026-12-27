# MTA-rs

Linux 上的互传联盟（MTA）协议实现，纯 Rust，与 Android 手机互传文件。通过 BLE 广播/GATT 握手、Wi‑Fi Direct（P2P GO）建组、WSS/HTTPS 会话完成传输，支持加密凭据（P‑256 ECDH + AES‑256‑CTR）。

单仓单分支、后端仅一份：后端 crate 零 GUI 依赖，对外只暴露 `Event`/`Command` 异步通道；CLI（`mta-rs`）与 GTK4/Adwaita（`mta-rs-gtk`）是同一组 API 的两个独立前端，也可按同一契约接入新前端。

代码和实现质量应该不高，全程指挥AI进行，缺少代码review，全程靠方案复盘评审、逻辑审核和测试验证来推进，主要成果测试由人工完成。

docs/内的文档应当足够指导有能力的开发者对基本功能进行全新实现，可以参考。

## 目录结构

```
mta-rs/                 主 workspace（8 个 crate）
  crates/mta-rs-core/   协议常量、品牌映射、共享配置、任务 ID、资源定位
  crates/mta-rs-io/     BLE/GATT、P2P GO、WSS、加解密、扫描、事件定义
  crates/mta-rs-receiver/  接收服务装配
  crates/mta-rs-sender/    发送服务装配
  crates/mta-rs-cli/       CLI 前端（二进制 mta-rs）
  crates/mta-rs-gtk/       GTK4 前端（二进制 mta-rs-gtk）
  crates/mta-rs-p2p-helper/  root helper：P2P GO 建组
  crates/mta-rs-bt-helper/   root helper：蓝牙复位
  resources/            brands.json（core）、icons/brands/icon-map.json 与品牌/托盘/应用图标（GTK，运行时读取）
  install-user.sh       本机用户级安装 CLI + 双 root helper（不入库）
  install-gtk.sh        本机用户级安装 GTK + 双 root helper（不入库）
  uninstall.sh          本机卸载清理（不入库）
  package-deb.sh        构建三个平级 .deb
mta-rs-capture/         独立通信采集诊断工程（不参与主 workspace 构建）
docs/                   框架与技术实现、通信构造规则、交互设计、CLI 说明书、日志文案清单
```

## 依赖

- 编译期：Rust（edition 2021）、`pkg-config`、`libgtk-4-dev`、`libadwaita-1-dev`（只编 CLI 可不需要 GTK dev 包）；打包另需 `dpkg-shlibdeps`、`dpkg-deb`、`awk`、`sed`。
- 运行期：BlueZ、D‑Bus、systemd、polkit、`wpasupplicant`、`dnsmasq-base`、`iw`、`iproute2`、`unzip` 等；发行版包名见 `mta-rs/debian-control.in`。
- 真 Wi‑Fi Direct GO 建组需要 root 或 `CAP_NET_ADMIN`；安装脚本会部署两个 root D‑Bus helper，发送时无需每次弹管理员密码。

## 编译与安装

只编译不安装：

```sh
cd mta-rs
cargo build --release --workspace        # 四个二进制
cargo build --release -p mta-rs-cli      # 仅 CLI（mta-rs）
cargo build --release -p mta-rs-gtk      # 仅 GTK（mta-rs-gtk）
```

用户级安装（本机脚本，不入库；含双 root helper，需 sudo；正式安装推荐下方 deb）：

```sh
cd mta-rs
sh install-user.sh      # CLI：~/.local/bin/mta-rs
sh install-gtk.sh       # GTK：~/.local/bin/mta-rs-gtk + desktop/图标/D-Bus service
sh uninstall.sh         # 卸载清理
```

构建 Debian 包（不需 root，产物写到工作区根目录）：

```sh
cd mta-rs
sh package-deb.sh
# mta-rs-common_0.1.2_amd64.deb  共用资源 + 双 root helper + systemd/D-Bus/polkit 配置
# mta-rs-cli_0.1.2_amd64.deb     CLI 前端（Depends: mta-rs-common）
# mta-rs-gtk_0.1.2_amd64.deb     GTK4 前端（Depends: mta-rs-common）
```

## 使用

CLI（不带子命令即接收待机）：

```sh
mta-rs                                  # 接收：广播 + GATT 常驻，stdin y/n 确认
mta-rs receive [--dir <目录>] [--auto-accept] [--encrypt]
mta-rs send <文件...> [--device <名字或地址>]   # 不带 --device 时交互式选机
mta-rs config <list|get|set|autostart> [键 [值]]
mta-rs reset-bluetooth                  # 蓝牙复位（调 root helper）
```

接收时手机侧打开「互传」→ 选择本机广播名（默认 `MTA-Debian`）→ 发送文件。共享配置位于 `~/.config/mta-rs/config.json`，CLI 与 GTK 互认；运行时资源位于 `${XDG_DATA_HOME:-~/.local/share}/mta-rs/`。

GTK 前端无常驻窗口，由通知 + 托盘驱动：`mta-rs-gtk`。

## 文档

- [项目框架及技术实现说明书](docs/项目框架及技术实现说明书.md)：架构、工程结构、Event/Command 契约、实现与构建安装
- [通信方法与数据构造规则](docs/通信方法与数据构造规则.md)：BLE/GATT/WSS/凭据的逐字节构造与加解密
- [纯 CLI 后端交互说明书](docs/纯CLI后端交互说明书.md)：CLI 命令、终端交互与实现映射
- [交互设计说明书](docs/交互设计说明书.md)：用户流程与界面行为
- [日志文案清单](docs/日志文案清单.md)：日志前缀与文案索引

## 许可

- 源码（Rust、GTK/CLI 程序及构建脚本）：[GPL-3.0](LICENSE-CODE)
- 文档（`docs/` 及协议/逆向笔记）：[CC BY 4.0](LICENSE-DOCS)，允许自由复制、改编与商用，仅要求保留署名（TongWei-TV）
- 品牌图标（`mta-rs/resources/icons/brands/device_*.png`）：提取自魅族互传（`com.meizu.share` 6.1.14）安装包，但图案内容是小米、Redmi、OPPO、realme、vivo、一加、三星、魅族等**各手机厂商自己的商标/logo**，版权与商标权归各对应厂商（并非魅族）所有；本项目仅用于互操作设备识别展示，如需再分发请自行评估商标与版权风险

本项目为独立互操作实现，非官方产品。

### 参考项目

协议研究与设计对照参考了以下开源项目（未复制其源码；各自的版权与许可归原作者所有）：

- [est/mtapy](https://github.com/est/mtapy) — Python MTA 协议实现，GPL-3.0；项目初始阶段用它抓取通信数据并归纳协议规律
- [kmod-midori/CatShare](https://github.com/kmod-midori/CatShare) — Android 互传联盟实现，MIT（Copyright 2025 Midori Kochiya）
- [zheznanohana/nekodrop](https://github.com/zheznanohana/nekodrop) — Windows 上原生收发 AirDrop 及多种互传协议的客户端（含安卓互传联盟 MTA v2，实际未完成实现），GPL-2.0

此外，项目借助 AI 工具对魅族互传与小米互传的 APK 进行拆包分析，归纳广播、GATT、WSS 与凭据规则（结论见 `docs/通信方法与数据构造规则.md`）；除上述品牌图标外，本项目未包含或分发这些 APK 的代码与资源。

本项目与上述项目无隶属关系。
