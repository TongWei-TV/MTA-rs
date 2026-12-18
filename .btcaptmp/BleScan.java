import android.bluetooth.*;
import android.bluetooth.le.*;
import android.content.Context;
import android.os.*;
import android.util.Log;
import java.util.*;

public class BleScan {
    static final String TAG = "BleScanCap";
    static final long DURATION_MS = 60_000;
    static BluetoothAdapter mAdapter;
    static BluetoothLeScanner mScanner;
    static ScanCallback mCb;
    static final Set<String> seen = new LinkedHashSet<>();
    static int total = 0;
    static boolean hit3331 = false;

    public static void main(String[] args) throws Exception {
        Log.i(TAG, "=== BLE 扫描启动 (反射sService, " + DURATION_MS + "ms) ===");
        Looper.prepareMainLooper();
        try {
            Object at = Class.forName("android.app.ActivityThread")
                .getMethod("systemMain").invoke(null);
            Context c = (Context) at.getClass().getMethod("getSystemContext").invoke(at);
            // 给 shell appops 授权
            try {
                android.app.AppOpsManager aom = (android.app.AppOpsManager) c.getSystemService("appops");
                java.lang.reflect.Method sm = android.app.AppOpsManager.class.getMethod("setMode",
                    String.class, int.class, String.class, int.class);
                for (String op : new String[]{"android:scan_BLE", "android:fine_location"}) {
                    sm.invoke(aom, op, android.os.Process.myUid(), c.getPackageName(),
                              android.app.AppOpsManager.MODE_ALLOWED);
                }
            } catch (Throwable t) { Log.w(TAG, "appops: " + t); }

            Class<?> smCls = Class.forName("android.os.ServiceManager");
            Object mgrBinder = smCls.getMethod("getService", String.class).invoke(null, "bluetooth_manager");
            Log.i(TAG, "step: mgrBinder=" + mgrBinder);
            Object mgr = Class.forName("android.bluetooth.IBluetoothManager$Stub")
                .getMethod("asInterface", IBinder.class).invoke(null, mgrBinder);
            Log.i(TAG, "step: mgr=" + mgr);
            final Object[] bt = new Object[1];
            Object cb = java.lang.reflect.Proxy.newProxyInstance(
                Class.forName("android.bluetooth.IBluetoothManagerCallback").getClassLoader(),
                new Class[]{Class.forName("android.bluetooth.IBluetoothManagerCallback")},
                new java.lang.reflect.InvocationHandler() {
                    public Object invoke(Object p, java.lang.reflect.Method m, Object[] a) {
                        if (m.getName().equals("onBluetoothServiceUp")) { bt[0] = a[0];
                            Log.i(TAG, "onBluetoothServiceUp: " + a[0]); }
                        return null;
                    }
                });
            Log.i(TAG, "step: cb=" + cb);
            mgr.getClass().getMethod("registerAdapter",
                Class.forName("android.bluetooth.IBluetoothManagerCallback")).invoke(mgr, cb);
            Log.i(TAG, "step: registerAdapter done");
            Thread.sleep(600);
            Log.i(TAG, "IBluetooth=" + bt[0]);
            if (bt[0] == null) throw new Exception("registerAdapter 未回调");
            // 反射设置 sService
            java.lang.reflect.Field sf = BluetoothAdapter.class.getDeclaredField("sService");
            sf.setAccessible(true);
            sf.set(null, bt[0]);
            java.lang.reflect.Field sreg = BluetoothAdapter.class.getDeclaredField("sServiceRegistered");
            sreg.setAccessible(true);
            sreg.setBoolean(null, true);
            Class<?> asCls = Class.forName("android.content.AttributionSource");
            java.lang.reflect.Method asBuilder = asCls.getDeclaredMethod("Builder", int.class);
            Object builder = asBuilder.invoke(null, android.os.Process.myUid());
            Object as = builder.getClass().getMethod("build").invoke(builder);
            java.lang.reflect.Method create = BluetoothAdapter.class.getDeclaredMethod("createAdapter", asCls);
            create.setAccessible(true);
            mAdapter = (BluetoothAdapter) create.invoke(null, as);
            Log.i(TAG, "adapter=" + mAdapter + " addr=" + mAdapter.getAddress() + " enabled=" + mAdapter.isEnabled());
            mScanner = mAdapter.getBluetoothLeScanner();
            Log.i(TAG, "scanner=" + mScanner);
        } catch (Throwable t) { Log.e(TAG, "初始化失败: " + t); 
            Throwable c = t.getCause(); while (c != null) { Log.e(TAG, "  cause: " + c); c = c.getCause(); } }
        if (mScanner == null) { Log.e(TAG, "无 scanner"); return; }
        mCb = new ScanCallback() {
            public void onScanResult(int t, ScanResult r) { handle(r); }
            public void onBatchScanResults(List<ScanResult> rs) { for (ScanResult r : rs) handle(r); }
            public void onScanFailed(int c) { Log.e(TAG, "scan failed code=" + c); }
        };
        ScanSettings s = new ScanSettings.Builder()
            .setScanMode(ScanSettings.SCAN_MODE_LOW_LATENCY)
            .setCallbackType(ScanSettings.CALLBACK_TYPE_ALL_MATCHES)
            .setMatchMode(ScanSettings.MATCH_MODE_AGGRESSIVE)
            .setNumOfMatches(ScanSettings.MATCH_NUM_MAX_ADVERTISEMENT)
            .setReportDelay(0).build();
        mScanner.startScan(null, s, mCb);
        Log.i(TAG, "startScan 已调用");
        new Handler().postDelayed(new Runnable() {
            public void run() {
                mScanner.stopScan(mCb);
                Log.i(TAG, "=== 结束: 回调 " + total + " 条, 独立 " + seen.size() + ", 3331命中=" + hit3331 + " ===");
                for (String x : seen) Log.i(TAG, x);
                Log.i(TAG, "===END===");
                System.exit(0);
            }
        }, DURATION_MS);
        Looper.loop();
    }

    static void handle(ScanResult r) {
        total++;
        ScanRecord rec = r.getScanRecord();
        if (rec == null) return;
        String addr = r.getDevice().getAddress();
        String name = r.getDevice().getName();
        int rssi = r.getRssi();
        StringBuilder ub = new StringBuilder();
        boolean h = false;
        List<ParcelUuid> us = rec.getServiceUuids();
        if (us != null) for (ParcelUuid p : us) {
            String u = p.getUuid().toString();
            ub.append(u).append(",");
            if (u.contains("3331")) h = true;
        }
        String hex = toHex(rec.getBytes());
        String key = addr + " | " + name + " | rssi=" + rssi + " | uuid=[" + ub + "] | 3331=" + h + " | data=" + hex;
        if (seen.add(key)) Log.i(TAG, "ADV: " + key);
        if (h) hit3331 = true;
    }
    static String toHex(byte[] b) {
        if (b == null) return "null";
        StringBuilder sb = new StringBuilder();
        for (byte x : b) sb.append(String.format("%02x", x & 0xff));
        return sb.toString();
    }
}
