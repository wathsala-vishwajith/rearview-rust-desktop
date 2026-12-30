#![cfg(not(target_os = "macos"))]

use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use flume::Sender;
use gpui::RenderImage;
use nokhwa::{
    pixel_format::RgbAFormat,
    utils::{CameraIndex, RequestedFormat, RequestedFormatType},
    Camera,
};

use crate::shared::{FALLBACK_FPS, FALLBACK_HEIGHT, FALLBACK_WIDTH};

/// Spawns the camera capture thread.
/// Frames are pushed into `tx` as `RenderImage` at a throttled rate.
pub fn spawn_camera_thread(
    tx: Sender<Arc<RenderImage>>,
    stop: Arc<AtomicBool>,
) -> JoinHandle<()> {
    thread::spawn(move || {
        let format = RequestedFormat::new::<RgbAFormat>(
            RequestedFormatType::Closest(nokhwa::utils::CameraFormat::new(
                nokhwa::utils::Resolution::new(FALLBACK_WIDTH, FALLBACK_HEIGHT),
                nokhwa::utils::FrameFormat::MJPEG,
                nokhwa::utils::FPS::FPS_30,
            )),
        );

        let mut camera = match Camera::new(CameraIndex::Index(0), format) {
            Ok(c) => c,
            Err(e) => {
                eprintln!("[fallback] failed to open camera: {e}");
                return;
            }
        };

        if let Err(e) = camera.open_stream() {
            eprintln!("[fallback] failed to open stream: {e}");
            return;
        }

        let frame_interval = Duration::from_millis(1000 / FALLBACK_FPS as u64);

        while !stop.load(Ordering::Relaxed) {
            let frame = match camera.frame() {
                Ok(f) => f,
                Err(e) => {
                    eprintln!("[fallback] frame error: {e}");
                    thread::sleep(Duration::from_millis(10));
                    continue;
                }
            };

            let rgba = match frame.decode_image::<RgbAFormat>() {
                Ok(img) => img.into_raw(),
                Err(e) => {
                    eprintln!("[fallback] decode error: {e}");
                    continue;
                }
            };

            let width = frame.resolution().width();
            let height = frame.resolution().height();

            let image_buffer = match image::RgbaImage::from_raw(width, height, rgba) {
                Some(buf) => buf,
                None => {
                    eprintln!("[fallback] buffer size mismatch");
                    continue;
                }
            };

            let render_image = Arc::new(RenderImage::new(vec![image::Frame::new(image_buffer)]));

            // Blocking send: the producer slows to the consumer's pace,
            // which keeps CPU usage bounded.
            if tx.send(render_image).is_err() {
                break;
            }

            thread::sleep(frame_interval);
        }

        let _ = camera.stop_stream();
    })
}