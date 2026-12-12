`"no response"` 在两端的处理**完全不对称**：发送端按有失败原因的分支收尾，接收端当作“正常结束”。

## 一、发送端（httpServer / `n3/l`）收到后的完整链路

`n3/l.smali:507` 先用 `StatusExtra.r() == 3` 判断帧类型：

1. `n3/i.d(taskId)` 判断该任务是否还在处理中；在，就 log `" remote user " + reason`
2. `n3/i.f()` 为真 → `y()`：dispose 请求定时器，打印 `" dispose request time out"`
3. 按 reason 分三支（`:560` / `:583` / `:601`）：

```
"user refuse"    → HttpServerService.u(Z, I, reason)
"user interrupt" → HttpServerService.s(Z, I)
其它（含 no response）→ HttpServerService.u(Z, I, reason)     ← 这里
```

**`no response` 和 `user refuse` 共用同一个方法 `u()`**（`HttpServerService:866`）：

```
if (Z) {
    w(I);                     // 写状态码
    x(I, reason);             // 把 "no response" 文案带给上层/UI
    关闭 n3/d;                 // 停 HTTP 文件服务处理器
    s(Z, I);                  // 复用中断的收尾（w(I) + Handler msg=3）
    r(J);                     // 释放端口/通道
}
```

结果就是：`/download` 服务停掉，WebSocket 通道也释放；这次分享在发送端被记为“对方无响应”的失败。它与 `user refuse` 的唯一差别，是 `x()` 里携带的文案不同。

## 二、接收端（httpClient / `m3/l`）收到后：不看内容

`m3/l.channelRead0` 中，`status` 帧由 `TransferFrame.k()`（action == `"status"`）命中，只做两件事：

1. `w(frame)`：回一个**裸 ack**，三参构造、不带 extra

```
ack:<原taskId>:status
```

2. `HttpClientService.w()`：关键在这行，**它是个无参方法**

```
.method public final w()V
```

拿不到帧内容，所以**在结构上就不可能区分 type 和 reason**。`w()` 内部只有：

```
log("normalExit");
handler.sendEmptyMessageDelayed(...);
notifyFileReceived(...);
```

即“延时退出服务 + 通知已接收文件”。

所以接收端收到 `type=3, reason="user refuse"`、`type=3, reason="no response"`、`type=1`，走的是**同一段代码**，一律当“对端结束了”处理。

## 三、对称性对照

| | 收到 type=3 + "no response" |
|---|---|
| 发送端 `n3/l` | 读 reason → `u()` → 关 `/download`、写状态、报 UI、释放端口 |
| 接收端 `m3/l` | 不读 reason → 回 ack + `normalExit` → 延时退出、通知接收完成 |

同一个帧，发送端理解成“失败”，接收端理解成“成功收尾”。**这是这套协议最容易踩的坑**：如果接收端自己没数完文件（本该 type=2），但发送端随后发了 `"no response"` 终止帧，接收端照样走 `normalExit`，UI 可能报“接收完成”。

## 四、谁会发 `"no response"`

两侧都会，构造方式完全相同（`StatusExtra(taskId, 3, "no response")`）：

- **发送端** `n3/l.v(String)`（`:937`）：sendRequest 发出去后等接收端确认太久
- **接收端** `m3/l.s(String)`（`:568`）：收到清单后等自己这边确认流程太久

两边都只是 `w()` / `u()` 把帧写出，发完不做本地清理——收尾交给各自的调用方。

## 五、一个可验证的判定建议

既然接收端不读 type/reason，判断传输是否真的成功**不能信 `no response` 这一侧的状态**，只能自己核对：`/download` 的 `Content-Length` 与落盘字节数、以及 `recv:` 计数是否等于 `sendRequest.fileCount`。`type=2` 是唯一带“没收全”语义的信号，而它偏偏在发送端被忽略（上一轮已确认 `n3/l` 对 type=2 无分支）。