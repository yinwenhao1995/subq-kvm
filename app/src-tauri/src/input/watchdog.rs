//! 按键看门狗：按键持续按住超过上限就自动释放，防止修饰键卡死。
//!
//! 本模块只做纯计时判断，不接触硬件；调用方周期性喂入“是否仍按住”和
//! 当前时间，并在返回 true 时执行按键释放。时间由调用方提供，便于测试。

/// 连续按住计时器：从开始按住计时，超过上限返回 true。
#[derive(Debug)]
pub struct HoldTimer {
    /// 允许连续按住的时长上限（毫秒）。
    limit_ms: u64,
    /// 本轮按住的起始时间；None 表示当前未按住。松开时清空。
    active_since_ms: Option<u64>,
}

impl HoldTimer {
    /// 创建计时器。
    ///
    /// 参数：limit_ms 为允许持续按住的毫秒上限。初始状态为未按住。
    pub fn new(limit_ms: u64) -> Self {
        Self {
            limit_ms,
            active_since_ms: None,
        }
    }

    /// 喂入“是否仍按住”和当前时间；按住超过上限返回 true。
    ///
    /// 参数：held 表示此刻是否仍按住；now_ms 为单调递增的毫秒时间。
    /// 返回：严格超过 limit_ms 时返回 true。首次按住只记录起点并返回
    /// false；松开（held=false）会立即重置，因此下一轮重新计时。
    /// 一旦超限，在调用方松开之前每次调用都会继续返回 true，便于反复兜底。
    pub fn update(&mut self, held: bool, now_ms: u64) -> bool {
        if !held {
            self.active_since_ms = None;
            return false;
        }
        match self.active_since_ms {
            None => {
                self.active_since_ms = Some(now_ms);
                false
            }
            Some(since) => now_ms.saturating_sub(since) > self.limit_ms,
        }
    }
}

// 测试集：按住超时计时器的边界行为。
// 覆盖：未按住永不触发、恰好到上限不触发而超过才触发、松开后重新计时、
// 超限后在松开前持续返回 true。
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn idle_never_triggers() {
        let mut timer = HoldTimer::new(1000);
        assert!(!timer.update(false, 0));
        assert!(!timer.update(false, 5000));
    }

    #[test]
    fn triggers_after_limit() {
        let mut timer = HoldTimer::new(1000);
        assert!(!timer.update(true, 0), "刚开始按住");
        assert!(!timer.update(true, 999));
        assert!(timer.update(true, 1001), "超过上限应触发");
    }

    #[test]
    fn release_resets_the_timer() {
        let mut timer = HoldTimer::new(1000);
        assert!(!timer.update(true, 0));
        assert!(!timer.update(false, 500), "松开后重置");
        assert!(!timer.update(true, 900), "重新开始计时");
        assert!(timer.update(true, 1901));
    }

    #[test]
    fn triggers_only_once_per_hold() {
        let mut timer = HoldTimer::new(1000);
        assert!(!timer.update(true, 0));
        assert!(timer.update(true, 1500));
        assert!(timer.update(true, 1600), "调用方释放前会持续返回 true");
        assert!(!timer.update(false, 1700));
    }
}