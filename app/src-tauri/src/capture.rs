//! 采集卡（UVC）视频采集。
//!
//! Windows 走 Media Foundation 后端；采集卡在系统里通常显示为 "USB3 Video"。
//!
//! 关键取舍：抓帧只保存采集卡输出的原始像素格式，颜色转换推迟到真正需要
//! RGB 的慢路径（OCR、AI、存图）。格式协商先枚举设备支持列表再显式选择，
//! 绕开 nokhwa 的帧率匹配缺陷。

use std::path::Path;

use nokhwa::{
    pixel_format::{FormatDecoder, RgbFormat},
    query,
    utils::{ApiBackend, CameraFormat, CameraIndex, FrameFormat, RequestedFormat, RequestedFormatType, Resolution},
    Camera,
};

/// 本模块统一错误类型：任意可跨线程传递的错误装箱，便于混合 nokhwa、
/// 图像编码与字符串错误。
pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

/// 一帧原始画面：保持采集卡的原始像素格式，避免每帧都做 CPU 颜色转换。
pub struct Frame {
    /// 像素宽度。
    pub width: u32,
    /// 像素高度。
    pub height: u32,
    /// 原始像素格式（决定 data 的排布与每像素字节数）。
    pub format: FrameFormat,
    /// 原始像素数据，长度由格式与分辨率决定。
    pub data: Vec<u8>,
}

impl Frame {
    /// 转成 RGB888。供 AI 截图、OCR、保存图片等慢路径按需调用。
    ///
    /// 返回：按行优先排列的 RGB 三通道数据，长度为宽×高×3。
    /// 错误：非 YUYV 格式交给 nokhwa 解码，格式不受支持或数据长度不符时
    /// 返回错误；YUYV 走本文件的定点实现，不会失败（数据不足时剩余像素为黑）。
    /// 说明：每帧都分配新缓冲，不适合放进抓帧热路径。
    pub fn to_rgb(&self) -> Result<Vec<u8>> {
        match self.format {
            FrameFormat::YUYV => Ok(yuyv_to_rgb(&self.data, self.width as usize, self.height as usize)),
            format => Ok(RgbFormat::write_output(
                format,
                Resolution::new(self.width, self.height),
                &self.data,
            )?),
        }
    }
}

/// 初始化采集后端并请求摄像头权限。
///
/// 返回：无；权限结果在异步回调里只写一行日志，调用方拿不到结果。
/// 说明：Windows 下通常直接授权；必须在使用任何设备前调用一次。
pub fn init() {
    nokhwa::nokhwa_initialize(|granted| {
        log::info!("camera permission granted={granted}");
    });
}

/// 枚举采集设备，返回（索引，名称）。
///
/// 返回：设备列表，索引可用于 open，名称用于展示（如 "USB3 Video"）。
/// 错误：后端初始化或枚举失败时返回错误；没有设备时返回空列表而不是错误。
pub fn list_cameras() -> Result<Vec<(CameraIndex, String)>> {
    let cams = query(ApiBackend::Auto)?;
    Ok(cams.into_iter().map(|c| (c.index().clone(), c.human_name())).collect())
}

/// 在设备支持的格式里挑最优：目标分辨率优先，其次 MJPEG > YUYV，
/// 再次分辨率面积，最后帧率。
///
/// 参数：formats 设备支持且可解码的格式；width/height 目标分辨率。
/// 返回：最优格式；列表为空时 None。
/// 排序键：(是否精确命中, 是否不超过目标) > 编码 > 面积 > 帧率。
/// 说明：元组全部相同时 max_by_key 返回列表中最后一项。
pub fn choose_format(formats: &[CameraFormat], width: u32, height: u32) -> Option<CameraFormat> {
    formats.iter().copied().max_by_key(|f| {
        let exact = f.width() == width && f.height() == height;
        let fits = f.width() <= width && f.height() <= height;
        let res_rank = if exact {
            2
        } else if fits {
            1
        } else {
            0
        };
        let codec_rank = match f.format() {
            FrameFormat::MJPEG => 2,
            FrameFormat::YUYV => 1,
            _ => 0,
        };
        (res_rank, codec_rank, f.width() * f.height(), f.frame_rate())
    })
}

/// 打开指定设备，按目标分辨率与最高可用帧率协商格式。
///
/// nokhwa 的 `Closest` 在匹配帧率时用的是“请求的分辨率”而不是实际选中的
/// 分辨率，采集卡上容易落到 1fps 的低速格式；这里先查询设备支持的格式再显式选择。
///
/// 参数：index 设备索引；width/height 期望分辨率。
/// 返回：已打开并开始串流的 Camera，调用方负责 stop_stream。
/// 错误：设备打不开、格式协商失败或开始串流失败时返回错误。
/// 说明：先临时打开设备枚举格式再丢弃（drop），然后用精确格式重新打开；
/// 枚举失败时退回 Closest 并记录警告，而不是直接失败。
pub fn open(index: CameraIndex, width: u32, height: u32) -> Result<Camera> {
    let mut probe = Camera::new(
        index.clone(),
        RequestedFormat::new::<RgbFormat>(RequestedFormatType::None),
    )?;
    let decodable = probe
        .compatible_camera_formats()
        .map(|formats| {
            formats
                .into_iter()
                .filter(|f| RgbFormat::FORMATS.contains(&f.format()))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    drop(probe);
    let requested = match choose_format(&decodable, width, height) {
        Some(fmt) => {
            log::info!("capture format: {fmt}");
            RequestedFormatType::Exact(fmt)
        }
        None => {
            log::warn!("capture format list unavailable, falling back to closest");
            RequestedFormatType::Closest(CameraFormat::new(
                Resolution::new(width, height),
                FrameFormat::MJPEG,
                30,
            ))
        }
    };
    let mut cam = Camera::new(index, RequestedFormat::new::<RgbFormat>(requested))?;
    cam.open_stream()?;
    Ok(cam)
}

/// 取一帧原生画面（不做颜色转换）。
///
/// 参数：cam 已开始串流的采集设备。
/// 返回：携带原始格式与像素数据的帧。
/// 错误：设备断开、读帧超时时返回错误；不重试。
/// 说明：不会改变帧率或格式配置。
pub fn grab(cam: &mut Camera) -> Result<Frame> {
    let buffer = cam.frame()?;
    let res = buffer.resolution();
    Ok(Frame {
        width: res.width(),
        height: res.height(),
        format: buffer.source_frame_format(),
        data: buffer.buffer().to_vec(),
    })
}

/// YUYV(4:2:2) 转 RGB888：逐像素定点运算，顺序写满整个缓冲区。
///
/// 每 4 字节（Y0 U Y1 V）对应两个像素；宽度为奇数时最后一对像素跨行，
/// 顺序写入恰好覆盖整块图像。
///
/// 参数：src YUYV 数据；width/height 像素尺寸。
/// 返回：宽×高×3 的 RGB 缓冲，始终是满长向量。
/// 边界：src 不足时剩余像素保持 0（黑）；输出写满后提前 break；
/// 不检查 src 是否与尺寸匹配，也不报错。
/// 说明：BT.601 有限范围→全范围，8 位定点，单像素误差通常 ≤2。
pub fn yuyv_to_rgb(src: &[u8], width: usize, height: usize) -> Vec<u8> {
    let mut out = vec![0u8; width * height * 3];
    let mut o = 0usize;
    for yuyv in src.chunks_exact(4) {
        if o + 3 > out.len() {
            break;
        }
        let y0 = i32::from(yuyv[0]);
        let u = i32::from(yuyv[1]) - 128;
        let y1 = i32::from(yuyv[2]);
        let v = i32::from(yuyv[3]) - 128;
        // BT.601 有限范围转全范围，8 位定点系数。
        let r = (359 * v + 128) >> 8;
        let g = (-88 * u - 183 * v + 128) >> 8;
        let b = (454 * u + 128) >> 8;
        out[o] = (y0 + r).clamp(0, 255) as u8;
        out[o + 1] = (y0 + g).clamp(0, 255) as u8;
        out[o + 2] = (y0 + b).clamp(0, 255) as u8;
        if o + 6 <= out.len() {
            out[o + 3] = (y1 + r).clamp(0, 255) as u8;
            out[o + 4] = (y1 + g).clamp(0, 255) as u8;
            out[o + 5] = (y1 + b).clamp(0, 255) as u8;
        }
        o += 6;
    }
    out
}

/// 亮度统计（均值, 方差）：方差接近 0 通常意味着纯色/黑屏/无信号。
///
/// 参数：frame 任意格式的帧。
/// 返回：(均值, 方差)，取值 0..=255 与 0..≈16256；空数据返回 (0,0)。
/// YUYV 直接取 Y 分量；其它格式先转 RGB 再取三通道平均，转换失败时按空
/// 数据处理。方差用 E[x²]-E[x]² 计算并截断到非负，避免浮点误差产生负数。
pub fn luma_stats(frame: &Frame) -> (f64, f64) {
    let samples: Vec<u8> = match frame.format {
        // YUYV 每 4 字节里第 0、2 字节是亮度。
        FrameFormat::YUYV => frame
            .data
            .chunks_exact(4)
            .flat_map(|chunk| [chunk[0], chunk[2]])
            .collect(),
        // 其他格式先转 RGB，再取三通道平均。
        _ => frame
            .to_rgb()
            .map(|rgb| {
                rgb.chunks_exact(3)
                    .map(|px| ((u16::from(px[0]) + u16::from(px[1]) + u16::from(px[2])) / 3) as u8)
                    .collect()
            })
            .unwrap_or_default(),
    };
    if samples.is_empty() {
        return (0.0, 0.0);
    }
    let count = samples.len() as f64;
    let sum: f64 = samples.iter().map(|value| f64::from(*value)).sum();
    let sum_sq: f64 = samples
        .iter()
        .map(|value| f64::from(*value) * f64::from(*value))
        .sum();
    let mean = sum / count;
    (mean, (sum_sq / count - mean * mean).max(0.0))
}

/// 采集画面状态：黑屏/无信号、系统未进桌面（BIOS/引导）、桌面。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ScreenKind {
    /// 黑屏或无信号（关机、休眠或没接 HDMI）。
    Blank,
    /// 已启动但还没进桌面（BIOS/POST/引导菜单/登录前）。
    Boot,
    /// 桌面（高分辨率且画面有内容）。
    Desktop,
}

/// 按分辨率与亮度方差粗略判断画面状态。
///
/// BIOS/POST 与引导界面通常是低分辨率，桌面则至少 720p；
/// 方差接近 0 说明画面是纯色（多半是黑屏/无信号）。
///
/// 参数：width/height 分辨率；variance 亮度方差（来自 luma_stats）。
/// 返回：Blank（无尺寸或方差 < 0.5）、Boot（低于 720p）、Desktop。
/// 说明：只是启发式判断，BIOS 高分屏或纯色桌面可能被误判。
pub fn classify_screen(width: u32, height: u32, variance: f64) -> ScreenKind {
    if width == 0 || height == 0 || variance < 0.5 {
        return ScreenKind::Blank;
    }
    if width < 1280 || height < 720 {
        return ScreenKind::Boot;
    }
    ScreenKind::Desktop
}

/// 把一帧保存为 PNG（用于测试与截图）。/// 把一帧保存为 PNG（用于测试与截图）。
/// 参数：path 输出文件路径；frame 要保存的帧。
/// 返回：保存成功为 Ok(())。
/// 错误：颜色转换失败、缓冲长度与尺寸不符、文件写入失败时返回错误。
/// 副作用：写盘，已存在的同名文件会被 image 库覆盖。
pub fn save_png(path: &Path, frame: &Frame) -> Result<()> {
    let rgb = frame.to_rgb()?;
    let img: image::RgbImage = image::ImageBuffer::from_raw(frame.width, frame.height, rgb)
        .ok_or("invalid frame buffer")?;
    img.save(path)?;
    Ok(())
}

// 测试集：画面分类、亮度统计、YUYV 转换与格式选择。
// 另含两个 #[ignore] 的真机用例（抓帧/列格式），需要采集卡并显式 --ignored。
// 纯逻辑用例不访问硬件，可在任何机器上运行。
#[cfg(test)]
mod tests {
    use super::*;

    /// 真机测试：需要采集卡已插上。运行: cargo test capture -- --ignored --nocapture
    #[test]
    #[ignore]
    fn real_capture_grabs_frame() {
        init();
        let cams = list_cameras().expect("enumerate cameras");
        println!("cameras: {cams:?}");
        let (index, name) = cams
            .into_iter()
            .find(|(_, n)| n.contains("USB3 Video"))
            .expect("USB3 Video capture card");
        let mut cam = open(index, 1920, 1080).expect("open capture card");
        // camera_format() 的帧率字段受依赖库 bug 影响（读到的是分母），只作参考。
        println!("opened {name}: {:?}", cam.camera_format());
        let n = 5;
        let start = std::time::Instant::now();
        let buffers: Vec<_> = (0..n).map(|_| cam.frame().expect("raw frame")).collect();
        let raw_elapsed = start.elapsed();
        println!(
            "raw: {n} frames in {raw_elapsed:?} = {:.1} fps",
            n as f64 / raw_elapsed.as_secs_f64()
        );
        let start = std::time::Instant::now();
        for buffer in &buffers {
            let _ = buffer.decode_image::<RgbFormat>().expect("decode frame");
        }
        println!("nokhwa decode: {:?}", start.elapsed());
        let start = std::time::Instant::now();
        for buffer in &buffers {
            let res = buffer.resolution();
            let _ = yuyv_to_rgb(buffer.buffer(), res.width() as usize, res.height() as usize);
        }
        println!("our yuyv decode: {:?}", start.elapsed());
        let frame = grab(&mut cam).expect("grab frame");
        let out = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../capture-test.png");
        save_png(&out, &frame).expect("save png");
        println!("captured {}x{} -> {}", frame.width, frame.height, out.display());
        cam.stop_stream().ok();
    }

    #[test]
    fn screen_state_classifies_blank_boot_and_desktop() {
        assert_eq!(classify_screen(1920, 1080, 4000.0), ScreenKind::Desktop);
        assert_eq!(classify_screen(1024, 768, 3000.0), ScreenKind::Boot);
        assert_eq!(classify_screen(800, 600, 1200.0), ScreenKind::Boot);
        assert_eq!(classify_screen(1920, 1080, 0.0), ScreenKind::Blank);
        assert_eq!(classify_screen(0, 0, 0.0), ScreenKind::Blank);
    }

    #[test]
    fn luma_stats_of_flat_frame_is_zero_variance() {
        // 2x2 全黑 YUYV（Y=16 是有限范围黑）
        let frame = Frame {
            width: 2,
            height: 2,
            format: FrameFormat::YUYV,
            data: vec![16, 128, 16, 128, 16, 128, 16, 128],
        };
        let (mean, variance) = luma_stats(&frame);
        assert!((mean - 16.0).abs() < 0.001, "mean={mean}");
        assert!(variance < 0.001, "variance={variance}");
    }

    #[test]
    fn luma_stats_detects_variation() {
        let frame = Frame {
            width: 2,
            height: 2,
            format: FrameFormat::YUYV,
            data: vec![0, 128, 255, 128, 0, 128, 255, 128],
        };
        let (mean, variance) = luma_stats(&frame);
        assert!((mean - 127.5).abs() < 0.001, "mean={mean}");
        assert!(variance > 1000.0, "variance={variance}");
    }

    #[test]
    fn yuyv_red_pair_converts_to_rgb() {
        // Y0=76 U=85 Y1=76 V=255 是 BT.601 的纯红。
        let rgb = yuyv_to_rgb(&[76, 85, 76, 255], 2, 1);
        assert_eq!(rgb.len(), 6);
        let near = |actual: u8, expected: i32| (i32::from(actual) - expected).abs() <= 2;
        assert!(near(rgb[0], 254), "R={}", rgb[0]);
        assert!(near(rgb[1], 0), "G={}", rgb[1]);
        assert!(near(rgb[2], 0), "B={}", rgb[2]);
        assert_eq!(&rgb[..3], &rgb[3..], "两个像素应相同");
    }

    #[test]
    fn choose_format_prefers_highest_fps_at_target_resolution() {
        let formats = [
            CameraFormat::new(Resolution::new(1920, 1080), FrameFormat::MJPEG, 1),
            CameraFormat::new(Resolution::new(1920, 1080), FrameFormat::MJPEG, 30),
            CameraFormat::new(Resolution::new(1280, 720), FrameFormat::MJPEG, 60),
        ];
        assert_eq!(
            choose_format(&formats, 1920, 1080),
            Some(CameraFormat::new(Resolution::new(1920, 1080), FrameFormat::MJPEG, 30))
        );
    }

    #[test]
    fn choose_format_prefers_exact_resolution_over_codec_and_fps() {
        let formats = [
            CameraFormat::new(Resolution::new(1920, 1080), FrameFormat::YUYV, 30),
            CameraFormat::new(Resolution::new(1280, 720), FrameFormat::MJPEG, 60),
        ];
        assert_eq!(
            choose_format(&formats, 1920, 1080),
            Some(CameraFormat::new(Resolution::new(1920, 1080), FrameFormat::YUYV, 30))
        );
    }

    #[test]
    fn choose_format_prefers_larger_resolution_below_target() {
        let formats = [
            CameraFormat::new(Resolution::new(640, 480), FrameFormat::MJPEG, 30),
            CameraFormat::new(Resolution::new(1280, 720), FrameFormat::MJPEG, 30),
        ];
        assert_eq!(
            choose_format(&formats, 1920, 1080),
            Some(CameraFormat::new(Resolution::new(1280, 720), FrameFormat::MJPEG, 30))
        );
    }

    #[test]
    fn choose_format_returns_none_for_empty_list() {
        assert_eq!(choose_format(&[], 1920, 1080), None);
    }

    /// 真机诊断：列出采集卡支持的全部格式（只看输出，不做断言）。
    /// 运行: cargo test capture -- --ignored --nocapture
    #[test]
    #[ignore]
    fn real_capture_lists_formats() {
        init();
        let cams = list_cameras().expect("enumerate cameras");
        let (index, name) = cams
            .into_iter()
            .find(|(_, n)| n.contains("USB3 Video"))
            .expect("USB3 Video capture card");
        let mut cam = Camera::new(index, RequestedFormat::new::<RgbFormat>(RequestedFormatType::None))
            .expect("open capture card");
        match cam.compatible_camera_formats() {
            Ok(formats) => {
                let mut sorted = formats;
                sorted.sort_by_key(|f| (f.width(), f.height(), f.frame_rate()));
                for f in &sorted {
                    println!("{name}: {f}");
                }
                println!("total {} formats", sorted.len());
            }
            Err(e) => println!("compatible_camera_formats failed: {e}"),
        }
    }
}