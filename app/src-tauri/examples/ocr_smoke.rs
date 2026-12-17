//! 本机 OCR 冒烟：抓一帧采集画面 → PNG → 本地 OCR 服务。
//!
//! 手动冒烟，依赖采集卡与 127.0.0.1:18701 的 OCR 服务；任一步失败都会
//! panic。成功后打印格式信息与最多 12 行 OCR 文本，便于快速判断链路是否可用。

use app_lib::ai::ocr::{LocalOcr, OcrTask};
use app_lib::capture;

#[tokio::main]
async fn main() {
    capture::init();
    let cams = capture::list_cameras().expect("enumerate cameras");
    let (index, name) = cams
        .into_iter()
        .find(|(_, n)| n.contains("USB3 Video"))
        .expect("USB3 Video capture card");
    let mut cam = capture::open(index, 1920, 1080).expect("open capture card");
    let frame = capture::grab(&mut cam).expect("grab frame");
    cam.stop_stream().ok();
    println!(
        "frame {name} {}x{} {:?}",
        frame.width, frame.height, frame.format
    );
    let rgb = frame.to_rgb().expect("rgb");
    let image: image::RgbImage =
        image::ImageBuffer::from_raw(frame.width, frame.height, rgb).expect("image buffer");
    let mut png = Vec::new();
    image
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .expect("encode png");
    let text = LocalOcr::default_local()
        .recognize_png(&png, OcrTask::Doc)
        .await
        .expect("local ocr");
    println!("--- OCR ({} chars) ---", text.chars().count());
    for line in text.lines().take(12) {
        println!("{line}");
    }
}
