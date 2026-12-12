设备 UUID如何获取

 #

梳理设备标识相关要点

**答案很简短：它就是一个 `UUID.randomUUID()`，而且不持久化。**

`i3/c.smali` 的 `a()` 方法只有三行逻辑：

```
public static UUID a() {
    if (e == null) {          // e 是静态字段
        e = UUID.randomUUID();   // 第一次调用才生成
    }
    return e;
}
```

`sput-object` 在整个 APK 里只出现在这个方法内部（初始化时置 null、生成时赋值），**没有任何 SharedPreferences、文件、`Settings`、`android_id` 的读写**。也就是说：这个 UUID 只存在于进程内存，**App 进程一旦被杀，下次启动就是一个全新的值**。

**这两段数据是按同一规则切分出来的**

广播时 `i3/e.smali` 里两次用到它：

```
UUID devUuid = i3.c.a();
// 主广播：品牌帧 payload = 前 6 个 hex 字符（ASCII）
builder.addServiceData(x3.n.a(), x3.n.b(devUuid, 6));
// 扫描响应：名字帧前 10 字节 = 跳过 6 个字符后取 10 个
builder.addServiceData(x3.n.c(), x3.n.d(deviceName));
```

`b(uuid, 6)` 取 `uuidHex[0..6)`，`d(name)` 里的 `arraycopy(uuidHex, 6, buf, 0, 10)` 取 `uuidHex[6..16)`。**两段正好首尾相接**，所以你抓到的包如果是：

- 品牌帧 payload = `bf6111`（6 字节 ASCII）
- 名字帧前 10 字节 = `bf61114b71`

那它们就是同一个 UUID 的前 16 个 hex 字符，来自同一个进程、同一次广播，完全自洽。