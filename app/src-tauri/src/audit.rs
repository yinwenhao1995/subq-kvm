//! 审计日志：内存环形缓冲 + 追加到文件。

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
    pub kind: String,
    pub message: String,
}

impl AuditEntry {
    /// 一行文本形式（写文件用）。
    pub fn line(&self) -> String {
        format!("{} [{}] {}", self.time_ms, self.kind, self.message)
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

/// 环形审计日志。
pub struct AuditLog {
    entries: Mutex<Vec<AuditEntry>>,
    capacity: usize,
}

impl AuditLog {
    /// 创建最多保留 capacity 条的日志。
    pub fn new(capacity: usize) -> Self {
        Self {
            entries: Mutex::new(Vec::new()),
            capacity: capacity.max(1),
        }
    }

    /// 追加一条记录并返回它。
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
    pub fn recent(&self, limit: usize) -> Vec<AuditEntry> {
        let entries = self.entries.lock().map(|list| list.clone()).unwrap_or_default();
        let start = entries.len().saturating_sub(limit);
        entries[start..].to_vec()
    }
}

/// 追加一条记录到日志文件。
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