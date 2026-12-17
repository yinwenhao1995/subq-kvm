//! 设置持久化：非敏感配置写 JSON，密钥只进 Windows 凭据管理器。
//!
//! 数据目录优先 exe 同级的 usb-kvm-data（绿色版），否则 %APPDATA%\usb-kvm；
//! JSON 只保存基址、模型、共享目录等非敏感项，API Key、额度 Key 与 TOTP
//! 密钥通过 keyring 存入系统凭据管理器，不写日志也不进仓库。

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// 应用数据目录：优先 exe 同级的 usb-kvm-data（绿色版），否则 %APPDATA%\usb-kvm。
///
/// 返回：可行时为目录路径；既取不到 exe 路径又没有 APPDATA 时为 None。
/// 只做判断，不创建目录，目录在 save 时按需创建。
pub fn data_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok();
    let appdata = std::env::var_os("APPDATA").map(PathBuf::from);
    resolve_data_dir(exe.as_deref(), appdata.as_deref())
}

/// 数据目录的纯逻辑版本，便于测试。
///
/// 参数：exe 可执行文件路径；appdata 环境变量中的 AppData\Roaming 路径。
/// 返回：exe 同级存在 usb-kvm-data 目录时优先返回它（绿色版）；
/// 否则返回 appdata\usb-kvm；两者都没有时返回 None。
/// 不做任何 IO 之外的副作用，也不创建目录。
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
/// 查询额度用的只读 Key；可以缺省，缺省时退回推理 Key。
pub const SECRET_USAGE_KEY: &str = "ai-usage-key";
/// 文件服务器二次验证的 TOTP 共享密钥（base32 文本）。
pub const SECRET_TOTP: &str = "totp-secret";

/// 非敏感设置（密钥不在这里）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// OpenAI 兼容接口基址（默认 OpenCode Go）。
    pub ai_base_url: String,
    /// 模型名；空表示尚未选择。
    pub ai_model: String,
    /// 会话标识，随请求头发给兼容服务。
    pub ai_session: String,
    /// 文件服务器对外共享的根目录。
    pub share_root: String,
    /// 文件服务器监听地址，默认只绑 127.0.0.1。
    pub file_server_bind: String,
    /// 被控机网卡 MAC，用于 Wake-on-LAN。
    pub peer_mac: String,
    /// 直连链路使用的 Windows 网卡名称。
    pub direct_link_interface: String,
}

// 默认值：接口指向 OpenCode Go，文件服务只监听本机，其余留空待用户填写。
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
    ///
    /// 返回：数据目录可用时为该路径；不可用（无 APPDATA 且非绿色版）时 None。
    /// 绿色版下实际是 exe 同级 usb-kvm-data\settings.json。
    pub fn path() -> Option<PathBuf> {
        data_dir().map(|dir| dir.join("settings.json"))
    }

    /// 从 JSON 解析；损坏时退回默认值。
    ///
    /// 参数：text 配置文件内容。
    /// 返回：解析出的设置；语法错误时整体退回默认值，缺字段时由
    /// #[serde(default)] 用默认值补齐。不会报错，也不保留部分解析结果。
    pub fn from_json(text: &str) -> Self {
        serde_json::from_str(text).unwrap_or_default()
    }

    /// 序列化为带缩进的 JSON。
    ///
    /// 返回：JSON 文本。本结构只含字符串，序列化实际不会失败；
    /// 万一失败则返回空串（写盘时会得到一个空文件）。
    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default()
    }

    /// 从磁盘读取（不存在则默认值）。
    ///
    /// 返回：设置。文件不存在、无权限或读取失败一律退回默认值，
    /// 不向调用方报错；JSON 损坏同样由 from_json 兜底。
    pub fn load() -> Self {
        Self::path()
            .and_then(|path| std::fs::read_to_string(path).ok())
            .map(|text| Self::from_json(&text))
            .unwrap_or_default()
    }

    /// 写回磁盘。
    ///
    /// 返回：写入成功为 Ok(())。
    /// 错误：无法确定数据目录时返回 NotFound（"APPDATA 不存在"）；
    /// 创建目录或写文件失败时返回对应 io::Error。
    /// 副作用：按需创建父目录，并整体覆盖 settings.json（非原子写，
    /// 写入中途断电可能留下半个文件，下次读取会退回默认值）。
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

/// 打开凭据管理器中的一个条目。
///
/// 参数：name 凭据名（SECRET_*）。
/// 返回：条目句柄；平台密钥环不可用时返回错误文本。
fn entry(name: &str) -> Result<keyring::Entry, String> {
    keyring::Entry::new(CREDENTIAL_SERVICE, name).map_err(|error| error.to_string())
}

/// 把密钥写入 Windows 凭据管理器。
///
/// 参数：name 凭据名；secret 明文密钥。
/// 返回：成功为 Ok(())，失败返回系统错误文本。
/// 说明：同名条目会被覆盖；密钥不写日志、不写 settings.json。
pub fn store_secret(name: &str, secret: &str) -> Result<(), String> {
    entry(name)?
        .set_password(secret)
        .map_err(|error| error.to_string())
}

/// 读取密钥；不存在返回 None。
///
/// 参数：name 凭据名。
/// 返回：Ok(Some(密钥))、条目不存在时 Ok(None)；其它错误返回 Err 文本。
/// 说明：区分“没有”与“读失败”，避免把权限问题当成未配置。
pub fn load_secret(name: &str) -> Result<Option<String>, String> {
    match entry(name)?.get_password() {
        Ok(secret) => Ok(Some(secret)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}

/// 删除密钥。
///
/// 参数：name 凭据名。
/// 返回：删除成功或条目本就不存在时为 Ok(())，其它错误返回 Err 文本。
/// 幂等：重复删除不会报错。
pub fn delete_secret(name: &str) -> Result<(), String> {
    match entry(name)?.delete_credential() {
        Ok(()) => Ok(()),
        Err(keyring::Error::NoEntry) => Ok(()),
        Err(error) => Err(error.to_string()),
    }
}

// 测试集：设置序列化、默认值与凭据管理器往返。
// 覆盖：JSON 完整往返、损坏 JSON 退回默认、缺字段补齐、默认值合理、
// 密钥存取删、绿色版目录优先于 APPDATA。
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