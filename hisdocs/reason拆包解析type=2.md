`type=2` 的含义是“**传输结束，但收到的文件数不足**”，并不是某种具体错误码。其中 `reason` 字段整个不存在。它的来源就是一次计数器比较。

## 一、`success` 来自文件计数相等

`m3/l.y(String, Z)` 里只有一处把布尔值转成 type：

```
if (success) type = 1   else type = 2
```

而 `success` 在两个调用点都是用同一种计算方式算出来的：

**调用点 1**，`HttpClientService$c.smali:211`：

```
v4 = HttpClientService.k().get()        // AtomicInteger：已收文件数
v1 = t3.a.a                             // 期望文件数（final int）
if (v4 == v1) v3 = 1   else v3 = 0      // 默认 const/4 v2, 0x0
y(taskId, v3)
```

**调用点 2**，`HttpClientService.smali:1369`：

```
v3 = v.get()                            // 同一个计数器（字段 v）
v1 = t3.a.a
if (v3 == v1) v2 = 0x1                  // 默认 0x0
y(taskId, v2)
```

计数器在**每个文件接收完成后自增一次**（`incrementAndGet()` 在 `:1509`、`:1560`、`:1597` 三处，日志是 `", recv:" + n`，还有单文件特判 `" only 1 file, "`）。

预期值来自 `t3/a.a`，它是由 `new t3/a(context, n3/j.e() /*taskId*/, n3/j.c() /*fileCount*/)` 传入的，最终来源是 `k3/a.e`，也就是 `ClipData.getItemCount()`。

所以判定就一句话：**已收文件数 == 宣告的文件数 → type=1，否则 type=2。**

## 二、type=2 覆盖的场景

凡是让计数器停在半路的情况，都会变成 2：

- 多文件传了一半，用户没点取消但连接断了
- 用户切后台、Wi-Fi 掉线、`/download` 流被异常关闭
- 对端提前 `CloseWebSocketFrame`
- 单个大文件传到一半中断（这个文件没有 `incrementAndGet`，计数不动）

它**不区分上述哪一种**，也不告诉你卡在第几个文件。粒度只有“全部收到”和“没有全部收到”两档。

## 三、和 type=3 的关键区别

| type | reason | 线上 JSON | 语义 |
|---|---|---|---|
| 1 | 无 | `{"taskId":"…","type":1}` | 全部文件到位 |
| 2 | 无 | `{"taskId":"…","type":2}` | 没有收齐，没说明原因 |
| 3 | 必有 | `{"taskId":"…","type":3,"reason":"user interrupt"}` | 显式终止 |

`type=2` 那个帧的 `reason` 是**整个键都不写**，不是 `null`——`StatusExtra.a()` 里是：

```
if (c != null) {
    name("reason"); value(c);
}
```

`StatusExtra(taskId, I)` 这个两参构造在 `c` 上留 null，所以序列化时直接跳过该键。

## 四、发送端收到 type=2 会做什么：什么都不做

`n3/l.channelRead0` 里对 status 只有两个类型判断：

```
if (type == 3) { …按 reason 分三支：u() / s() / t()… }
if (type == 1) { HttpServerService.t(Z, I) }     // 正常收尾
```

**type=2 没有对应分支**，直接落到 `:cond_d` 结束。也就是说：接收端发出的“我没收全”这句话，发送端会忽略、不记录，也不触发任何收尾动作。

这也解释了一个现实落差：传输失败时，只有**接收端**知道自己没收全（它有计数器），**发送端**只知道自己发出去了多少字节，双方没有核对机制。所以要做可靠性校验，`type` 靠不住，得自己比对 `/download` 的 `Content-Length` 与本地落盘大小。

## 五、还有一个粒度陷阱

`t3/a.a` 是**文件个数**，不是字节数。所以：

- 传 10 个文件，成了 9 个 → `9 != 10` → type=2
- 传 1 个 5 GB 的文件，传了 4.9 GB 断掉 → `0 != 1` → type=2

两种情况在协议层**完全等价**，接收端拿不到“差多少”的信息。想定位到具体文件，只能看 `$c` 回调里每次 `recv:` 后的累计数，或直接比对落盘文件。