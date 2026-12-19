# mta-rs-capture

独立的通信采集诊断工程，不属于 `mta-rs/` 主 workspace，不会被主工程的 `cargo build --workspace` 编译，也不会被安装脚本打包。

## 二进制

- `capture`：接收方向采集。复用 receiver service，强制自动接收、下载到 `received_files`、关闭接收加密，并打印 `[CAP]` 协议事件。
- `send_capture`：发送方向采集。使用测试文件发起发送，注入合成 P2P 组，用于观察本机发出的 BLE/WSS 数据。

## 构建与运行

```sh
cd ~/DSH-Tauri/MTA-LINUX
cargo build --manifest-path mta-rs-capture/Cargo.toml --bins
./dev-tools/run_capture.sh
./dev-tools/run_send_capture.sh
```

构建产物位于 `mta-rs-capture/target/debug/`。如依赖系统库，请先在项目根目录加载 `.run/gtk-env.sh` 或使用 `dev-tools` 脚本。
