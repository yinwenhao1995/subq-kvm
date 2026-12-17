//! 审计日志：内存环形缓冲 + 追加到文件。
//!
//! 记录连接、文件服务、AI、电源等关键操作，但绝不写入密钥或密码。
//! 内存部分保留最近若干条供界面查看，文件部分只追加不轮转。

use std::path::Path;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;

/// 一条审计记录。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AuditEntry {
    /// Unix 毫秒时间戳。
    pub time_ms: u64,
    /// 类别：input / files / ai / power / settings。
    /// 类别：input / files / ai / power / settings。
    pub kind: String,
    /// 人类可读的事件说明，不应包含密钥。
    pub message: String,
}

impl AuditEntry {
    /// 一行文本形式（写文件用）。
    ///
    /// 格式为 "时间戳 [类别] 消息"，不含换行；写文件时由 append_to 补行尾。
    /// 时间戳是 Unix 毫秒，便于排序和程序解析。
    pub fn line(&self) -> String {
        format!("{} [{}] {}", self.time_ms, self.kind, self.message)
    }
}

/// 当前 Unix 毫秒时间戳；系统时钟早于 1970 时返回 0 而不是 panic。
fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

/// 环形审计日志。
pub struct AuditLog {
    /// 环形缓冲本体；Mutex 允许跨线程（钩子、文件服务、AI）并发写入。
    entries: Mutex<Vec<AuditEntry>>,
    /// 最多保留条数，至少为 1。
    capacity: usize,
}

impl AuditLog {
    /// 创建最多保留 capacity 条的日志。
    ///
    /// 参数：capacity 期望容量。为 0 时按 1 处理，避免满了以后每次
    /// 都删除又追加、实际什么都留不下。
    pub fn new(capacity: usize) -> Self {
        Self {
            entries: Mutex::new(Vec::new()),
            capacity: capacity.max(1),
        }
    }

    /// 追加一条记录并返回它。
    ///
    /// 参数：kind 类别；message 任意可转成 String 的说明。
    /// 返回：刚写入的条目（含时间戳），调用方可再交给 append_to 落盘。
    /// 副作用：修改内存缓冲，超出容量时丢弃最旧一条。
    /// 并发：锁被其它线程持有时阻塞；若锁已中毒（持锁线程 panic），
    /// 则静默跳过写入，但仍返回条目。
    pub fn record(&self, kind: &str, message: impl Into<String>) -> AuditEntry {
        let entry = AuditEntry {
            time_ms: now_ms(),
            kind: kind.to_string(),
            message: message.into(),
        };
        if let Ok(mut entries) = self.entries.lock() {
            if entries.len() >= self.capacity {
                entries.remove(0);
            }
            entries.push(entry.clone());
        }
        entry
    }

    /// 最近 limit 条，按时间顺序。
    ///
    /// 参数：limit 最多返回条数。不足时返回全部，大于现有条数也不会报错。
    /// 返回：旧到新排列的副本；锁中毒时返回空列表而不是 panic。
    pub fn recent(&self, limit: usize) -> Vec<AuditEntry> {
        let entries = self.entries.lock().map(|list| list.clone()).unwrap_or_default();
        let start = entries.len().saturating_sub(limit);
        entries[start..].to_vec()
    }
}

/// 追加一条记录到日志文件。
///
/// 参数：path 日志路径；entry 要写入的条目。
/// 返回：写入成功为 Ok(())。
/// 错误：创建父目录、打开文件或写入失败时返回 io::Error。
/// 副作用：父目录不存在会自动创建；文件以追加模式打开，每次调用
/// 打开再关闭，不做跨进程加锁，多进程同时写可能交错。
pub fn append_to(path: &Path, entry: &AuditEntry) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    writeln!(file, "{}", entry.line())
}

// 测试集：内存环形缓冲与文件追加。
// 覆盖：记录顺序与时间戳单调、容量满后只留最新条目、recent 只取尾部、
// 追加到文件后能读回 "类别 + 消息"。
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_and_returns_recent_entries() {
        let log = AuditLog::new(3);
        log.record("input", "connect CH9329");
        log.record("files", "start server");
        let recent = log.recent(10);
        assert_eq!(recent.len(), 2);
        assert_eq!(recent[0].kind, "input");
        assert_eq!(recent[1].message, "start server");
        assert!(recent[1].time_ms >= recent[0].time_ms);
    }

    #[test]
    fn keeps_only_the_latest_entries() {
        let log = AuditLog::new(2);
        for i in 0..5 {
            log.record("test", format!("entry {i}"));
        }
        let recent = log.recent(10);
        assert_eq!(recent.len(), 2);
        assert_eq!(recent[0].message, "entry 3");
        assert_eq!(recent[1].message, "entry 4");
    }

    #[test]
    fn recent_limit_takes_the_tail() {
        let log = AuditLog::new(10);
        for i in 0..5 {
            log.record("test", format!("entry {i}"));
        }
        let recent = log.recent(2);
        assert_eq!(recent.len(), 2);
        assert_eq!(recent[0].message, "entry 3");
        assert_eq!(recent[1].message, "entry 4");
    }

    #[test]
    fn appends_lines_to_file() {
        let path = std::env::temp_dir().join(format!("usb-kvm-audit-{}.log", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let log = AuditLog::new(10);
        let entry = log.record("input", "connect CH9329");
        append_to(&path, &entry).expect("append");
        let text = std::fs::read_to_string(&path).expect("read");
        assert!(text.contains("[input] connect CH9329"), "{text}");
        let _ = std::fs::remove_file(&path);
    }
}