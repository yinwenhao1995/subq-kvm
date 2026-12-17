//! 文件服务器冒烟：在指定地址提供共享目录，直到进程被停止。
//!
//! 用法: file_server_smoke [共享目录] [监听地址]
//!
//! 手动冒烟：默认共享 D:\KVM-Share、监听 127.0.0.1:8080，参数可覆盖。
//! 不启用令牌认证，适合本机调试；目录或地址打不开会 panic，
//! 服务会一直运行到进程被 Ctrl+C 停止。

use app_lib::net::file_server::FileServer;

fn main() {
    let root = std::env::args()
        .nth(1)
        .unwrap_or_else(|| r"D:\KVM-Share".to_string());
    let bind = std::env::args()
        .nth(2)
        .unwrap_or_else(|| "127.0.0.1:8080".to_string());
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    runtime.block_on(async move {
        let server = FileServer::new(&root, None).expect("file server");
        let listener = tokio::net::TcpListener::bind(&bind).await.expect("bind");
        println!(
            "serving {} at http://{}/",
            root,
            listener.local_addr().expect("addr")
        );
        if let Err(error) = server.serve(listener).await {
            println!("server error: {error}");
        }
    });
}
