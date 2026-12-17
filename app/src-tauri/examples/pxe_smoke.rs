//! PXE 冒烟：启动 DHCP + TFTP 服务，用本地 TFTP 客户端实读一个文件并校验。
//!
//! 手动冒烟：需要管理员权限绑定 67/69；在临时目录生成 600 字节引导文件，
//! 本地客户端按 TFTP 协议分块读取并逐块 ACK，最后比对内容。
//! 内容不一致时以退出码 1 结束；服务端在读完后显式 stop，临时目录被清理。

use std::net::{Ipv4Addr, UdpSocket};
use std::time::Duration;

use app_lib::net::pxe::{build_ack, parse_rrq, PxeConfig, PxeServer};

fn main() {
    let root = std::env::temp_dir().join(format!("usb-kvm-pxe-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("tftp root");
    let payload: Vec<u8> = (0..600u32).map(|i| (i % 251) as u8).collect();
    std::fs::write(root.join("hello.bin"), &payload).expect("seed boot file");

    let config = PxeConfig {
        server_ip: Ipv4Addr::new(127, 0, 0, 1),
        pool_start: Ipv4Addr::new(127, 0, 0, 2),
        pool_end: Ipv4Addr::new(127, 0, 0, 10),
        boot_file: "hello.bin".into(),
        lease_secs: 3600,
    };
    let mut server = match PxeServer::start(config, root.clone()) {
        Ok(server) => server,
        Err(error) => {
            println!("PXE start failed: {error}");
            std::process::exit(1);
        }
    };
    println!("PXE server started (DHCP 67 + TFTP 69)");

    // TFTP 客户端：读 hello.bin
    let client = UdpSocket::bind("127.0.0.1:0").expect("client bind");
    client
        .set_read_timeout(Some(Duration::from_secs(2)))
        .expect("timeout");
    let rrq = [&[0u8, 1][..], b"hello.bin", &[0u8], b"octet", &[0u8]].concat();
    client.send_to(&rrq, ("127.0.0.1", 69)).expect("send rrq");

    let mut received = Vec::new();
    let mut buffer = [0u8; 1024];
    loop {
        let (len, peer) = client.recv_from(&mut buffer).expect("recv data");
        if len < 4 || buffer[..2] != [0, 3] {
            break;
        }
        let block = u16::from_be_bytes([buffer[2], buffer[3]]);
        received.extend_from_slice(&buffer[4..len]);
        client.send_to(&build_ack(block), peer).expect("ack");
        if len - 4 < 512 {
            break;
        }
    }
    server.stop();

    println!("received {} bytes (expected {})", received.len(), payload.len());
    println!("content matches: {}", received == payload);
    let rrq_ok = parse_rrq(&rrq).map(|(name, _)| name == "hello.bin").unwrap_or(false);
    println!("parse_rrq: {rrq_ok}");
    let _ = std::fs::remove_dir_all(&root);
    if received != payload {
        std::process::exit(1);
    }
}
