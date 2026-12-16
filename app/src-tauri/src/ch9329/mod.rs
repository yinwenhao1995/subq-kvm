//! CH9329 串口链路：打开 COM 口、发送协议帧、读取芯片回包。

pub mod protocol;

use std::io::{self, Read, Write};
use std::time::Duration;

use serialport::{SerialPort, SerialPortInfo};

pub struct Ch9329 {
    port: Box<dyn SerialPort>,
}

impl Ch9329 {
    pub fn open(name: &str, baud: u32) -> Result<Self, serialport::Error> {
        let port = serialport::new(name, baud)
            .timeout(Duration::from_millis(300))
            .open()?;
        Ok(Self { port })
    }

    pub fn available_ports() -> Result<Vec<SerialPortInfo>, serialport::Error> {
        serialport::available_ports()
    }

    /// 发送一帧命令。
    pub fn send(&mut self, frame: &[u8]) -> io::Result<()> {
        self.port.write_all(frame)?;
        self.port.flush()
    }

    /// 发送一帧并读取回包；超时返回空。
    pub fn request(&mut self, frame: &[u8], buf: &mut [u8]) -> io::Result<usize> {
        self.send(frame)?;
        std::thread::sleep(Duration::from_millis(120));
        match self.port.read(buf) {
            Ok(n) => Ok(n),
            Err(e) if e.kind() == io::ErrorKind::TimedOut => Ok(0),
            Err(e) => Err(e),
        }
    }

    /// 读取芯片信息（CMD_GET_INFO）。
    pub fn query_info(&mut self) -> io::Result<Vec<u8>> {
        let mut buf = [0u8; 64];
        let n = self.request(&protocol::frame(protocol::cmd::GET_INFO, &[]), &mut buf)?;
        Ok(buf[..n].to_vec())
    }

    /// 读取参数配置（CMD_GET_PARA_CFG）。
    pub fn query_config(&mut self) -> io::Result<Vec<u8>> {
        let mut buf = [0u8; 128];
        let n = self.request(&protocol::frame(protocol::cmd::GET_CFG, &[]), &mut buf)?;
        Ok(buf[..n].to_vec())
    }

    /// 发送键盘普通报告。
    pub fn keyboard(&mut self, modifiers: u8, keys: [u8; 6]) -> io::Result<()> {
        self.send(&protocol::keyboard(modifiers, keys))
    }

    /// 松开所有按键。
    pub fn release_all(&mut self) -> io::Result<()> {
        self.send(&protocol::keyboard_release())?;
        self.send(&protocol::mouse_release())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 真机测试：需要 CH9329 已插上。运行: cargo test -- --ignored
    #[test]
    #[ignore]
    fn real_device_responds() {
        let ports = Ch9329::available_ports().expect("list ports");
        // CH340 的 USB VID 是 0x1A86；不要误选蓝牙串口。
        let port = ports
            .iter()
            .find_map(|p| match &p.port_type {
                serialport::SerialPortType::UsbPort(usb) if usb.vid == 0x1A86 => Some(p.port_name.clone()),
                _ => None,
            })
            .expect("a CH34x port");
        let mut dev = Ch9329::open(&port, 9600).expect("open port");
        let info = dev.query_info().expect("query info");
        assert_eq!(&info[..3], &[0x57, 0xAB, 0x00], "bad header: {info:02X?}");
        assert_eq!(info[3], 0x81, "bad command echo: {info:02X?}");
        let cfg = dev.query_config().expect("query config");
        assert_eq!(cfg[3], 0x88, "bad config echo: {cfg:02X?}");
        println!("port={port} info={info:02X?} cfg_len={}", cfg.len());
    }
}
