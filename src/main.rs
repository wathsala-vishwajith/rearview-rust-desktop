use gpui::{
    actions, div, img, point, prelude::*, px, size, App, Bounds, Context,
    ObjectFit, Render, RenderImage, Task, Window, WindowBounds, WindowOptions,
};
use nokhwa::{
    pixel_format::RgbAFormat,
    utils::{CameraIndex, RequestedFormat, RequestedFormatType},
    Camera,
};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::thread::{self, JoinHandle};
use std::time::Duration;

actions!(mirror, [QuitApp]);

struct CameraView {
    frame: Option<Arc<RenderImage>>,
    _task: Task<()>,
    _camera_thread: Option<JoinHandle<()>>,
}

impl Render for CameraView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(frame) = &self.frame {
            img(frame.clone())
                .w_full()
                .h_full()
                .object_fit(ObjectFit::Cover)
                .into_any_element()
        } else {
            div()
                .w_full()
                .h_full()
                .flex()
                .justify_center()
                .items_center()
                .text_xl()
                .text_color(gpui::rgb(0xffffff))
                .child("Waiting for camera…")
                .into_any_element()
        }
    }
}

fn main() {
    gpui_platform::application().run(|cx: &mut App| {
        // Bounded channel: capacity 1 means at most one frame is in flight.
        let (frame_tx, frame_rx) = flume::bounded::<Arc<RenderImage>>(1);

        let stop = Arc::new(AtomicBool::new(false));
        let stop_for_thread = stop.clone();
        let stop_for_quit = stop.clone();

        // Camera capture thread.
        let camera_thread = thread::spawn(move || {
            let format = RequestedFormat::new::<RgbAFormat>(
                RequestedFormatType::AbsoluteHighestFrameRate,
            );

            let mut camera = match Camera::new(CameraIndex::Index(0), format) {
                Ok(c) => c,
                Err(e) => {
                    eprintln!("failed to open camera: {e}");
                    return;
                }
            };

            if let Err(e) = camera.open_stream() {
                eprintln!("failed to open stream: {e}");
                return;
            }

            let mut bgra_scratch: Vec<u8> = Vec::new();

            while !stop_for_thread.load(Ordering::Relaxed) {
                let frame = match camera.frame() {
                    Ok(f) => f,
                    Err(e) => {
                        eprintln!("frame error: {e}");
                        thread::sleep(Duration::from_millis(10));
                        continue;
                    }
                };

                let mut rgba = match frame.decode_image::<RgbAFormat>() {
                    Ok(img) => img.into_raw(),
                    Err(e) => {
                        eprintln!("decode error: {e}");
                        continue;
                    }
                };

                // Swap R and B in-place. GPUI's RenderImage expects BGRA.
                for px in rgba.chunks_exact_mut(4) {
                    px.swap(0, 2);
                }

                bgra_scratch.clear();
                bgra_scratch.extend_from_slice(&rgba);

                let width = frame.resolution().width();
                let height = frame.resolution().height();

                let image_buffer = match image::RgbaImage::from_raw(width, height, rgba) {
                    Some(buf) => buf,
                    None => {
                        eprintln!("buffer size mismatch");
                        continue;
                    }
                };

                let render_image =
                    Arc::new(RenderImage::new(vec![image::Frame::new(image_buffer)]));

                let _ = frame_tx.try_send(render_image);
            }

            let _ = camera.stop_stream();
        });

        // GPUI task that pumps frames from the channel into the view.
        let view = cx.new(|cx| {
            let task = cx.spawn(async move |this, cx| {
                while let Ok(frame) = frame_rx.recv_async().await {
                    this.update(cx, |view: &mut CameraView, cx| {
                        view.frame = Some(frame);
                        cx.notify();
                    })
                    .ok();
                }
            });

            CameraView {
                frame: None,
                _task: task,
                _camera_thread: Some(camera_thread),
            }
        });

        let bounds = Bounds::new(point(px(0.), px(0.)), size(px(1280.), px(720.)));
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            ..Default::default()
        };

        cx.open_window(options, |_window, _cx| view)
            .detach_and_log_err(cx);

        // Clone inside the FnMut closure so the returned future owns its Arc.
        cx.on_app_quit(move |_| {
            let stop = stop_for_quit.clone();
            async move {
                stop.store(true, Ordering::Relaxed);
            }
        })
        .detach();
    });
}