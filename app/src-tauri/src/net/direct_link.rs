//! 直连网线：静态 IP 配置助手、对端地址推导与 RDP/SMB 命令生成。
//!
//! 本模块只计算与校验，不执行任何命令：netsh 参数由前端确认后再交给
//! 命令层运行。默认主控端 192.168.50.1/24，被控端建议 .2。

use std::net::Ipv4Addr;

/// 直连链路配置：主控端网卡地址与前缀。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirectLink {
    /// Windows 网卡名称，例如 "以太网"。
    pub interface: String,
    /// 主控端地址。
    pub address: Ipv4Addr,
    /// 子网前缀长度。
    pub prefix: u8,
}

impl DirectLink {
    /// 默认配置：192.168.50.1/24。
    ///
    /// 返回：网卡名“以太网”的配置；网卡名只是初始值，用户应按实际
    /// 接口名修改后再校验。
    pub fn default_config() -> Self {
        Self {
            interface: "以太网".into(),
            address: Ipv4Addr::new(192, 168, 50, 1),
            prefix: 24,
        }
    }

    /// 校验配置是否可用于直连链路。
    ///
    /// 返回：合法时 Ok(())。
    /// 错误：网卡名为空白、前缀不在 8..=30、地址不是私有地址、
    /// 地址为 0.0.0.0 或广播地址时返回中文错误说明。
    pub fn validate(&self) -> Result<(), String> {
        if self.interface.trim().is_empty() {
            return Err("网卡名称不能为空".into());
        }
        if !(8..=30).contains(&self.prefix) {
            return Err(format!("前缀长度 {} 不合法（应在 8..=30）", self.prefix));
        }
        if !self.address.is_private() {
            return Err(format!("{} 不是私有地址", self.address));
        }
        if self.address.is_unspecified() || self.address.is_broadcast() {
            return Err(format!("{} 不能作为主机地址", self.address));
        }
        Ok(())
    }

    /// 子网掩码。
    ///
    /// 返回：按前缀长度计算的点分掩码；前缀大于 32 时返回 None。
    /// 前缀为 0 时掩码为 0.0.0.0（特意单独处理，避免移位 32 位）。
    pub fn mask(&self) -> Option<Ipv4Addr> {
        if self.prefix > 32 {
            return None;
        }
        let mask = if self.prefix == 0 {
            0
        } else {
            u32::MAX << (32 - self.prefix)
        };
        Some(Ipv4Addr::from(mask))
    }

    /// 被控端建议地址：主控地址 +1，必须仍在同一子网且不是广播地址。
    ///
    /// 返回：建议地址；掩码非法、地址加一溢出、或加一后到达/越过
    /// 广播地址时返回 None。
    pub fn peer_address(&self) -> Option<Ipv4Addr> {
        let mask = u32::from(self.mask()?);
        let network = u32::from(self.address) & mask;
        let broadcast = network | !mask;
        let next = u32::from(self.address).checked_add(1)?;
        if next >= broadcast {
            return None;
        }
        Some(Ipv4Addr::from(next))
    }

    /// netsh 命令（需要管理员）：设置静态地址并关闭 DNS。
    ///
    /// 返回：两条命令的参数数组（不含 "netsh" 本身），依次设置静态
    /// 地址和静态 DNS "none"。
    /// 说明：只生成命令，不执行；掩码非法时退回 255.255.255.0。
    /// 真正修改网络配置需要管理员权限。
    pub fn apply_commands(&self) -> Vec<Vec<String>> {
        let mask = self.mask().unwrap_or(Ipv4Addr::new(255, 255, 255, 0));
        let address = self.address.to_string();
        let mask = mask.to_string();
        vec![
            cmd(&[
                "interface",
                "ip",
                "set",
                "address",
                self.interface.as_str(),
                "static",
                &address,
                &mask,
            ]),
            cmd(&[
                "interface",
                "ip",
                "set",
                "dns",
                self.interface.as_str(),
                "static",
                "none",
            ]),
        ]
    }

    /// netsh 命令：恢复为 DHCP。
    ///
    /// 返回：两条命令参数数组，分别把地址与 DNS 恢复为自动获取。
    /// 与 apply_commands 一样只生成不执行。
    pub fn dhcp_commands(&self) -> Vec<Vec<String>> {
        vec![
            cmd(&[
                "interface",
                "ip",
                "set",
                "address",
                self.interface.as_str(),
                "dhcp",
            ]),
            cmd(&[
                "interface",
                "ip",
                "set",
                "dns",
                self.interface.as_str(),
                "dhcp",
            ]),
        ]
    }
}

/// 把参数片段转成 String 数组，便于作为进程参数使用。
fn cmd(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|part| (*part).to_string()).collect()
}

/// RDP 连接参数（交给 mstsc）。
///
/// 参数：host 目标地址。
/// 返回：只含 /v:host 的参数数组，不含 mstsc 本身。
pub fn rdp_args(host: &str) -> Vec<String> {
    vec![format!("/v:{host}")]
}

/// 共享名是否合法（字母数字、下划线、短横线）。
///
/// 返回：非空、不超过 80 字节且字符全部合法时为 true。
/// 说明：长度按字节计，中文等非 ASCII 字符一律不合法。
pub fn is_valid_share_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 80
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
}

/// 盘符是否合法，如 "Z:"。
///
/// 返回：恰好两个字符、首字符为 ASCII 字母、次字符为冒号时为 true。
/// 大小写均可；"ZZ:"、"Z" 均不合法。
pub fn is_valid_drive(drive: &str) -> bool {
    let bytes = drive.as_bytes();
    bytes.len() == 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

/// 被控端映射主控端共享目录的命令（net use）。
///
/// 参数：host 主控端地址；share 共享名；drive 被控端盘符。
/// 返回：可直接执行的 net use 命令文本，带 /persistent:no 避免开机重连。
/// 错误：共享名或盘符不合法时返回中文错误，不会拼接出危险命令。
pub fn smb_mount_command(host: &Ipv4Addr, share: &str, drive: &str) -> Result<String, String> {
    if !is_valid_share_name(share) {
        return Err(format!("共享名不合法: {share}"));
    }
    if !is_valid_drive(drive) {
        return Err(format!("盘符不合法: {drive}"));
    }
    let unc = format!(r"\\{}\{}", host, share);
    Ok(format!("net use {drive} {unc} /persistent:no"))
}

// 测试集：直连配置的校验、地址推导与命令拼装。
// 覆盖：默认配置合法、公网地址/非法前缀/空网卡名被拒、对端地址避免
// 广播地址、netsh 静态与 DHCP 命令参数、RDP 参数、共享名与盘符校验。
#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    #[test]
    fn default_link_is_valid() {
        let link = DirectLink::default_config();
        assert!(link.validate().is_ok());
        assert_eq!(link.mask(), Some(Ipv4Addr::new(255, 255, 255, 0)));
        assert_eq!(link.peer_address(), Some(Ipv4Addr::new(192, 168, 50, 2)));
    }

    #[test]
    fn rejects_public_addresses_bad_prefix_and_empty_interface() {
        let mut link = DirectLink {
            interface: "以太网".into(),
            address: Ipv4Addr::new(8, 8, 8, 8),
            prefix: 24,
        };
        assert!(link.validate().is_err(), "公网地址应拒绝");
        link.address = Ipv4Addr::new(192, 168, 50, 1);
        link.prefix = 31;
        assert!(link.validate().is_err(), "前缀 31 应拒绝");
        link.prefix = 24;
        link.interface = "  ".into();
        assert!(link.validate().is_err(), "空网卡名应拒绝");
    }

    #[test]
    fn peer_address_stays_inside_the_subnet() {
        let mut link = DirectLink {
            interface: "以太网".into(),
            address: Ipv4Addr::new(192, 168, 50, 254),
            prefix: 24,
        };
        assert_eq!(link.peer_address(), None, "254 的下一个是广播地址，不可分配");
        link.address = Ipv4Addr::new(192, 168, 50, 253);
        assert_eq!(link.peer_address(), Some(Ipv4Addr::new(192, 168, 50, 254)));
        link.address = Ipv4Addr::new(192, 168, 50, 255);
        assert_eq!(link.peer_address(), None);
    }

    #[test]
    fn apply_commands_set_static_address() {
        let link = DirectLink::default_config();
        let commands = link.apply_commands();
        assert_eq!(
            commands[0],
            vec![
                "interface", "ip", "set", "address", "以太网", "static", "192.168.50.1",
                "255.255.255.0",
            ]
        );
        assert_eq!(link.dhcp_commands()[0][..4], ["interface", "ip", "set", "address"]);
        assert_eq!(link.dhcp_commands()[0].last().map(String::as_str), Some("dhcp"));
    }

    #[test]
    fn rdp_and_smb_commands_are_well_formed() {
        assert_eq!(rdp_args("192.168.50.2"), vec!["/v:192.168.50.2"]);
        assert_eq!(
            smb_mount_command(&Ipv4Addr::new(192, 168, 50, 1), "kvm", "Z:").unwrap(),
            "net use Z: \\\\192.168.50.1\\kvm /persistent:no"
        );
        assert!(smb_mount_command(&Ipv4Addr::new(192, 168, 50, 1), "bad share", "Z:").is_err());
        assert!(smb_mount_command(&Ipv4Addr::new(192, 168, 50, 1), "kvm", "ZZ:").is_err());
    }

    #[test]
    fn share_name_and_drive_are_validated() {
        assert!(is_valid_share_name("kvm"));
        assert!(is_valid_share_name("KVM_2026-01"));
        assert!(!is_valid_share_name(""));
        assert!(!is_valid_share_name("a b"));
        assert!(!is_valid_share_name("a\\b"));
        assert!(is_valid_drive("Z:"));
        assert!(is_valid_drive("d:"));
        assert!(!is_valid_drive("ZZ:"));
        assert!(!is_valid_drive("Z"));
    }
}