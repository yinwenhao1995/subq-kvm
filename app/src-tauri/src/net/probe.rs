//! 目标主机可达性探测：按可用服务选择操作通道。

use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

use serde::Serialize;

/// 各服务的默认端口。
pub const RDP_PORT: u16 = 3389;
pub const SSH_PORT: u16 = 22;
pub const SMB_PORT: u16 = 445;
pub const FILE_PORT: u16 = 8080;
pub const WINRM_PORT: u16 = 5985;
pub const WINRM_HTTPS_PORT: u16 = 5986;

/// 目标主机的服务可达性。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
pub struct TargetProbe {
    pub rdp: bool,
    pub ssh: bool,
    pub smb: bool,
    pub file: bool,
    pub winrm: bool,
}

/// 单个端口的 TCP 探测：超时内连上即视为开放。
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
pub fn choose_channel(probe: TargetProbe) -> Channel {
    if probe.ssh {
        Channel::Code
    } else if probe.rdp {
        Channel::Rdp
    } else {
        Channel::Capture
    }
}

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