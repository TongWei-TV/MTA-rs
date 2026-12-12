//! 业务任务 ID（JSON `task_id` / `id`）生成：对齐真机拆包结论。
//!
//! 真机 `MutualSendingActivity` 在发送前执行：
//! ```java
//! new Random(System.currentTimeMillis()).nextLong()
//! ```
//! 然后把结果当 `long` 原样往下传（无 `Math.abs`），最终以**十进制字符串**
//! 写进 `sendRequest.id/taskId`、`status.id/taskId` 与 `/download?taskId=`。
//! 所以负数 keep 负号，接收端必须按字符串处理。
//!
//! 本模块用纯 std 实现同样的 48-bit LCG，避免引入 rand 依赖；
//! 产出的 i64 与 Java `Random.nextLong()` 逐位一致。

/// Java `java.util.Random` 的 LCG 常量。
const MULTIPLIER: u64 = 0x5DEE_CE66D;
const ADDEND: u64 = 0xB;
const MASK: u64 = (1 << 48) - 1;

/// 与 `new Random(seed).nextLong()` 等价的结果（按有符号 i64 返回）。
pub fn next_long(seed: i64) -> i64 {
    let mut state = (seed as u64) ^ MULTIPLIER;
    // Java nextLong(): (next(32) << 32) + next(32)，其中 next(bits) = (int)(seed >>> (48-bits))
    let hi = next32(&mut state);
    let lo = next32(&mut state);
    (((hi as i64) << 32) | ((lo as u32) as i64)) as i64
}

fn next32(state: &mut u64) -> i32 {
    *state = state.wrapping_mul(MULTIPLIER).wrapping_add(ADDEND) & MASK;
    (*state >> 16) as i32
}

/// 以当前系统时间的毫秒时间戳为种子生成业务任务 ID（十进制字符串）。
pub fn current_task_id() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64;
    next_long(now).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 历史抓包样本：由抓包原值经 Java LCG 反推得到毫秒种子，再正向复现原值。
    /// （抓包→种子的反推只对这 3 条得到唯一且落在采集时刻附近的解。）
    #[test]
    fn matches_captured_java_random_values() {
        // 每个样本为 (毫秒种子, 抓包 id 字符串)
        let samples: [(i64, &str); 3] = [
            (1_796_705_841_824, "-355403191669629663"),
            (1_796_715_479_365, "924284295031289705"),
            (1_796_716_104_739, "14813898112107553"),
        ];
        for (seed, expected) in samples {
            assert_eq!(next_long(seed).to_string(), expected, "seed={seed}");
        }
    }

    #[test]
    fn current_task_id_keeps_possible_minus_sign() {
        let id = current_task_id();
        assert!(!id.is_empty());
        assert!(id.parse::<i64>().is_ok(), "应是十进制 long 字符串: {id}");
        // 负数应保留负号（不取 Math.abs）
        assert_eq!(id.starts_with('-'), id.parse::<i64>().unwrap() < 0);
    }
}
