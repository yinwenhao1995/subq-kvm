//! 电源控制：Wake-on-LAN 魔术包与进入 BIOS 的按键计划。

use std::net::{Ipv4Addr, UdpSocket};
use std::time::Duration;

/// 解析 MAC 地址：支持 "AA:BB:CC:DD:EE:FF"、"AA-BB-..." 与 12 位十六进制。
pub fn parse_mac(text: &str) -> Option<[u8; 6]> {
    let hex: String = text.chars().filter(|c| *c != ':' && *c != '-').collect();
    if hex.len() != 12 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let mut mac = [0u8; 6];
    for (i, byte) in mac.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(mac)
}

/// Wake-on-LAN 魔术包：6 个 0xFF + MAC 重复 16 次。
pub fn magic_packet(mac: [u8; 6]) -> [u8; 102] {
    let mut packet = [0u8; 102];
    packet[..6].fill(0xFF);
    for chunk in packet[6..].chunks_exact_mut(6) {
        chunk.copy_from_slice(&mac);
    }
    packet
}

/// 通过 UDP 发送魔术包，返回发送的字节数。
pub fn send_magic_packet(mac: [u8; 6], target: Ipv4Addr, port: u16) -> std::io::Result<usize> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
    socket.set_broadcast(true)?;
    socket.send_to(&magic_packet(mac), (target, port))
}

/// 进入 BIOS 的按键计划：开机后在时间窗内轮流重发常见进入键。
///
/// 不同厂商的进入键不同（Del/F2/F12/Esc），所以按列表轮换而不是只发一个。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BiosEntryPlan {
    /// Windows 虚拟键码列表。
    pub keys: Vec<u16>,
    /// 两次按键之间的间隔。
    pub interval: Duration,
    /// 总持续时间（从开机算起）。
    pub duration: Duration,
}

impl Default for BiosEntryPlan {
    fn default() -> Self {
        Self {
            keys: vec![0x2E, 0x70, 0x7A, 0x1B], // Del, F2, F12, Esc
            interval: Duration::from_millis(600),
            duration: Duration::from_secs(8),
        }
    }
}

impl BiosEntryPlan {
    /// 总共要发送多少次按键。
    pub fn presses(&self) -> usize {
        if self.interval.is_zero() {
            return 0;
        }
        (self.duration.as_millis() / self.interval.as_millis()) as usize
    }

    /// 第 n 次要发送的键（按键列表轮换）。
    pub fn key_at(&self, n: usize) -> u16 {
        self.keys[n % self.keys.len()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    #[test]
    fn parses_mac_addresses() {
        assert_eq!(parse_mac("AA:BB:CC:DD:EE:FF"), Some([0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF]));
        assert_eq!(parse_mac("aa-bb-cc-dd-ee-ff"), Some([0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF]));
        assert_eq!(parse_mac("AABBCCDDEEFF"), Some([0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF]));
        assert_eq!(parse_mac(""), None);
        assert_eq!(parse_mac("AA:BB:CC"), None);
        assert_eq!(parse_mac("ZZ:BB:CC:DD:EE:FF"), None);
    }

    #[test]
    fn magic_packet_is_six_ff_then_mac_sixteen_times() {
        let mac = [0x11, 0x22, 0x33, 0x44, 0x55, 0x66];
        let packet = magic_packet(mac);
        assert_eq!(packet.len(), 102);
        assert_eq!(&packet[..6], &[0xFF; 6]);
        for chunk in packet[6..].chunks_exact(6) {
            assert_eq!(chunk, &mac);
        }
    }

    #[test]
    fn sends_magic_packet_over_udp() {
        let receiver = std::net::UdpSocket::bind("127.0.0.1:0").expect("bind receiver");
        receiver
            .set_read_timeout(Some(std::time::Duration::from_secs(2)))
            .expect("timeout");
        let port = receiver.local_addr().expect("addr").port();
        let mac = [0x01, 0x02, 0x03, 0x04, 0x05, 0x06];
        let sent = send_magic_packet(mac, Ipv4Addr::LOCALHOST, port).expect("send");
        assert_eq!(sent, 102);
        let mut buf = [0u8; 128];
        let (n, _) = receiver.recv_from(&mut buf).expect("receive");
        assert_eq!(&buf[..n], &magic_packet(mac));
    }

    #[test]
    fn bios_entry_plan_repeats_keys_for_the_whole_window() {
        let plan = BiosEntryPlan::default();
        assert!(plan.keys.contains(&0x2E), "应包含 Del");
        assert!(plan.keys.contains(&0x70), "应包含 F2");
        assert!(plan.duration >= std::time::Duration::from_secs(5));
        assert_eq!(
            plan.presses(),
            (plan.duration.as_millis() / plan.interval.as_millis()) as usize
        );
        // 按键按顺序轮换
        assert_eq!(plan.key_at(0), plan.keys[0]);
        assert_eq!(plan.key_at(plan.keys.len()), plan.keys[0]);
    }
}