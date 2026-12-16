//! 按键看门狗：按键持续按住超过上限就自动释放，防止修饰键卡死。

/// 连续按住计时器：从开始按住计时，超过上限返回 true。
#[derive(Debug)]
pub struct HoldTimer {
    limit_ms: u64,
    active_since_ms: Option<u64>,
}

impl HoldTimer {
    pub fn new(limit_ms: u64) -> Self {
        Self {
            limit_ms,
            active_since_ms: None,
        }
    }

    /// 喂入“是否仍按住”和当前时间；按住超过上限返回 true。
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