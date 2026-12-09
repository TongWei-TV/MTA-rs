# RTL8822BE P2P 驱动守卫

内核升级后，Debian 自带的 `rtw88` 驱动会取代 lwfinger 下游驱动，Wi-Fi Direct（P2P）随之消失。这个插件帮你发现这种回退，并给出重装步骤。

## 能力

给助手注册一个只读工具 `rtw88_p2p_guard`，三个动作：

- `baseline`：把当前网卡驱动状态存为基线（装好后先跑一次）。
- `detect`：与基线比较。若发现从下游驱动回退到内核驱动，说明原因并打印方法 A 的重装步骤。
- `status`：只打印当前驱动状态，不比较。

检测依据（全部只读）：`uname -r`、`/sys/bus/pci/drivers/rtw_8822be/module` 指向的模块名、`/proc/modules`、`/lib/modules/<内核>/updates/rtw88/rtw_8822be.ko` 是否存在、`iw list` 的 P2P 能力。

注意：内核版与下游版的 PCI 驱动名都叫 `rtw_8822be`，所以区别两者要看 `driver/module` 链接的目标模块名（`rtw88_8822be` = 内核版，`rtw_8822be` = 下游版）。

## 用法

**在聊天框里直接输命令**（Web 界面，不经模型、不耗 token）：

```
/p2p                 # 显示帮助
/p2p status          # 当前驱动状态
/p2p baseline        # 存基线（装好后先跑一次）
/p2p detect          # 升级后检测，回退时给出重装步骤
```

也可以让助手调用工具 `rtw88_p2p_guard(action='baseline'|'detect'|'status')`，走的是同一套逻辑。

也可以直接跑脚本：

```bash
bash scripts/monitor.sh baseline
bash scripts/monitor.sh detect
bash scripts/monitor.sh status
```

检测到回退时，重装步骤（方法 A）：

```bash
cd <工作区>/rtw88-p2p
sudo ./install.sh        # 编译 → 签名 → 装模块 → 注册 MOK
# 若 MOK 已注册过，会复用密钥，无需再重启确认
# 若出现 MOK 流程：重启 → Enroll MOK → 输密码 → sudo ./install.sh --activate
```

## 随附脚本

- `scripts/install.sh`：保存基线 + 安装下游驱动（方法 A）。
- `scripts/remove.sh`：临时回到内核驱动，保留插件与基线。
- `scripts/uninstall.sh`：移除驱动 + 删除基线数据 + 提示卸载插件。

底层驱动脚本来自工作区的 `rtw88-p2p/` 目录；可通过环境变量 `RTW88_DRIVER_DIR` 指定其路径，`RTW88_GUARD_DATA_DIR` 可指定基线数据目录。基线默认存在插件数据目录；profile 只读时自动退到插件目录下的 `.guard-data/`。

## 限制

- 只检测、提示，不会自动改驱动或装包；装/卸脚本需要 root。
- `iw` 未安装时 P2P 能力显示为 no，检测的逻辑仍以驱动模块名为准。
- 插件为 Linux 特定；非 Linux 主机上检测会显示驱动为 none。
