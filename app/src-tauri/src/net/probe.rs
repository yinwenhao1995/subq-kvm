//! 目标主机可达性探测：按可用服务选择操作通道。
//!
//! 只做 TCP 连接测试，不进行协议握手：端口能连上就认为服务存在。
//! 结果用于在代码执行、RDP、采集卡截图三种操作方式之间做选择。

use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

use serde::Serialize;

/// 各服务的默认端口。
pub const RDP_PORT: u16 = 3389;
/// SSH 默认端口。
pub const SSH_PORT: u16 = 22;
/// SMB 共享默认端口。
pub const SMB_PORT: u16 = 445;
/// 本应用 HTTP 文件服务默认端口。
pub const FILE_PORT: u16 = 8080;
/// WinRM HTTP 默认端口。
pub const WINRM_PORT: u16 = 5985;
/// WinRM HTTPS 默认端口。
pub const WINRM_HTTPS_PORT: u16 = 5986;

/// 目标主机的服务可达性。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
pub struct TargetProbe {
    /// RDP（3389）是否可连。
    pub rdp: bool,
    /// SSH（22）是否可连。
    pub ssh: bool,
    /// SMB（445）是否可连。
    pub smb: bool,
    /// 文件服务（8080）是否可连。
    pub file: bool,
    /// WinRM（5985 或 5986）是否可连。
    pub winrm: bool,
}

/// 单个端口的 TCP 探测：超时内连上即视为开放。
///
/// 参数：host 主机名或 IP；port 端口；timeout 连接超时。
/// 返回：连上为 true。域名解析失败、没有解析结果或连接被拒绝/超时
/// 都返回 false，不区分原因，也不向上抛错。
/// 副作用：会发起真实网络连接并阻塞至多 timeout。
pub fn tcp_open(host: &str, port: u16, timeout: Duration) -> bool {
    let Ok(mut addrs) = (host, port).to_socket_addrs() else {
        return false;
    };
    let Some(addr) = addrs.next() else {
        return false;
    };
    TcpStream::connect_timeout(&addr, timeout).is_ok()
}

/// 探测目标主机的常用服务。
///
/// 参数：host 目标地址；timeout 每个端口的连接超时。
/// 返回：各服务可达性。WinRM 同时尝试 HTTP 与 HTTPS 端口，任一可达即为 true。
/// 说明：各端口顺序探测，最坏耗时约为 6 个端口乘以超时时间。
pub fn probe(host: &str, timeout: Duration) -> TargetProbe {
    TargetProbe {
        rdp: tcp_open(host, RDP_PORT, timeout),
        ssh: tcp_open(host, SSH_PORT, timeout),
        smb: tcp_open(host, SMB_PORT, timeout),
        file: tcp_open(host, FILE_PORT, timeout),
        winrm: tcp_open(host, WINRM_PORT, timeout) || tcp_open(host, WINRM_HTTPS_PORT, timeout),
    }
}

/// 操作通道。
/// 顺序体现降级关系：代码通道能力最强，RDP 次之，截图注入只是保底。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Channel {
    /// 可通过代码执行操作（SSH/WinRM 等）。
    Code,
    /// 只能图形远程桌面。
    Rdp,
    /// 退回采集卡截图 + HID 注入。
    Capture,
}

/// 按可达服务选择最优通道：代码优先，其次 RDP，最后截图。
///
/// 参数：probe 探测结果。
/// 返回：ssh 可达即 Code；否则 rdp 可达为 Rdp；都不行则 Capture。
/// 注意：SMB/文件服务可达不代表能远程操作，因此不参与选择。
pub fn choose_channel(probe: TargetProbe) -> Channel {
    if probe.ssh {
        Channel::Code
    } else if probe.rdp {
        Channel::Rdp
    } else {
        Channel::Capture
    }
}

// 测试集：端口探测与通道选择。
// 覆盖：监听端口判定为开放、关闭后判定为关闭、特权端口拒绝；
// 以及代码 > RDP > 截图 的优先级，文件服务不影响选择。
#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn tcp_open_detects_listening_and_closed_ports() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        assert!(tcp_open("127.0.0.1", port, Duration::from_millis(500)));
        drop(listener);
        assert!(!tcp_open("127.0.0.1", port, Duration::from_millis(200)));
        assert!(
            !tcp_open("127.0.0.1", 1, Duration::from_millis(200)),
            "特权端口应拒绝"
        );
    }

    #[test]
    fn channel_prefers_code_then_rdp_then_capture() {
        assert_eq!(
            choose_channel(TargetProbe {
                ssh: true,
                rdp: true,
                ..Default::default()
            }),
            Channel::Code
        );
        assert_eq!(
            choose_channel(TargetProbe {
                rdp: true,
                ..Default::default()
            }),
            Channel::Rdp
        );
        assert_eq!(choose_channel(TargetProbe::default()), Channel::Capture);
        assert_eq!(
            choose_channel(TargetProbe {
                smb: true,
                file: true,
                ..Default::default()
            }),
            Channel::Capture,
            "文件服务不代表能远程操作"
        );
    }
}