### 另有 "user interrupt"、"dispose time out"是发送端发出的消息还是接收端发送的消息？另一端收到后有什么动作？
##
先纠正一个归属错误：**`dispose time out` 是日志，不是发出去的 reason**。我上一轮把它跟 `user interrupt` 并列写进 status 里了，这里改回来——它俩根本不是一类东西。

## 一、四个字符串的真实归属

| 串 | 谁发出 | 谁收到 | 触发场景 |
| --- | --- | --- | --- |
| `" dispose request time out"` | 谁都不发 | 谁也不收 | `n3/l.y()` 里的 **Log**（`Lx3/l;->a`） |
| `" dispose time out"` | 谁都不发 | 谁也不收 | `n3/l.z()` 里的 **Log** |
| `"user interrupt"` | **接收端**（httpClient） | 发送端（httpServer） | 接收端用户中断/取消 |
| `"user refuse"` | **两侧都会发** | 各自对端 | 确认弹窗被拒 / 发送端取消 |
| `"no response"` | **两侧都会发** | 各自对端 | 等对方确认超时 |

两个 dispose 串的实现（`n3/l.smali:992` 与 `:1019`）：

```
if (d != null && !d.a()) {            // d 是 b6.b（Rx Disposable）
    log(" dispose request time out");  // y()
    d.dispose();
}
```

`y()` 处理字段 `d`，`z()` 处理字段 `h`，都是**本地把自己挂着的定时器/订阅解掉**，一个字都不往 WebSocket 写。你日志里看到这两行，说明是发送端自己超时收摊了。

## 二、`user interrupt`：接收端发，发送端收到后停发

发送点 `com/meizu/share/httpClient/HttpClientService.smali:1190`：

```
new StatusExtra(taskId, 3, "user interrupt")   // type 固定 3
m3/l.z(extra)                                  // 构造 status 帧并 writeAndFlush
```

线上：`action:<tid>:status?{"taskId":"<tid>","type":3,"reason":"user interrupt"}`

发送端的接收在 `n3/l.channelRead0`，先过类型闸门 `StatusExtra.r() == 3`（`:507`），然后：

1. `n3/i.d(taskId)` 判这个任务还在不在队列里；在就 log `" remote user " + reason`（`:537`）
2. `n3/i.f()` 为真 → 调 `y()`，即上面那个 `dispose request time out` 分支，**把正在跑的发送流解掉**
3. `"user interrupt".equals(reason)` 命中（`:583`）→ `HttpServerService.s(Z, I)`（`:806`）：

```
if (Z) w(I)                      // 写状态码
handler.sendEmptyMessage(3)      // msg=3 通知上层"被中断"
```

注意那个 `Z` 是布尔参数，只有为真才写状态（大概是"是否本地持有会话"）。

## 三、`user refuse`：两侧都发

- **接收端发**：`MzShareIncomingConfirmActivity:253`（确认弹窗点"拒绝"）、`t3/a:576`、`u3/a:140`
- **发送端发**：`n3/l.e0(String)` 里 `new StatusExtra(tid, 3, "user refuse")` 再 `w()` 写出（`:853`–`870`）

发送端收到（`:560`–`576`）→ `HttpServerService.u(Z, I, reason)`（`:866`）：

```
if (Z) {
    w(I);                     // 状态码
    if (!TextUtils.isEmpty(reason)) x(I, reason);   // 把原因写进回调/UI
    关闭 n3/d handler;         // 停 HTTP 文件服务
    调 s(Z, I);
}
```

跟 `user interrupt` 的差别就在多了一步 `x(I, reason)`：**拒绝的原因文案要带到 UI，中断不用**。

## 四、`no response`：双侧互为超时方

- 发送端 `n3/l.v(String)`（`:954`）：sendRequest 发出去太久没等到确认
- 接收端 `m3/l.s(String)`（`:585`）：收到 sendRequest 后等自己这边确认流程太久

收到方走 default 分支 `HttpServerService.t(Z, I)`（`:823`）：

```
if (Z) {
    w(I);
    关闭 n3/d;
    s(Z, I);      // 复用中断的状态写回
    r(J);         // 释放端口/通道
}
```

## 五、一个容易被忽略的不对称

**接收端 `m3/l` 从来不解析 reason**：整个类里对 `StatusExtra` 只有 `k()`（taskId）的调用（`:724`），没有任何 `e()`（reason）或 `r()`（type）的读取。它收到任意 action 帧只做两件事：

1. `w(frame)` 回一个**裸 ack**：`ack:<原taskId>:<原action>` —— 三参构造，**不带 extra JSON**
2. `A(frame)` → `HttpClientService.C(frame)` 交给上层

所以 reason 语义实际上只对 **发送端有效**（发送端拿它决定"停发还是报错"），接收端发出去的 reason 是写给对方看的单向信息，自己不会回读。这意味着**伪造一个 `user interrupt` 帧就能让发送端单方面掐断传输**，而接收端 UI 上不会留下任何"我发过中断"的痕迹——这也是为什么两侧的 reason 常量能对得上，却对不上状态机。