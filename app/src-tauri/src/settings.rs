//! 设置持久化：非敏感配置写 JSON，密钥只进 Windows 凭据管理器。

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// 应用数据目录：优先 exe 同级的 usb-kvm-data（绿色版），否则 %APPDATA%\usb-kvm。
pub fn data_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok();
    let appdata = std::env::var_os("APPDATA").map(PathBuf::from);
    resolve_data_dir(exe.as_deref(), appdata.as_deref())
}

/// 数据目录的纯逻辑版本，便于测试。
pub fn resolve_data_dir(exe: Option<&Path>, appdata: Option<&Path>) -> Option<PathBuf> {
    if let Some(exe) = exe {
        if let Some(dir) = exe.parent() {
            let portable = dir.join("usb-kvm-data");
            if portable.is_dir() {
                return Some(portable);
            }
        }
    }
    appdata.map(|base| base.join("usb-kvm"))
}

/// 凭据管理器里的服务名。
pub const CREDENTIAL_SERVICE: &str = "usb-kvm";

/// 凭据名：推理 Key 与额度只读 Key 分开存。
pub const SECRET_AI_KEY: &str = "ai-api-key";
pub const SECRET_USAGE_KEY: &str = "ai-usage-key";
pub const SECRET_TOTP: &str = "totp-secret";

/// 非敏感设置（密钥不在这里）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub ai_base_url: String,
    pub ai_model: String,
    pub ai_session: String,
    pub share_root: String,
    pub file_server_bind: String,
    pub peer_mac: String,
    pub direct_link_interface: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            ai_base_url: "https://opencode.ai/inference/go/v1".into(),
            ai_model: String::new(),
            ai_session: String::new(),
            share_root: r"D:\KVM-Share".into(),
            file_server_bind: "127.0.0.1:8080".into(),
            peer_mac: String::new(),
            direct_link_interface: "以太网".into(),
        }
    }
}

impl Settings {
    /// 配置文件路径：%APPDATA%\usb-kvm\settings.json。
    pub fn path() -> Option<PathBuf> {
        data_dir().map(|dir| dir.join("settings.json"))
    }

    /// 从 JSON 解析；损坏时退回默认值。
    pub fn from_json(text: &str) -> Self {
        serde_json::from_str(text).unwrap_or_default()
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default()
    }

    /// 从磁盘读取（不存在则默认值）。
    pub fn load() -> Self {
        Self::path()
            .and_then(|path| std::fs::read_to_string(path).ok())
            .map(|text| Self::from_json(&text))
            .unwrap_or_default()
    }

    /// 写回磁盘。
    pub fn save(&self) -> std::io::Result<()> {
        let path = Self::path().ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::NotFound, "APPDATA 不存在")
        })?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, self.to_json())
    }
}

fn entry(name: &str) -> Result<keyring::Entry, String> {
    keyring::Entry::new(CREDENTIAL_SERVICE, name).map_err(|error| error.to_string())
}

/// 把密钥写入 Windows 凭据管理器。
pub fn store_secret(name: &str, secret: &str) -> Result<(), String> {
    entry(name)?
        .set_password(secret)
        .map_err(|error| error.to_string())
}

/// 读取密钥；不存在返回 None。
pub fn load_secret(name: &str) -> Result<Option<String>, String> {
    match entry(name)?.get_password() {
        Ok(secret) => Ok(Some(secret)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}

/// 删除密钥。
pub fn delete_secret(name: &str) -> Result<(), String> {
    match entry(name)?.delete_credential() {
        Ok(()) => Ok(()),
        Err(keyring::Error::NoEntry) => Ok(()),
        Err(error) => Err(error.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_roundtrip_and_partial_config() {
        let settings = Settings {
            ai_model: "go/test-model".into(),
            ..Settings::default()
        };
        assert_eq!(Settings::from_json(&settings.to_json()), settings);
        // 损坏的 JSON 退回默认值
        assert_eq!(Settings::from_json("{ not json"), Settings::default());
        // 缺字段时用默认值补齐
        let partial = Settings::from_json(r#"{"ai_model":"x"}"#);
        assert_eq!(partial.ai_model, "x");
        assert_eq!(partial.share_root, Settings::default().share_root);
    }

    #[test]
    fn defaults_are_sane() {
        let settings = Settings::default();
        assert!(settings.ai_base_url.starts_with("https://opencode.ai/"));
        assert!(settings.file_server_bind.starts_with("127.0.0.1:"));
        assert!(settings.ai_model.is_empty());
    }

    #[test]
    fn secrets_roundtrip_through_credential_manager() {
        let name = format!("test-secret-{}", std::process::id());
        store_secret(&name, "s3cret").expect("store secret");
        assert_eq!(load_secret(&name).expect("load secret"), Some("s3cret".into()));
        delete_secret(&name).expect("delete secret");
        assert_eq!(load_secret(&name).expect("load after delete"), None);
    }

    #[test]
    fn portable_data_dir_wins_when_present() {
        let base = std::env::temp_dir().join(format!("usb-kvm-portable-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let exe_dir = base.join("app");
        std::fs::create_dir_all(exe_dir.join("usb-kvm-data")).expect("mk");
        let exe = exe_dir.join("app.exe");
        let appdata = base.join("appdata");
        assert_eq!(
            resolve_data_dir(Some(&exe), Some(&appdata)),
            Some(exe_dir.join("usb-kvm-data")),
            "exe 同级有 usb-kvm-data 时优先（绿色版）"
        );
        let _ = std::fs::remove_dir_all(exe_dir.join("usb-kvm-data"));
        assert_eq!(
            resolve_data_dir(Some(&exe), Some(&appdata)),
            Some(appdata.join("usb-kvm")),
            "否则退回 APPDATA"
        );
        assert_eq!(resolve_data_dir(None, None), None);
        let _ = std::fs::remove_dir_all(&base);
    }
}