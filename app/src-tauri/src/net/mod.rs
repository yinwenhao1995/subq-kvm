//! 网线通道：HTTP 文件互传、SMB 与 RDP 辅助。
//!
//! 子模块分工：file_server 是带令牌认证的 HTTP 文件服务器；direct_link 负责
//! 静态 IP 配置校验、对端地址推导与 RDP/SMB 命令生成；power 提供 Wake-on-LAN
//! 与进入 BIOS 的按键计划；probe 探测被控端开放的服务端口；winrm 通过
//! WinRM 执行远程命令；pxe 提供最小 DHCP/TFTP 网络启动服务；totp 生成
//! 一次性动态口令。

pub mod file_server;
pub mod direct_link;
pub mod power;
pub mod probe;
pub mod winrm;
pub mod pxe;
pub mod totp;
