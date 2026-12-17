//! CH9329 串口链路：打开 COM 口、发送协议帧、读取芯片回包。
//!
//! 本模块持有真实的串口句柄，属于有副作用的 IO 层：open 会独占 COM 口，
//! send 立即把字节写给芯片，request 额外等待并读取回包。协议字节的拼接
//! 在 protocol 子模块中完成，这里只负责传输与超时处理。

pub mod protocol;

use std::io::{self, Read, Write};
use std::time::Duration;

use serialport::{SerialPort, SerialPortInfo};

/// CH9329 串口设备句柄。
///
/// 持有独占打开的串口；Drop 时由 serialport 关闭端口。所有方法都需要
/// &mut self，因此同一设备同一时刻只能有一个操作，天然串行化。
pub struct Ch9329 {
    /// 已打开的串口；读取超时 300ms。
    port: Box<dyn SerialPort>,
}

impl Ch9329 {
    /// 按端口名与波特率打开串口。
    ///
    /// 参数：name 形如 "COM16"；baud 常用 9600（CH9329 默认）。
    /// 返回：打开成功的设备句柄；端口不存在、被占用或无权限时返回
    /// serialport::Error。读取超时固定为 300ms，影响 request 的等待上限。
    pub fn open(name: &str, baud: u32) -> Result<Self, serialport::Error> {
        let port = serialport::new(name, baud)
            .timeout(Duration::from_millis(300))
            .open()?;
        Ok(Self { port })
    }

    /// 枚举本机当前可见的串口。
    ///
    /// 返回：串口信息列表（端口名、USB VID/PID 等）；枚举失败时返回
    /// serialport::Error。调用方通常按 USB VID 过滤出 CH340/CH343，
    /// 避免误选蓝牙串口。
    pub fn available_ports() -> Result<Vec<SerialPortInfo>, serialport::Error> {
        serialport::available_ports()
    }

    /// 发送一帧命令。
    ///
    /// 参数：frame 为 protocol 生成的完整帧。
    /// 返回：写透并 flush 后为 Ok；串口断开或写入失败时返回 io::Error。
    /// 不读取芯片回包，也不校验应答。
    pub fn send(&mut self, frame: &[u8]) -> io::Result<()> {
        self.port.write_all(frame)?;
        self.port.flush()
    }

    /// 发送一帧并读取回包；超时返回空。
    ///
    /// 参数：frame 要发送的完整帧；buf 接收缓冲区。
    /// 返回：实际读到的字节数；读取超时按 Ok(0) 处理，而不是错误，
    /// 因为芯片对部分命令本来就可能不应答。其它 IO 错误原样返回。
    /// 副作用：先写串口，再固定休眠 120ms 等芯片处理，最后阻塞读取。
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
    ///
    /// 返回：芯片回包原始字节（最长 64 字节）；无应答时为空向量。
    /// 不回包并不代表命令失败，只是芯片未响应。
    pub fn query_info(&mut self) -> io::Result<Vec<u8>> {
        let mut buf = [0u8; 64];
        let n = self.request(&protocol::frame(protocol::cmd::GET_INFO, &[]), &mut buf)?;
        Ok(buf[..n].to_vec())
    }

    /// 读取参数配置（CMD_GET_PARA_CFG）。
    ///
    /// 返回：芯片回包原始字节（最长 128 字节）；无应答时为空向量。
    pub fn query_config(&mut self) -> io::Result<Vec<u8>> {
        let mut buf = [0u8; 128];
        let n = self.request(&protocol::frame(protocol::cmd::GET_CFG, &[]), &mut buf)?;
        Ok(buf[..n].to_vec())
    }

    /// 发送键盘普通报告。
    ///
    /// 参数：modifiers 修饰键位掩码；keys 6 个 HID 用法码。
    /// 只发送不等待应答；串口错误通过 io::Result 返回给调用方。
    pub fn keyboard(&mut self, modifiers: u8, keys: [u8; 6]) -> io::Result<()> {
        self.send(&protocol::keyboard(modifiers, keys))
    }

    /// 松开所有按键。
    ///
    /// 依次发送键盘全松开与鼠标全松开两帧；第一帧失败时直接返回错误，
    /// 第二帧不会再发送。用于模式切换、退出和看门狗兜底。
    pub fn release_all(&mut self) -> io::Result<()> {
        self.send(&protocol::keyboard_release())?;
        self.send(&protocol::mouse_release())
    }
}

// 测试集：真实 CH9329 设备的串口连通性与回包校验。
// 默认 #[ignore]，需要插上硬件并显式 --ignored 才运行；按 CH340 的
// USB VID 0x1A86 选口，避免误开蓝牙串口。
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
