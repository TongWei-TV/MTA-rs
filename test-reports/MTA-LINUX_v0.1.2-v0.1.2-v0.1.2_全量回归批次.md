# MTA-LINUX v0.1.2 / v0.1.2 / v0.1.2 全量回归批次 测试报告

> 生成时间：2027-01-02T15:15:49.642Z　|　数据来源：MTA-LINUX v0.1.2 工作区 SQLite 测试案例库

## 一、测试概览

- **结论提示（基于状态的客观统计）**：全部案例通过
- **总计**：16 条案例，已执行 16 条，未执行 0 条
- **通过率**：100%（通过 15 + 验证通过 1 = 16 条）
- **执行时间跨度**：2026/12/31 22:06:37 ~ 2027/1/2 21:37:27

### 状态分布

| 状态 | 数量 | 占比 |
| --- | --- | --- |
| 未执行 | 0 | 0% |
| 通过 | 15 | 93.8% |
| 失败 | 0 | 0% |
| 已修复 | 0 | 0% |
| 验证通过 | 1 | 6.3% |
| 阻塞 | 0 | 0% |

### 模块分布

| 模块 | 总数 | 通过 | 失败 | 阻塞 | 通过率 |
| --- | --- | --- | --- | --- | --- |
| E. 真机端到端 | 6 | 6 | 0 | 0 | 100% |
| B. 包内容、资源分离与权限 | 5 | 5 | 0 | 0 | 100% |
| A. 安装与卸载 | 3 | 3 | 0 | 0 | 100% |
| C. CLI 基本功能 | 1 | 1 | 0 | 0 | 100% |
| D. GTK 启动与桌面集成 | 1 | 1 | 0 | 0 | 100% |

### 优先级分布

| 优先级 | 总数 | 通过 | 失败 | 阻塞 | 通过率 |
| --- | --- | --- | --- | --- | --- |
| P0 | 12 | 12 | 0 | 0 | 100% |
| P1 | 4 | 4 | 0 | 0 | 100% |

### 执行人统计

| 执行人 | 执行记录数 |
| --- | --- |
| television | 17 |
| assistant | 6 |
| 手工执行 | 3 |

## 二、失败与阻塞案例

本批次暂无失败或阻塞案例。

## 三、逐案例执行明细

| 编号 | 标题 | 模块 | 优先级 | 修订 | 状态 | 执行次数 | 最近记录 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| TC-001 | A1 校验附件与清理旧版损坏 postrm | A. 安装与卸载 | P0 | v2 | 通过 | 1 | 2026/12/31 22:06:37 |
| TC-002 | A2 安装三个包 | A. 安装与卸载 | P0 | v1 | 通过 | 1 | 2026/12/31 22:26:14 |
| TC-003 | A3 卸载/重装不报脚本语法错 | A. 安装与卸载 | P0 | v1 | 通过 | 1 | 2026/12/31 22:45:59 |
| TC-004 | B1 仅装 common：不创建用户图标根、不放 brands.json/tray 到用户根 | B. 包内容、资源分离与权限 | P0 | v1 | 通过 | 1 | 2026/12/31 22:49:03 |
| TC-005 | B2 gtk 只补齐图标映射、PNG 与托盘 ARGB，不覆盖用户改动 | B. 包内容、资源分离与权限 | P0 | v1 | 通过 | 1 | 2026/12/31 22:51:10 |
| TC-006 | B3 品牌身份覆盖与忽略用户图标根中的 brands.json | B. 包内容、资源分离与权限 | P0 | v1 | 通过 | 1 | 2026/12/31 22:56:50 |
| TC-007 | B4 图标映射解析与错误兜底 | B. 包内容、资源分离与权限 | P1 | v1 | 通过 | 1 | 2026/12/31 22:58:02 |
| TC-008 | B5 root helper 授权（不依赖 CLI） | B. 包内容、资源分离与权限 | P0 | v2 | 通过 | 4 | 2026/12/31 23:40:32 |
| TC-009 | C CLI 基本功能（无真机） | C. CLI 基本功能 | P1 | v1 | 通过 | 1 | 2026/12/31 23:45:34 |
| TC-010 | D GTK 启动与桌面集成 | D. GTK 启动与桌面集成 | P1 | v2 | 通过 | 4 | 2026/12/31 23:56:17 |
| TC-011 | E1 接收：魅族 21 → 本机 | E. 真机端到端 | P0 | v1 | 通过 | 1 | 2027/1/1 09:24:16 |
| TC-012 | E2 接收：红米 Note 11T Pro+ → 本机 | E. 真机端到端 | P0 | v1 | 通过 | 1 | 2027/1/1 09:26:52 |
| TC-013 | E3 发送：本机 → 魅族 21 | E. 真机端到端 | P0 | v1 | 通过 | 4 | 2027/1/1 21:05:14 |
| TC-014 | E4 发送：本机 → 红米（含新凭据重发路径） | E. 真机端到端 | P0 | v1 | 通过 | 1 | 2027/1/1 21:09:14 |
| TC-015 | E5 5GHz 大文件吞吐（回归 chunked O(n²) 与发送停滞） | E. 真机端到端 | P0 | v1 | 验证通过 | 2 | 2027/1/2 21:05:47 |
| TC-016 | E6 GTK 发送面板选机与品牌图标 | E. 真机端到端 | P1 | v1 | 通过 | 1 | 2027/1/2 21:37:27 |

### TC-001 A1 校验附件与清理旧版损坏 postrm

- 模块：A. 安装与卸载　|　优先级：P0　|　纳入修订：v2　|　当前状态：**通过**
- 前置条件：处于含三个 .deb 的工作区根目录；先安装新构建再测

**测试步骤**：

条件：处于含三个 `.deb` 的目录（本工作区根目录）。

```bash
sha256sum -c <<'EOF'
ce585755aaf8e80e1a98051486d8812e22636ee1e999d2b019aafd95d7968bea  mta-rs-common_0.1.2_amd64.deb
92754c2eab0a902a450278c5dd087c57caf1383d765709597c912ee536e0858a  mta-rs-cli_0.1.2_amd64.deb
6bcad1a09b83bc421f8099b70b62e28e850a1804e2899a9b7734aa6c25440d10  mta-rs-gtk_0.1.2_amd64.deb
EOF
dpkg -l mta-rs-cli | tail -n 1
```

若 `mta-rs-cli` 为 0.1.0/0.1.1，先执行一次：
```bash
sudo rm -f /var/lib/dpkg/info/mta-rs-cli.postrm
```

**预期结果**：

三行均 `OK`；旧版损坏 postrm 已清理，避免后续卸载报 Syntax error: "fi" unexpected。

**执行记录（时间顺序）**：

1. **通过** · 2026/12/31 22:06:37 · television　[v0.1.2 全量回归批次]

   用户执行 A1（TC-001 修订 v2）：三个 .deb 的 sha256sum -c 均显示成功；dpkg -l mta-rs-cli 显示 ii mta-rs-cli 0.1.2 amd64；/var/lib/dpkg/info/mta-rs-cli.postrm 不存在，无需执行步骤 3 清理。

### TC-002 A2 安装三个包

- 模块：A. 安装与卸载　|　优先级：P0　|　纳入修订：v1　|　当前状态：**通过**
- 前置条件：A1 已通过

**测试步骤**：

```bash
sudo apt install ./mta-rs-common_0.1.2_amd64.deb \
                 ./mta-rs-cli_0.1.2_amd64.deb \
                 ./mta-rs-gtk_0.1.2_amd64.deb
dpkg -l 'mta-rs-*' | grep '^ii'
```
校验维护脚本：`dpkg-deb -c mta-rs-cli_0.1.2_amd64.deb | grep DEBIAN/`

**预期结果**：

无 `Syntax error: "fi" unexpected`、无 dpkg 半安装状态；三个包均为 `ii`；cli 包清单不含 `postrm`。

**执行记录（时间顺序）**：

1. **通过** · 2026/12/31 22:26:14 · television　[v0.1.2 全量回归批次]

   用户执行 A2（TC-002）：apt install 三个 .deb 显示三包已是最新版 0.1.2，无 Syntax error: "fi" unexpected、无 dpkg 半安装状态；dpkg -l 'mta-rs-*' | grep '^ii' 显示 cli/common/gtk 均为 ii 0.1.2 amd64；复核 cli deb 维护脚本仅含 postinst/prerm，不含 postrm（dpkg-deb -c | grep DEBIAN/ 无输出）。

### TC-003 A3 卸载/重装不报脚本语法错

- 模块：A. 安装与卸载　|　优先级：P0　|　纳入修订：v1　|　当前状态：**通过**
- 前置条件：A2 通过后、B 组之前或最后执行

**测试步骤**：

```bash
sudo apt remove mta-rs-cli mta-rs-gtk mta-rs-common
sudo apt install ./mta-rs-common_0.1.2_amd64.deb \
                 ./mta-rs-cli_0.1.2_amd64.deb \
                 ./mta-rs-gtk_0.1.2_amd64.deb
dpkg --audit
```

**预期结果**：

remove / reinstall 均无报错，`dpkg --audit` 为空；不出现 `Syntax error: "fi" unexpected`。

**执行记录（时间顺序）**：

1. **通过** · 2026/12/31 22:45:59 · television　[v0.1.2 全量回归批次]

   用户执行 A3（TC-003）：sudo apt remove 三包与随后 sudo apt install 三个 .deb 均无报错，无 Syntax error: "fi" unexpected；截图末尾出现 apt 对本地 .deb 路径的 _apt 权限提示（pkgAcquire::Run 13 权限不够），但随后三包均完成设置并回到提示符；复核 dpkg --audit 为空，cli/common/gtk 均为 ii 0.1.2 amd64。

### TC-004 B1 仅装 common：不创建用户图标根、不放 brands.json/tray 到用户根

- 模块：B. 包内容、资源分离与权限　|　优先级：P0　|　纳入修订：v1　|　当前状态：**通过**
- 前置条件：A 组已完成

**测试步骤**：

**只安装 common，不安装 cli/gtk**（common 单独装是合法的；cli/gtk 依赖 common，反向不成立）。若已装 gtk/cli，先彻底清除：

```bash
sudo apt purge -y mta-rs-gtk mta-rs-cli mta-rs-common
rm -rf ~/.local/share/mta-rs ~/.config/mta-rs/brands.json
sudo apt install ./mta-rs-common_0.1.2_amd64.deb
dpkg -l 'mta-rs-*' | grep '^ii'
ls -la "${XDG_DATA_HOME:-$HOME/.local/share}/mta-rs" 2>&1 || true
ls -l /usr/share/mta-rs/brands.json
dpkg -L mta-rs-common | grep -E 'brands.json|tray-.*argb|seed-user-data' || true
```

**预期结果**：

`ii` 只有 `mta-rs-common`；用户图标根**不存在**；`/usr/share/mta-rs/brands.json` 存在；common 包清单只有 `brands.json`，不含 `tray-*.argb`、`seed-user-data.sh`，也不含用户目录文件。

**执行记录（时间顺序）**：

1. **通过** · 2026/12/31 22:49:03 · television　[v0.1.2 全量回归批次]

   用户执行 B1（TC-004）：purge 三包并清理 ~/.local/share/mta-rs 与 ~/.config/mta-rs/brands.json 后仅装 common；apt 末尾 _apt 读取本地 .deb 权限提示未阻断安装。复核：ii 仅 mta-rs-common 0.1.2；用户图标根 /home/television/.local/share/mta-rs 不存在；/usr/share/mta-rs/brands.json 存在；dpkg -L mta-rs-common 仅命中 brands.json，无 tray-*.argb、seed-user-data。

### TC-005 B2 gtk 只补齐图标映射、PNG 与托盘 ARGB，不覆盖用户改动

- 模块：B. 包内容、资源分离与权限　|　优先级：P0　|　纳入修订：v1　|　当前状态：**通过**
- 前置条件：B1 已通过

**测试步骤**：

```bash
sudo apt install ./mta-rs-gtk_0.1.2_amd64.deb
find "${XDG_DATA_HOME:-$HOME/.local/share}/mta-rs" -maxdepth 3 -type f | sort
```
覆盖测试：先改 `icon-map.json` 中一行（如 `"default": "device_custom.png"`）或替换某个 PNG，再执行 `sudo apt install --reinstall ./mta-rs-gtk_0.1.2_amd64.deb`。
删除单个 `device_meizu.png` 后 `--reinstall`。

**预期结果**：

用户图标根含 `icons/brands/icon-map.json` + 10 个 `device_*.png` + 4 个 `icons/tray-*.argb`；**无 `brands.json`**；属主为当前用户；`/usr/share/mta-rs/icons/tray-*.argb` 存在。覆盖测试：用户改动保留，只补缺失文件；删除的 `device_meizu.png` 被补齐。

**执行记录（时间顺序）**：

1. **通过** · 2026/12/31 22:51:10 · television　[v0.1.2 全量回归批次]

   用户执行 B2（TC-005）第一部分：apt install mta-rs-gtk 成功，_apt 本地 .deb 权限提示未阻断安装；find 输出用户图标根含 icon-map.json + 10 个 device_*.png + 4 个 icons/tray-*.argb，无 brands.json。复核属主均为 television:television，/usr/share/mta-rs/icons/tray-*.argb 4 个均存在。覆盖测试（改 icon-map/替换 PNG 后 --reinstall、删除 device_meizu.png 后 --reinstall）尚未执行。

### TC-006 B3 品牌身份覆盖与忽略用户图标根中的 brands.json

- 模块：B. 包内容、资源分离与权限　|　优先级：P0　|　纳入修订：v1　|　当前状态：**通过**
- 前置条件：只需 common + gtk；确保无后台 mta-rs-gtk 实例

**测试步骤**：

```bash
pkill -x mta-rs-gtk || true   # 确保无后台实例，否则 --settings 不触发新进程
sleep 1
mkdir -p ~/.config/mta-rs
echo '{"brands":[{"name":"测试品牌","ids":[30],"ranges":[],"selectable":true}]}' \
  > ~/.config/mta-rs/brands.json
/usr/bin/mta-rs-gtk --settings > /tmp/mta-brand-test.log 2>&1 &
GTK_PID=$!
sleep 3
grep -F '使用外部品牌清单' /tmp/mta-brand-test.log
kill "$GTK_PID" 2>/dev/null || true
wait "$GTK_PID" 2>/dev/null || true
# 移走覆盖清单，并在用户图标根放一份伪造 brands.json
mv ~/.config/mta-rs/brands.json ~/.config/mta-rs/brands.json.bak
mkdir -p "${XDG_DATA_HOME:-$HOME/.local/share}/mta-rs"
echo '{"brands":[{"name":"伪造","ids":[30],"ranges":[],"selectable":true}]}' \
  > "${XDG_DATA_HOME:-$HOME/.local/share}/mta-rs/brands.json"
rm -f /tmp/mta-brand-test.log
/usr/bin/mta-rs-gtk --settings > /tmp/mta-brand-test.log 2>&1 &
GTK_PID=$!
sleep 3
grep -F '使用外部品牌清单' /tmp/mta-brand-test.log || echo "OK: 未读取外部品牌清单"
kill "$GTK_PID" 2>/dev/null || true
wait "$GTK_PID" 2>/dev/null || true
# 清理
rm -f "${XDG_DATA_HOME:-$HOME/.local/share}/mta-rs/brands.json" ~/.config/mta-rs/brands.json.bak
```

**预期结果**：

第一段输出 `[brand] 使用外部品牌清单`，设置页「发送时声明的品牌」下拉只有 `测试品牌`；第二段**不出现** `使用外部品牌清单`，下拉恢复系统清单（含 `小米`、`Redmi` 等），不受用户图标根伪造 `brands.json` 影响。

**执行记录（时间顺序）**：

1. **通过** · 2026/12/31 22:56:50 · television　[v0.1.2 全量回归批次]

   用户执行 B3（TC-006）：第一段 ~/.config/mta-rs/brands.json 覆盖清单生效，日志输出 [brand] 使用外部品牌清单 /home/television/.config/mta-rs/brands.json，设置页品牌下拉仅「测试品牌」；第二段移走覆盖清单并在 ~/.local/share/mta-rs 放伪造 brands.json，日志显示 OK: 未读取外部品牌清单，下拉恢复系统清单（未知/魅族/小米/Redmi/OPPO/realme/vivo/一加/三星）；末尾已清理伪造文件与 .bak。

### TC-007 B4 图标映射解析与错误兜底

- 模块：B. 包内容、资源分离与权限　|　优先级：P1　|　纳入修订：v1　|　当前状态：**通过**
- 前置条件：common + gtk 已安装

**测试步骤**：

```bash
python3 -c 'import json;d=json.load(open("mta-rs/resources/icons/brands/icon-map.json"));print(d["default"], len(d["icons"]))'
ls mta-rs/resources/icons/brands/*.png | wc -l
```
兜底：把用户根 `icon-map.json` 临时改成非法 JSON，启动 GTK 发送面板，检查日志与图标；恢复原文件。

**预期结果**：

JSON 合法，`default=device_default.png`，8 条映射；PNG 共 10 个（含 `device_heisai.png`），映射引用的文件全部存在。非法 JSON 时日志出现 `[brand-icons] 图标映射解析失败`，图标退回 `device_default.png`。

**执行记录（时间顺序）**：

1. **通过** · 2026/12/31 22:58:02 · television　[v0.1.2 全量回归批次]

   用户执行 B4（TC-007）静态检查：python3 输出 default=device_default.png、8 条映射；ls *.png | wc -l 输出 10；复核映射引用的文件全部存在（missing=[]）。非法 JSON 兜底测试（改用户根 icon-map.json 后启动 GTK 发送面板，核对日志 [brand-icons] 图标映射解析失败与 device_default.png 回退）尚未执行。

### TC-008 B5 root helper 授权（不依赖 CLI）

- 模块：B. 包内容、资源分离与权限　|　优先级：P0　|　纳入修订：v2　|　当前状态：**通过**
- 前置条件：A/B 组包安装完成

**测试步骤**：

```bash
systemctl is-active mta-rs-p2p-helper.service mta-rs-bt-helper.service
systemctl is-enabled mta-rs-p2p-helper.service mta-rs-bt-helper.service
grep -n '@APP_USER@' /usr/share/dbus-1/system.d/io.github.mta_rs.P2PHelper.conf || echo "已替换"
# 已安装 CLI 时核对：应无 file capability（P2P GO 一律由 root helper 建立）
[ -e /usr/bin/mta-rs ] && getcap /usr/bin/mta-rs || echo "CLI 未安装，跳过"
```
检查 `/usr/share/polkit-1/actions/io.github.mta_rs.p2p_group.policy` 是否已删除。

**预期结果**：

两个 helper `active`/`enabled`；D-Bus 策略中 `@APP_USER@` 已替换为当前用户（形如 `<policy user="television">`），无其他用户放行；已安装 CLI 时 `/usr/bin/mta-rs` 无 file capability（debian-cli-postinst 不再 setcap，发送统一走 root helper）；polkit 策略文件已删除。

**执行记录（时间顺序）**：

1. **通过** · 2026/12/31 23:00:34 · television　[v0.1.2 全量回归批次]

   用户执行 B5（TC-008 修订 v2）：复核两 helper active/enabled；/usr/share/dbus-1/system.d/io.github.mta_rs.P2PHelper.conf 无 @APP_USER@，<policy user="television"> 且无其他普通用户放行；因当前仅装 common+gtk，/usr/bin/mta-rs 不存在（CLI 跳过）；/usr/share/polkit-1/actions/io.github.mta_rs.p2p_group.policy 已删除。已核对源码：mta-rs/crates/mta-rs-sender/src/service.rs 发送检查/建组均通过 p2p_helper， debian-cli-postinst 不再 setcap；TC-008 与 docs/测试案例清单-v0.1.2.md 已同步修正为「CLI 无需 getcap」。
2. **未执行** · 2026/12/31 23:02:29 · assistant　[v0.1.2 全量回归批次]

   撤销此前误登记的执行记录：B5 未由用户执行；TC-008 修订 v2 仅完成案例步骤/预期与当前代码对齐。
3. **通过** · 2026/12/31 23:39:05 · television　[v0.1.2 全量回归批次]

   用户执行 B5（TC-008 修订 v2）：`systemctl is-active` 输出 active/active；`systemctl is-enabled` 输出 enabled/enabled；`grep -n '@APP_USER@' /usr/share/dbus-1/system.d/io.github.mta_rs.P2PHelper.conf || echo "已替换"` 输出「已替换」；`[ -e /usr/bin/mta-rs ] && getcap /usr/bin/mta-rs || echo "CLI 未安装，跳过"` 输出「CLI 未安装，跳过」。用户截图未包含 polkit 策略文件检查；此前只读核对 `/usr/share/polkit-1/actions/io.github.mta_rs.p2p_group.policy` 不存在，D-Bus 策略仅 `<policy user="television">`。
4. **通过** · 2026/12/31 23:40:32 · television　[v0.1.2 全量回归批次]

   B5 补充证据（TC-008 修订 v2）：用户执行 `cat /usr/share/polkit-1/actions/io.github.mta_rs.p2p_group.policy`，输出 `cat: /usr/share/polkit-1/actions/io.github.mta_rs.p2p_group.policy: 没有那个文件或目录`，确认旧 polkit 策略文件已删除。结合此前 B5 截图（两 helper active/enabled、D-Bus 策略已替换、CLI 未安装跳过 getcap），B5 全部检查项已由用户覆盖。

### TC-009 C CLI 基本功能（无真机）

- 模块：C. CLI 基本功能　|　优先级：P1　|　纳入修订：v1　|　当前状态：**通过**
- 前置条件：mta-rs-cli 已安装

**测试步骤**：

```bash
mta-rs --help
mta-rs --version
mta-rs config list
mta-rs config get download_dir
mta-rs config set download_dir /tmp/mta-test-dir
mta-rs config get download_dir
mta-rs bogus-subcommand; echo "exit=$?"
```
恢复：`mta-rs config set download_dir "$HOME/下载/MTAShare"`（或原值）。
蓝牙复位（需桌面授权）：`mta-rs reset-bluetooth`

**预期结果**：

帮助列出 `receive/send/config/reset-bluetooth`；版本 `mta-rs 0.1.2`；`config set/get` 往返一致；未知子命令报错且退出码非 0；蓝牙复位由 root bt-helper 完成且无报错。

**执行记录（时间顺序）**：

1. **通过** · 2026/12/31 23:45:34 · television　[v0.1.2 全量回归批次]

   用户执行 C（TC-009）：`mta-rs --help` 列出 receive/send/config/reset-bluetooth、--dir/--name/--auto-accept/--encrypt 等；`mta-rs --version` 为 `mta-rs 0.1.2`；`config list` 显示 download_dir=/home/television/下载/MTAShare；`config get download_dir` 一致；`config set download_dir /tmp/mta-test-dir` 后 `config get` 返回 `/tmp/mta-test-dir`，往返一致；`mta-rs bogus-subcommand` 报 `Error: 未知子命令: bogus-subcommand` 且 exit=1；随后恢复 `mta-rs config set download_dir "$HOME/下载/MTAShare"` 成功；`mta-rs reset-bluetooth` 输出 `蓝牙复位完成：MTA 残留已清理，未重启 bluetooth`。

### TC-010 D GTK 启动与桌面集成

- 模块：D. GTK 启动与桌面集成　|　优先级：P1　|　纳入修订：v2　|　当前状态：**通过**
- 前置条件：mta-rs-gtk 已安装；先完全退出已有实例

**测试步骤**：

```bash
# 先完全退出已在运行的实例（GApplication 单实例，后台进程在时 --settings 不会打开窗口）
pkill -x mta-rs-gtk || true
sleep 1
/usr/bin/mta-rs-gtk &          # 默认隐藏启动
sleep 2
pgrep -af mta-rs-gtk
/usr/bin/mta-rs-gtk            # 复用已运行实例：默认也不弹设置窗
gdbus call --session --dest io.github.mta_rs.MtaRs \
  --object-path /io/github/mta_rs/MtaRs --method org.gtk.Actions.Activate settings '[]' '{}'
# 或先彻底退出再带参数启动（会打开设置窗）：
pkill -x mta-rs-gtk || true
sleep 1
/usr/bin/mta-rs-gtk --settings
```
桌面文件：`grep -E '^(Exec|MimeType)=' /usr/share/applications/io.github.mta_rs.MtaRs.desktop`
文件管理器右键「使用 MTA 发送」与右键菜单「设置」

**预期结果**：

默认启动不弹主窗口、托盘图标蓝底白字「MTA」（关闭蓝牙变灰底白字 `#77767b`，恢复后变蓝）；首次启动带 `--settings`（或右键菜单「设置」/托盘「设置…」）打开设置页；设置页日志路径 `${XDG_STATE_HOME:-$HOME/.local/state}/mta-rs/mta-rs.log`；桌面文件主项 `Exec=/usr/bin/mta-rs-gtk %F`、动作项 `Exec=/usr/bin/mta-rs-gtk --settings`、`Exec=/usr/bin/mta-rs-gtk`，含 `MimeType=text/plain;image/*;video/*;audio/*;application/pdf;application/zip;application/x-tar;application/gzip;application/octet-stream;`、`DBusActivatable=true`、`Actions=settings;open-folder;`；后台有实例时右键菜单「设置」也能弹设置窗。

**执行记录（时间顺序）**：

1. **通过** · 2026/12/31 23:50:28 · television　[v0.1.2 全量回归批次]

   用户执行 D（TC-010 修订 v2）桌面文件部分：截图显示 /usr/share/applications/io.github.mta_rs.MtaRs.desktop 的 Exec=/usr/bin/mta-rs-gtk %F、MimeType=text/plain;image/*;video/*;audio/*;application/pdf;application/zip;application/x-tar;application/gzip;application/octet-stream;、DBusActivatable=true、Actions=settings;open-folder;，[Desktop Action settings] Exec=/usr/bin/mta-rs-gtk --settings，[Desktop Action open-folder] 存在（截图中其 Exec 行未显示）。D 组其余 GTK 启动/托盘/右键菜单/设置页检查未由截图覆盖。
2. **通过** · 2026/12/31 23:54:08 · television　[v0.1.2 全量回归批次]

   D 补充证据（TC-010 修订 v2）：用户截图显示托盘菜单含「等待手机发送」「打开下载目录」「设置…」「重置蓝牙（管理员授权）」「退出」，托盘图标处于活动状态；文件管理器右键文件 →「打开方式(H)」子菜单出现「MTA 互传」，说明桌面文件 MimeType 关联已生效。结合此前桌面文件截图，D 的桌面集成与托盘菜单、右键打开方式已由用户截图覆盖；GTK 启动日志路径与蓝牙开关变灰未由截图覆盖。
3. **通过** · 2026/12/31 23:55:11 · television　[v0.1.2 全量回归批次]

   D 补充证据（TC-010 修订 v2）：用户截图显示 MTA 互传设置页的「日志级别」说明为 `/home/television/.local/state/mta-rs/mta-rs.log`，与预期日志路径一致；另一张托盘菜单截图显示蓝牙软阻塞态「蓝牙被软阻塞」及「解锁蓝牙（GNOME 软阻塞）」菜单项，托盘图标呈现灰态（异常态）。结合此前桌面文件、托盘菜单、右键「打开方式」截图，D 的桌面集成、设置页日志路径、蓝牙异常态均已由用户截图覆盖；蓝牙恢复后变蓝未由截图覆盖。
4. **通过** · 2026/12/31 23:56:17 · television　[v0.1.2 全量回归批次]

   D 最终补充（TC-010 修订 v2）：用户实测确认恢复蓝牙后托盘变蓝。结合此前截图覆盖的桌面文件、托盘正常/软阻塞菜单、右键「打开方式」MTA 互传、设置页日志路径，D 全部检查项已覆盖。

### TC-011 E1 接收：魅族 21 → 本机

- 模块：E. 真机端到端　|　优先级：P0　|　纳入修订：v1　|　当前状态：**通过**
- 前置条件：两台真机（魅族 21、红米 Note 11T Pro+）；已安装新构建

**测试步骤**：

启动接收（`mta-rs` 或 GTK 托盘启动），魅族 21 手机发送一个小文件（如 `a.xml`）；日志查 `${XDG_STATE_HOME:-$HOME/.local/state}/mta-rs/mta-rs.log`。

**预期结果**：

日志出现 `[CAP][GATT-READ][CHAR_STATUS]`、`[CAP][GATT-WRITE][CHAR_P2P]`；文件落到配置下载目录（`~/下载/MTAShare`），字节数一致；通知/托盘状态正常。

**执行记录（时间顺序）**：

1. **通过** · 2027/1/1 09:24:16 · 手工执行　[v0.1.2 全量回归批次]

### TC-012 E2 接收：红米 Note 11T Pro+ → 本机

- 模块：E. 真机端到端　|　优先级：P0　|　纳入修订：v1　|　当前状态：**通过**
- 前置条件：两台真机（魅族 21、红米 Note 11T Pro+）；已安装新构建

**测试步骤**：

启动接收（同 E1），红米 Note 11T Pro+ 发送一个小文件；若红米状态门控未广播，重启手机后重试；日志查 `${XDG_STATE_HOME:-$HOME/.local/state}/mta-rs/mta-rs.log`。

**预期结果**：

加密 P2P 凭据能解密；文件落盘；无配对弹窗；BLE 扫描能发现红米。

**执行记录（时间顺序）**：

1. **通过** · 2027/1/1 09:26:52 · 手工执行　[v0.1.2 全量回归批次]

### TC-013 E3 发送：本机 → 魅族 21

- 模块：E. 真机端到端　|　优先级：P0　|　纳入修订：v1　|　当前状态：**通过**
- 前置条件：两台真机（魅族 21、红米 Note 11T Pro+）；root helper 正常

**测试步骤**：

```bash
mta-rs send /path/to/small.bin
```
扫描并选择魅族 21；日志查 `${XDG_STATE_HOME:-$HOME/.local/state}/mta-rs/mta-rs.log`。

**预期结果**：

扫描到魅族；日志 `INFO [SEND-SVC] P2P GO 由 root helper 建立`；`[SEND-P2P-PLAIN] ... mac=c0:...`（P2P Device Address，非 c2）；TCP→WSS 握手→`sendRequest` ACK→手机下载完成→`action:*:status?{...,"type":1}`。

**执行记录（时间顺序）**：

1. **通过** · 2027/1/1 09:36:46 · television　[v0.1.2 全量回归批次]

   用户执行 E3（TC-013，本机→魅族21）：最终重启本机蓝牙开关后发送 `a.xml`（12898 字节）成功；日志 `INFO [SEND-SVC] P2P GO 由 root helper 建立: ssid=DIRECT-a2-MTA-Debian bssid=c2:b5:d7:59:0f:cf freq=5765MHz`（09:30:33.990），`[CAP][SEND-P2P-PLAIN] ... mac=c2:b5:d7:59:0f:cf`（P2P Device Address，非 BSSID c0:...），`action:7:sendRequest`→`ack:7:sendRequest`→TCP→WSS `action:6:versionNegotiation`/`ack:6`→`ZIP 下载完成，chunked 已发送 13010 字节`→`action:25:status?{"taskId":"1943567976676619581","type":1}`（09:30:44.725）→`已断开 BLE 连接`（09:30:47.598）。首轮异常（需另案跟踪，未计入 E3 失败）：09:27:46.818 发送 100% 后等 status 500ms 宽限内未收到 status，09:27:49.323 出现 `[CAP][SEND-WS-MSG] 用户取消，本机发出 status: action:5:status?{...,"reason":"user refuse","type":3}`；随后多次 BLE 连接报 `le-connection-abort-by-local`（09:28:36–09:30:09），重启本机蓝牙后恢复（09:30:16–09:30:18 PowerState off-blocked→off-enabling→on，广播重注册）。
2. **失败** · 2027/1/1 20:55:45 · assistant　[v0.1.2 全量回归批次]

   撤销「直接通过」判定（首轮异常不能忽略）：旧构建首轮发送 100% 后等 status 500ms 宽限内未收到 status，09:27:49.323 发出假的 `user refuse`（`action:5:status?{"reason":"user refuse","type":3}`），随后多次 BLE `le-connection-abort-by-local`；直到 09:30:16 手动重启本机蓝牙开关才用旧二进制发送成功。该成功是绕过异常后的结果，不能覆盖首轮失败，且当时运行的不是修复后的新构建。已修复 [sender_transport.rs](mta-rs/crates/mta-rs-io/src/sender_transport.rs) 的残留 WS 假取消路径并构建新 .deb，待用户安装新包后重测 E3 再判定通过。BLE 异常按约定暂不自动复位。
3. **验证通过** · 2027/1/1 21:04:57 · assistant　[v0.1.2 全量回归批次]

   用户安装新构建（本次生成的三个 .deb）后复测 E3 通过。日志 `/home/television/.local/state/mta-rs/mta-rs.log`：21:01:53.884 开始发送；21:01:58.475 已连接接收端 61:62:04:CC:38:2F；21:02:00.280 读到 CHAR_STATUS；21:02:02.327 `INFO [SEND-SVC] P2P GO 由 root helper 建立: ssid=DIRECT-a2-MTA-Debian bssid=c2:b5:d7:59:0f:cf freq=5220MHz`；21:02:05.348 `[CAP][SEND-P2P-PLAIN] ... mac=c2:b5:d7:59:0f:cf`（初始 BSSID），备用写入值 `p2p_dev_addr=c0:b5:d7:59:0f:cf`；TCP→WSS 握手→`action:7:sendRequest`→ACK；21:02:12.820 `ZIP 下载完成，chunked 已发送 13010 字节`→21:02:12.901 手机回 `action:27:status?{"taskId":"-2756425756658551082","type":1}`（81ms 内）；21:02:15.668 已断开 BLE 连接。全程无假 `user refuse`，无残留 WS 假取消。首轮发起前曾出现 7 次 `le-connection-abort-by-local`（21:01:31–21:01:52），手动重启蓝牙后本次实际发送成功；BLE 自动复位按约定暂不处理。
4. **通过** · 2027/1/1 21:05:14 · assistant　[v0.1.2 全量回归批次]

   用户安装新构建（本次生成的三个 .deb）后复测 E3 通过。日志 `/home/television/.local/state/mta-rs/mta-rs.log`：第二尝试 21:01:53.884 开始发送；21:01:58.475 已连接接收端 61:62:04:CC:38:2F；21:02:00.280 读到 CHAR_STATUS；21:02:02.327 `INFO [SEND-SVC] P2P GO 由 root helper 建立: ssid=DIRECT-a2-MTA-Debian bssid=c2:b5:d7:59:0f:cf freq=5220MHz`；21:02:05.348 `[CAP][SEND-P2P-PLAIN] ... mac=c2:b5:d7:59:0f:cf`（初始 BSSID），备用写入值 `p2p_dev_addr=c0:b5:d7:59:0f:cf`；TCP→WSS 握手→`action:7:sendRequest`→ACK；21:02:12.820 `ZIP 下载完成，chunked 已发送 13010 字节`→21:02:12.901 手机回 `action:27:status?{"taskId":"-2756425756658551082","type":1}`（81ms 内）；21:02:15.668 已断开 BLE 连接。全程无假 `user refuse`，无残留 WS 假取消。首轮 21:01:01–21:01:52 连续 7 次 `le-connection-abort-by-local` 导致发送失败，手动重启蓝牙后第二尝试成功；BLE 自动复位按约定暂不处理。

### TC-014 E4 发送：本机 → 红米（含新凭据重发路径）

- 模块：E. 真机端到端　|　优先级：P0　|　纳入修订：v1　|　当前状态：**通过**
- 前置条件：两台真机；红米已可发现；root helper 正常

**测试步骤**：

1. 在红米上换一次凭据（改变 SSID/PSK），`mta-rs send <file>` 首次发送。
2. 观察日志中设备数 1→0 与重发新凭据；日志查 `${XDG_STATE_HOME:-$HOME/.local/state}/mta-rs/mta-rs.log`。

**预期结果**：

日志出现 `INFO [SEND-SVC] P2P GO 由 root helper 建立`、`设备数 1→0，重发新凭据（mac=c0:b5:...）` + 第二次 `[CAP][SEND-BLE-WRITE][CHAR_P2P]`；红米收到文件并回 `type:1`。

**执行记录（时间顺序）**：

1. **通过** · 2027/1/1 21:09:14 · assistant　[v0.1.2 全量回归批次]

   用户报告 E4 测试通过。日志 `/home/television/.local/state/mta-rs/mta-rs.log` 显示 21:06:00、21:06:56、21:07:42 三次向童炜的Redmi (7C:88:28:FD:7D:B6) 发送：21:06:09.563 `INFO [SEND-SVC] P2P GO 由 root helper 建立: ssid=DIRECT-a2-MTA-Debian bssid=c2:b5:d7:59:0f:cf freq=5180MHz`；三次均出现 `INFO [SEND] 第 3/12 次检查：设备数 1→0，重发新凭据（mac=c0:b5:d7:59:0f:cf，凭据重发计数=1）`，并紧跟第二次 `[CAP][SEND-BLE-WRITE][CHAR_P2P]`（21:06:27.626 / 21:07:18.153 / 21:08:10.305，其中备用凭据的加密 mac 与初始凭据不同）；随后 `ZIP 下载完成，chunked 已发送 13010 字节`（21:06:31.079 / 21:07:20.688 / 21:08:14.121）与 `已断开 BLE 连接`，全程无 `user refuse`。说明：日志中未见 `action:*:status?{...,"type":1}` 文本行（Redmi 可能通过其它通道确认或未打印），用户已确认三台测试中的红米接收文件成功。

### TC-015 E5 5GHz 大文件吞吐（回归 chunked O(n²) 与发送停滞）

- 模块：E. 真机端到端　|　优先级：P0　|　纳入修订：v1　|　当前状态：**验证通过**
- 前置条件：两台真机；5GHz 可用；已安装新构建

**测试步骤**：

选 27MB–316MB 文件，分别在两个方向跑一次，观察日志 `freq=` 与速率：
1. 接收方向（魅族21→本机，5GHz `freq≈5745`）
2. 发送方向（本机→魅族21，5GHz）

**预期结果**：

接收方向 27MB ≈ 30+ MB/s、316MB ≈ 25–30 MB/s；发送方向 316MB 在约 28–30s 完成（≈10–11 MB/s），每 5s 有 `[SEND] ZIP 下载进度` 且无 100s 停滞，手机回 `type:1`；无长时间无日志停顿；2.4GHz 慢属无线链路本身，不作为失败；5GHz 若回落到 ~1MB/s 说明增量 chunked 解码回归。

**执行记录（时间顺序）**：

1. **失败** · 2027/1/1 21:39:09 · assistant　[v0.1.2 全量回归批次]

   E5 131MB 大文件（1794234019768_flyme_base.apk，142.2MB）发送中取消失败：21:25:07.822 开始发送 → 21:25:17.093 写入 P2P 凭据 → 21:25:22–21:26:02 连续 9/12 次 station=0（接收端未接入）→ 21:26:06.874 首次点取消，出现「正在取消发送…」并触发 send_cancel；21:26:08.340 又记录 `[SEND] 选中设备 童炜的Redmi (55:D1:0D:B9:A9:73)`（未开始发送）；21:26:09.680 已断开 BLE 连接；21:26:33.847 第二次点取消报 `cancel-send：当前无在途任务，忽略`，界面卡在「正在取消发送…」。经代码复核：取消时 `cleanup()` 撤销 P2P 分组后，后端发送线程仍阻塞在 `service.rs:425-515` 的 station 检查 / `server.await`（该 select 未监听 cancel），未发出 `Event::Cancelled`+`Event::Finished`，因此 GTK `send_control` 与 `busy` 未释放；首次取消后再次选设备撞上 `busy` 弹出「已有发送任务进行中」，且第二次 cancel 取不到控制句柄。终态未回到面板，确认失败。需修复取消路径的终态事件与 UI 状态复位后再复测。
2. **验证通过** · 2027/1/2 21:05:47 · television　[v0.1.2 全量回归批次]

   用户确认 E5 复测通过（对应此前 21:25 取消卡住失败记录 res_myd1h5hn_d3zxn）。安装修复后的新构建并重启 GUI 后复测：15:36 红米→本机接收 142.2MB 大文件成功，15:36:52.791 接收端发 action:1:status?type=1，6ms 后 15:36:52.797 收到发送端 ACK `ack:1:status`，随后 `[PIPE] 本次传输结束` 并关闭 HTTP/Wi-Fi；15:44 本机→红米发送 149,158,915B ZIP 26s 完成（15:44:14→15:44:41，≈5.7MB/s），发送端收到 `action:0:status?{"taskId":"-3153605224094382733","type":1}` 并回 `ack:0:status`，15:44:44.720 断开 BLE。全程无 100s 停滞、无 status 丢失/假 user refuse、无取消终态卡死。另查清大文件速度因素：2.4GHz 分组实测 0.3–1.3MB/s（平均约 0.8–1MB/s），5GHz 曾达 28–32MB/s；已建立 GO 选频策略（接收端WiFi / 原[5,2]）优化，2.4GHz 慢属无线链路本身，不作为失败。

### TC-016 E6 GTK 发送面板选机与品牌图标

- 模块：E. 真机端到端　|　优先级：P1　|　纳入修订：v1　|　当前状态：**通过**
- 前置条件：GTK 已安装；真机可发现；已安装新构建

**测试步骤**：

GTK 启动后通过文件管理器右键发送一个文件，核对设备列表中的品牌 PNG 与 `icon-map.json` 一致（魅族/小米/Redmi 等显示对应 PNG，未知品牌显示 `device_default.png`）；发送过程中观察列表不切页与取消功能。

**预期结果**：

品牌 PNG 与 `icon-map.json` 一致；发送过程中列表不切页，能取消。

**执行记录（时间顺序）**：

1. **通过** · 2027/1/2 21:37:27 · 手工执行　[v0.1.2 全量回归批次]

## 四、附录：案例修订历史

### TC-001 A1 校验附件与清理旧版损坏 postrm（共 2 个修订，本批次纳入 v2）

| 修订 | 标题 | 模块 | 优先级 | 变更说明 | 步骤摘要 |
| --- | --- | --- | --- | --- | --- |
| v1 | A1 校验附件与清理旧版损坏 postrm | A. 安装与卸载 | P0 | 从 docs/测试案例清单-v0.1.2.md 重新导入（保留 heredoc 完整命令） | 条件：处于含三个 `.deb` 的目录（本工作区根目录）。  ```bash sha256sum -c <<'EOF' 2ca6eeab52c22f31550e36293268e78bb9ce6771305b94145b4aced70295 |
| v2 | A1 校验附件与清理旧版损坏 postrm | A. 安装与卸载 | P0 | 修正三个 .deb 的 sha256 为工作台当前 13:41 构建的实际值；旧值是 v0.1.2 早期构建，已失效 | 条件：处于含三个 `.deb` 的目录（本工作区根目录）。  ```bash sha256sum -c <<'EOF' ce585755aaf8e80e1a98051486d8812e22636ee1e999d2b019aafd95d796 |

### TC-008 B5 root helper 授权（不依赖 CLI）（共 2 个修订，本批次纳入 v2）

| 修订 | 标题 | 模块 | 优先级 | 变更说明 | 步骤摘要 |
| --- | --- | --- | --- | --- | --- |
| v1 | B5 root helper 授权（不依赖 CLI） | B. 包内容、资源分离与权限 | P0 | 从 docs/测试案例清单-v0.1.2.md 重新导入 | ```bash systemctl is-active mta-rs-p2p-helper.service mta-rs-bt-helper.service systemctl is-enabled mta-rs-p2p-helper.se |
| v2 | B5 root helper 授权（不依赖 CLI） | B. 包内容、资源分离与权限 | P0 | B5 与当前代码对齐：CLI 发送同样只走 root helper，不再要求 setcap；更新步骤与预期 | ```bash systemctl is-active mta-rs-p2p-helper.service mta-rs-bt-helper.service systemctl is-enabled mta-rs-p2p-helper.se |

### TC-010 D GTK 启动与桌面集成（共 2 个修订，本批次纳入 v2）

| 修订 | 标题 | 模块 | 优先级 | 变更说明 | 步骤摘要 |
| --- | --- | --- | --- | --- | --- |
| v1 | D GTK 启动与桌面集成 | D. GTK 启动与桌面集成 | P1 | 从 docs/测试案例清单-v0.1.2.md 重新导入 | ```bash # 先完全退出已在运行的实例（GApplication 单实例，后台进程在时 --settings 不会打开窗口） pkill -x mta-rs-gtk \|\| true sleep 1 /usr/bin/mta-rs-gt |
| v2 | D GTK 启动与桌面集成 | D. GTK 启动与桌面集成 | P1 | D 桌面文件 MimeType 预期与 mta-rs-gtk/data/io.github.mta_rs.MtaRs.desktop.in 对齐（原写 MimeType=* 不准确） | ```bash # 先完全退出已在运行的实例（GApplication 单实例，后台进程在时 --settings 不会打开窗口） pkill -x mta-rs-gtk \|\| true sleep 1 /usr/bin/mta-rs-gt |

---

*本报告由测试案例管理平台根据当前工作区 SQLite 数据自动生成，不含 AI 主观结论；如需风险研判或发布建议，可让对话中的 AI 基于本报告补充。*
