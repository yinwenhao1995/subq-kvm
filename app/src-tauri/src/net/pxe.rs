//! 网络启动（PXE）：最小 DHCP + TFTP 服务，配合已有 HTTP 文件服务。
//!
//! 前半部分是纯编解码（DHCP 选项、地址分配、TFTP 包），后半部分 PxeServer
//! 在后台线程里真正监听 UDP 67/69。只实现 PXE 引导所需的最小子集：
//! DISCOVER→OFFER、REQUEST→ACK、RRQ 读文件，不做租约管理、不落盘租约表。
//! 绑定 67/69 属于特权端口，通常需要管理员权限。

use std::collections::BTreeMap;
use std::net::Ipv4Addr;

/// DHCP 魔数。
/// 它是 options 字段的固定起始标记（报文第 236..240 字节）。
const MAGIC_COOKIE: [u8; 4] = [0x63, 0x82, 0x53, 0x63];

/// PXE/DHCP 服务配置。
#[derive(Debug, Clone)]
pub struct PxeConfig {
    /// 本机（控制端）在直连链路上的地址。
    pub server_ip: Ipv4Addr,
    /// 可分配地址池的起始地址（含）。
    pub pool_start: Ipv4Addr,
    /// 可分配地址池的结束地址（含）。
    pub pool_end: Ipv4Addr,
    /// 引导文件名（相对 TFTP 根目录，如 ipxe.efi）。
    pub boot_file: String,
    /// 租约秒数，原样写入 DHCP 选项 51。
    pub lease_secs: u32,
}

/// 解析出来的 DHCP 请求。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DhcpRequest {
    /// DHCP 消息类型：1=DISCOVER，3=REQUEST（其余类型被服务忽略）。
    pub message_type: u8,
    /// 事务 id，响应必须回显。
    pub xid: u32,
    /// 客户端 MAC（chaddr 前 6 字节）。
    pub mac: [u8; 6],
    /// 选项 60 的厂商类标识（如 "PXEClient"）；无则 None。
    pub vendor: Option<String>,
}

/// 解析 DHCP 选项为 map。
///
/// 参数：data 从 options 字段开始的字节。
/// 返回：选项码到原始值的映射；遇到 255 结束，0 为填充被跳过。
/// 边界：选项声明长度超出数据时返回 None；重复选项后者覆盖前者；
/// 没有结束符也会解析到数据末尾。
/// 不做长度合法性校验（如 53 应为 1 字节），由调用方检查。
pub fn parse_options(data: &[u8]) -> Option<BTreeMap<u8, Vec<u8>>> {
    let mut map = BTreeMap::new();
    let mut index = 0;
    while index < data.len() {
        let code = data[index];
        index += 1;
        if code == 0 {
            continue;
        }
        if code == 255 {
            break;
        }
        let length = *data.get(index)? as usize;
        index += 1;
        let value = data.get(index..index + length)?.to_vec();
        index += length;
        map.insert(code, value);
    }
    Some(map)
}

/// 解析 DHCP 请求（DISCOVER/REQUEST）。
///
/// 参数：data 完整的 UDP 负载。
/// 返回：解析出的请求；长度不足 240、op 不是 1（BOOTREQUEST）、魔数不符、
/// 选项残缺或缺少消息类型（选项 53）时返回 None。
/// 说明：只读取 xid、chaddr 与选项 53/60；vendor 用有损 UTF-8 转换，
/// 非法字节会被替换而不是报错。
pub fn parse_dhcp(data: &[u8]) -> Option<DhcpRequest> {
    if data.len() < 240 || data[0] != 1 {
        return None;
    }
    if data[236..240] != MAGIC_COOKIE {
        return None;
    }
    let xid = u32::from_be_bytes([data[4], data[5], data[6], data[7]]);
    let mut mac = [0u8; 6];
    mac.copy_from_slice(&data[28..34]);
    let options = parse_options(&data[240..])?;
    let message_type = *options.get(&53)?.first()?;
    let vendor = options
        .get(&60)
        .map(|value| String::from_utf8_lossy(value).into_owned());
    Some(DhcpRequest {
        message_type,
        xid,
        mac,
        vendor,
    })
}

/// 构造 DHCP 响应（message_type: 2=OFFER, 5=ACK）。
///
/// 参数：request 用来回显 xid/MAC 的原始请求；config 服务配置；
/// assigned 分配给客户端的地址；message_type 响应类型。
/// 返回：240 字节固定头 + 选项 + 结束符的完整报文。
/// 说明：固定设置广播标志（bootp flags=0x8000），因此在同一链路上不需要
/// giaddr；子网掩码固定 /24，网关/DNS/TFTP 服务器都指向 server_ip，
/// 选项 67 给引导文件名。不做租约时间递减，也不检查 assigned 是否在池内。
pub fn build_reply(
    request: &DhcpRequest,
    config: &PxeConfig,
    assigned: Ipv4Addr,
    message_type: u8,
) -> Vec<u8> {
    let mut packet = vec![0u8; 240];
    packet[0] = 2; // BOOTREPLY
    packet[1] = 1;
    packet[2] = 6;
    packet[4..8].copy_from_slice(&request.xid.to_be_bytes());
    packet[10] = 0x80; // 要求广播回复
    packet[16..20].copy_from_slice(&assigned.octets());
    packet[28..34].copy_from_slice(&request.mac);
    packet[236..240].copy_from_slice(&MAGIC_COOKIE);

    let server = config.server_ip.octets();
    let mask = Ipv4Addr::new(255, 255, 255, 0).octets();
    let options: Vec<(u8, Vec<u8>)> = vec![
        (53, vec![message_type]),
        (54, server.to_vec()),
        (51, config.lease_secs.to_be_bytes().to_vec()),
        (1, mask.to_vec()),
        (3, server.to_vec()),
        (6, server.to_vec()),
        (66, server.to_vec()),
        (67, config.boot_file.as_bytes().to_vec()),
    ];
    for (code, value) in options {
        packet.push(code);
        packet.push(value.len() as u8);
        packet.extend_from_slice(&value);
    }
    packet.push(255);
    packet
}

/// 按 MAC 在地址池里稳定分配地址。
///
/// 参数：mac 客户端地址；config 地址池配置。
/// 返回：池内地址。同一 MAC 总是得到同一地址，不同 MAC 可能碰撞。
/// 边界：pool_end 小于 pool_start 时直接返回 pool_start；MAC 之和用
/// 31 进制滚动哈希，计算全程 wrapping，不会溢出 panic。
/// 说明：无租约记录，也不检测地址是否已被占用。
pub fn assign_ip(mac: [u8; 6], config: &PxeConfig) -> Ipv4Addr {
    let start = u32::from(config.pool_start);
    let end = u32::from(config.pool_end);
    if end < start {
        return config.pool_start;
    }
    let size = end - start + 1;
    let seed = mac
        .iter()
        .fold(0u32, |acc, byte| acc.wrapping_mul(31).wrapping_add(u32::from(*byte)));
    Ipv4Addr::from(start + seed % size)
}

/// 解析 TFTP 读请求，返回（文件名, 传输模式）。
///
/// 返回：opcode 为 1 且文件名、模式都非空时的二元组；写请求、非零
/// 终止的畸形包或空字段返回 None。
/// 说明：模式（octet/netascii）只解析不校验，服务端一律按二进制传输。
pub fn parse_rrq(data: &[u8]) -> Option<(String, String)> {
    if data.len() < 4 || data[..2] != [0, 1] {
        return None;
    }
    let mut parts = data[2..].split(|byte| *byte == 0);
    let filename = String::from_utf8_lossy(parts.next()?).into_owned();
    let mode = String::from_utf8_lossy(parts.next()?).into_owned();
    if filename.is_empty() || mode.is_empty() {
        return None;
    }
    Some((filename, mode))
}

/// TFTP DATA 包。
///
/// 参数：block 块号（从 1 开始）；payload 本块数据（最多 512 字节）。
/// 返回：opcode 3 + 块号 + 数据。最后一包允许小于 512 字节作为结束标志。
pub fn build_data(block: u16, payload: &[u8]) -> Vec<u8> {
    let mut packet = vec![0, 3];
    packet.extend_from_slice(&block.to_be_bytes());
    packet.extend_from_slice(payload);
    packet
}

/// TFTP ACK 包。
///
/// 参数：block 要确认的块号。
/// 返回：opcode 4 + 大端块号的 4 字节包。
pub fn build_ack(block: u16) -> Vec<u8> {
    vec![0, 4, (block >> 8) as u8, block as u8]
}

/// TFTP ERROR 包。
///
/// 参数：code 错误码（1=文件不存在，2=访问违规）；message 说明文本。
/// 返回：opcode 5 + 错误码 + 文本 + 0 终止符。
pub fn build_error(code: u16, message: &str) -> Vec<u8> {
    let mut packet = vec![0, 5];
    packet.extend_from_slice(&code.to_be_bytes());
    packet.extend_from_slice(message.as_bytes());
    packet.push(0);
    packet
}

use std::net::UdpSocket;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// 运行中的 PXE 服务（DHCP + TFTP）。
pub struct PxeServer {
    /// 停止标志，两个线程每轮循环都检查一次。
    stop: Arc<AtomicBool>,
    /// DHCP 与 TFTP 两个后台线程的句柄。
    threads: Vec<std::thread::JoinHandle<()>>,
}

impl PxeServer {
    /// 启动 DHCP（UDP 67）与 TFTP（UDP 69）服务。
    ///
    /// 参数：config 地址池与引导文件；tftp_root 引导文件所在目录。
    /// 返回：持有线程的服务器句柄；drop 不会停止线程，必须显式 stop。
    /// 错误：端口被占用或无权限时返回中文错误文本。
    /// 副作用：独占绑定两个特权端口并常驻两个线程；套接字读超时 500ms，
    /// 线程靠它定期检查停止标志。任何发送失败都被忽略，不重试。
    pub fn start(config: PxeConfig, tftp_root: PathBuf) -> Result<Self, String> {
        let dhcp = UdpSocket::bind("0.0.0.0:67")
            .map_err(|error| format!("绑定 DHCP 67 失败（可能被占用）: {error}"))?;
        dhcp.set_broadcast(true).map_err(|error| error.to_string())?;
        dhcp.set_read_timeout(Some(Duration::from_millis(500)))
            .map_err(|error| error.to_string())?;
        let tftp = UdpSocket::bind("0.0.0.0:69")
            .map_err(|error| format!("绑定 TFTP 69 失败: {error}"))?;
        tftp.set_read_timeout(Some(Duration::from_millis(500)))
            .map_err(|error| error.to_string())?;

        let stop = Arc::new(AtomicBool::new(false));
        let mut threads = Vec::new();

        let dhcp_stop = Arc::clone(&stop);
        let dhcp_config = config.clone();
        threads.push(
            std::thread::Builder::new()
                .name("pxe-dhcp".into())
                .spawn(move || {
                    let mut buffer = [0u8; 1500];
                    while !dhcp_stop.load(Ordering::Relaxed) {
                        let Ok((len, _peer)) = dhcp.recv_from(&mut buffer) else {
                            continue;
                        };
                        let Some(request) = parse_dhcp(&buffer[..len]) else {
                            continue;
                        };
                        let reply_type = match request.message_type {
                            1 => 2, // DISCOVER → OFFER
                            3 => 5, // REQUEST → ACK
                            _ => continue,
                        };
                        let assigned = assign_ip(request.mac, &dhcp_config);
                        let reply = build_reply(&request, &dhcp_config, assigned, reply_type);
                        let _ = dhcp.send_to(&reply, (Ipv4Addr::BROADCAST, 68));
                    }
                })
                .map_err(|error| error.to_string())?,
        );

        let tftp_stop = Arc::clone(&stop);
        threads.push(
            std::thread::Builder::new()
                .name("pxe-tftp".into())
                .spawn(move || {
                    let mut buffer = [0u8; 1500];
                    while !tftp_stop.load(Ordering::Relaxed) {
                        let Ok((len, peer)) = tftp.recv_from(&mut buffer) else {
                            continue;
                        };
                        let Some((filename, _mode)) = parse_rrq(&buffer[..len]) else {
                            continue;
                        };
                        let Some(path) = safe_join(&tftp_root, &filename) else {
                            let _ = tftp.send_to(&build_error(2, "access violation"), peer);
                            continue;
                        };
                        let Ok(data) = std::fs::read(&path) else {
                            let _ = tftp.send_to(&build_error(1, "file not found"), peer);
                            continue;
                        };
                        let mut block = 1u16;
                        let mut offset = 0usize;
                        loop {
                            let end = (offset + 512).min(data.len());
                            let chunk = &data[offset..end];
                            if tftp.send_to(&build_data(block, chunk), peer).is_err() {
                                break;
                            }
                            let mut ack = [0u8; 64];
                            match tftp.recv_from(&mut ack) {
                                Ok((n, from)) if from == peer && n >= 4 && ack[..2] == [0, 4] => {}
                                _ => break,
                            }
                            offset = end;
                            if chunk.len() < 512 {
                                break;
                            }
                            block = block.wrapping_add(1);
                        }
                    }
                })
                .map_err(|error| error.to_string())?,
        );

        Ok(Self { stop, threads })
    }

    /// 停止服务并等待线程退出。
    ///
    /// 置停止标志后 join 全部线程，最长约等待一个 500ms 超时周期。
    /// 可重复调用：线程已被 drain 掉后只再置一次标志，不阻塞。
    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
    }
}

/// 把 TFTP 文件名限制在根目录内。
///
/// 参数：root 根目录；name 客户端请求的文件名。
/// 返回：拼接后的路径；绝对路径、含 ".." 或盘符前缀时返回 None。
/// 说明：逐段只接受普通组件，"." 被忽略，因此无法逃出根目录。
fn safe_join(root: &Path, name: &str) -> Option<PathBuf> {
    let mut path = PathBuf::from(root);
    for component in Path::new(name).components() {
        match component {
            std::path::Component::Normal(part) => path.push(part),
            std::path::Component::CurDir => {}
            _ => return None,
        }
    }
    Some(path)
}

// 测试集：DHCP/TFTP 编解码、地址分配与路径限制。
// 覆盖：DISCOVER 解析、非 DHCP 报文拒绝、OFFER 回显与 PXE 选项、
// 地址池内稳定分配、TFTP 各类包往返、路径穿越被拒。
#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    /// 构造一个 DHCP DISCOVER 报文。
    fn discover(mac: [u8; 6], xid: u32) -> Vec<u8> {
        let mut packet = vec![1u8, 1, 6, 0];
        packet.extend_from_slice(&xid.to_be_bytes());
        packet.extend_from_slice(&[0, 0]); // secs
        packet.extend_from_slice(&[0x80, 0]); // broadcast
        packet.extend_from_slice(&[0; 4]); // ciaddr
        packet.extend_from_slice(&[0; 4]); // yiaddr
        packet.extend_from_slice(&[0; 4]); // siaddr
        packet.extend_from_slice(&[0; 4]); // giaddr
        packet.extend_from_slice(&mac);
        packet.extend_from_slice(&[0; 10]); // chaddr padding
        packet.extend_from_slice(&[0; 64]); // sname
        packet.extend_from_slice(&[0; 128]); // file
        packet.extend_from_slice(&[0x63, 0x82, 0x53, 0x63]); // magic cookie
        packet.extend_from_slice(&[53, 1, 1]); // DHCPDISCOVER
        packet.extend_from_slice(&[60, 9]); // vendor class
        packet.extend_from_slice(b"PXEClient");
        packet.push(255);
        packet
    }

    #[test]
    fn parses_a_discover() {
        let request = parse_dhcp(&discover([0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0x01], 0x12345678))
            .expect("parse");
        assert_eq!(request.message_type, 1);
        assert_eq!(request.xid, 0x12345678);
        assert_eq!(request.mac, [0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0x01]);
        assert_eq!(request.vendor.as_deref(), Some("PXEClient"));
    }

    #[test]
    fn rejects_non_dhcp_packets() {
        assert!(parse_dhcp(&[]).is_none());
        assert!(parse_dhcp(&[1, 1, 6, 0]).is_none(), "太短");
        let mut packet = discover([0; 6], 1);
        packet[236] = 0; // 破坏 magic cookie
        assert!(parse_dhcp(&packet).is_none());
    }

    #[test]
    fn builds_an_offer_with_pxe_options() {
        let request = parse_dhcp(&discover([1, 2, 3, 4, 5, 6], 7)).expect("parse");
        let config = PxeConfig {
            server_ip: Ipv4Addr::new(192, 168, 50, 1),
            pool_start: Ipv4Addr::new(192, 168, 50, 100),
            pool_end: Ipv4Addr::new(192, 168, 50, 200),
            boot_file: "ipxe.efi".into(),
            lease_secs: 3600,
        };
        let reply = build_reply(&request, &config, Ipv4Addr::new(192, 168, 50, 100), 2);
        assert_eq!(reply[0], 2, "op = BOOTREPLY");
        assert_eq!(&reply[4..8], &7u32.to_be_bytes(), "xid 回显");
        assert_eq!(&reply[16..20], &[192, 168, 50, 100], "yiaddr");
        assert_eq!(&reply[28..34], &[1, 2, 3, 4, 5, 6], "chaddr 回显");
        let options = parse_options(&reply[240..]).expect("options");
        assert_eq!(options.get(&53).map(Vec::as_slice), Some(&[2u8][..]), "OFFER");
        assert_eq!(options.get(&54).map(Vec::as_slice), Some(&[192, 168, 50, 1][..]));
        assert_eq!(options.get(&66).map(Vec::as_slice), Some(&[192, 168, 50, 1][..]));
        assert_eq!(options.get(&67).map(Vec::as_slice), Some(&b"ipxe.efi"[..]));
        assert_eq!(options.get(&1).map(Vec::as_slice), Some(&[255, 255, 255, 0][..]));
        assert_eq!(options.get(&3).map(Vec::as_slice), Some(&[192, 168, 50, 1][..]));
    }

    #[test]
    fn pool_assignment_is_stable_and_in_range() {
        let config = PxeConfig {
            server_ip: Ipv4Addr::new(192, 168, 50, 1),
            pool_start: Ipv4Addr::new(192, 168, 50, 100),
            pool_end: Ipv4Addr::new(192, 168, 50, 105),
            boot_file: "ipxe.efi".into(),
            lease_secs: 3600,
        };
        let first = assign_ip([1, 2, 3, 4, 5, 6], &config);
        assert_eq!(first, assign_ip([1, 2, 3, 4, 5, 6], &config), "同一 MAC 地址固定");
        let range = u32::from(config.pool_start)..=u32::from(config.pool_end);
        for mac in [[1; 6], [2; 6], [3; 6], [9, 8, 7, 6, 5, 4]] {
            assert!(range.contains(&u32::from(assign_ip(mac, &config))), "地址应在池内");
        }
    }

    #[test]
    fn tftp_packets_roundtrip() {
        let rrq = [&[0u8, 1][..], b"ipxe.efi", &[0u8], b"octet", &[0u8]].concat();
        assert_eq!(parse_rrq(&rrq), Some(("ipxe.efi".to_string(), "octet".to_string())));
        assert_eq!(parse_rrq(&[0, 2, 1, 2, 3, 4]), None, "非读请求");

        let data = build_data(1, b"hello");
        assert_eq!(&data[..2], &[0, 3]);
        assert_eq!(&data[2..4], &[0, 1]);
        assert_eq!(&data[4..], b"hello");

        assert_eq!(build_ack(1), vec![0, 4, 0, 1]);
        assert_eq!(build_error(1, "not found"), [&[0u8, 5, 0, 1][..], b"not found", &[0u8]].concat());
    }

    #[test]
    fn tftp_paths_stay_inside_the_root() {
        let root = std::path::Path::new("D:\\pxe");
        assert_eq!(safe_join(root, "ipxe.efi"), Some(root.join("ipxe.efi")));
        assert_eq!(safe_join(root, "sub/boot.ipxe"), Some(root.join("sub").join("boot.ipxe")));
        assert_eq!(safe_join(root, "../evil.efi"), None);
        assert_eq!(safe_join(root, "C:\\Windows\\evil"), None);
        assert_eq!(safe_join(root, "/abs"), None);
    }
}