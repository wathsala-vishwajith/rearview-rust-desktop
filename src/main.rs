use gpui::{
    actions, div, img, prelude::*, px, size, App, Bounds, Context, KeyBinding, Menu, MenuItem,
    ObjectFit, Render, RenderImage, Task, Window, WindowBounds, WindowOptions,
};
use nokhwa::{
    pixel_format::RgbAFormat,
    utils::{CameraIndex, RequestedFormat, RequestedFormatType},
    Camera,
};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use std::thread::{self, JoinHandle};
use std::time::Duration;

actions!(
    mirror,
    [StartCamera, StopCamera, ToggleAlwaysOnTop, QuitApp]
);

// One camera picture, already mirrored and in GPUI's pixel order (BGRA).
struct RawFrame {
    width: u32,
    height: u32,
    bgra: Vec<u8>,
}

// Data shared between the camera thread and the UI.
#[derive(Default)]
struct Shared {
    frame: Mutex<Option<RawFrame>>, // newest picture, if any
    status: Mutex<String>,          // text for errors and progress
}

struct RearviewMirror {
    running: bool,
    always_on_top: bool,
    stop_flag: Arc<AtomicBool>,
    capture_thread: Option<JoinHandle<()>>,
    shared: Arc<Shared>,
    image: Option<Arc<RenderImage>>, // picture on screen now
    poll_task: Option<Task<()>>,     // timer that redraws the window
}

impl RearviewMirror {
    fn new() -> Self {
        Self {
            running: false,
            always_on_top: false,
            stop_flag: Arc::new(AtomicBool::new(false)),
            capture_thread: None,
            shared: Arc::new(Shared::default()),
            image: None,
            poll_task: None,
        }
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        if self.running {
            return;
        }
        self.stop_flag.store(false, Ordering::SeqCst);
        *self.shared.frame.lock().unwrap() = None;
        *self.shared.status.lock().unwrap() = "Starting camera...".to_string();

        let stop = self.stop_flag.clone();
        let shared = self.shared.clone();
        self.capture_thread = Some(thread::spawn(move || capture_loop(stop, shared)));

        // Timer: ask GPUI to redraw about 30 times per second.
        self.poll_task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(33))
                    .await;
                // Error means the view is gone. Then stop the loop.
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        }));

        self.running = true;
        cx.notify();
    }

    // Takes `&mut App`, so it also works from `observe_release`.
    fn stop(&mut self, cx: &mut App) {
        self.stop_flag.store(true, Ordering::SeqCst);
        self.poll_task = None; // dropping a Task cancels it
        if let Some(handle) = self.capture_thread.take() {
            let _ = handle.join();
        }
        *self.shared.frame.lock().unwrap() = None;
        if let Some(old) = self.image.take() {
            cx.drop_image(old, None); // free the GPU memory
        }
        self.running = false;
    }
}

// Runs on its own thread. Reads the camera until `stop` is true.
fn capture_loop(stop: Arc<AtomicBool>, shared: Arc<Shared>) {
    let set_status = |msg: &str| *shared.status.lock().unwrap() = msg.to_string();

    if !nokhwa::nokhwa_check() {
        set_status("No camera permission yet. Allow it, then press Start Camera again.");
        return;
    }

    let format = RequestedFormat::new::<RgbAFormat>(RequestedFormatType::AbsoluteHighestFrameRate);
    let mut camera = match Camera::new(CameraIndex::Index(0), format) {
        Ok(c) => c,
        Err(e) => {
            set_status(&format!("Cannot open camera: {e}"));
            return;
        }
    };
    if let Err(e) = camera.open_stream() {
        set_status(&format!("Cannot start stream: {e}"));
        return;
    }
    set_status("Waiting for first frame...");

    while !stop.load(Ordering::SeqCst) {
        match camera.frame() {
            Ok(buffer) => match buffer.decode_image::<RgbAFormat>() {
                Ok(rgba) => {
                    let (w, h) = (rgba.width(), rgba.height());
                    let bgra = mirror_rgba_to_bgra(rgba.as_raw(), w as usize, h as usize);
                    *shared.frame.lock().unwrap() = Some(RawFrame {
                        width: w,
                        height: h,
                        bgra,
                    });
                }
                Err(e) => set_status(&format!("Decode error: {e}")),
            },
            Err(e) => {
                set_status(&format!("Frame error: {e}"));
                thread::sleep(Duration::from_millis(100));
            }
        }
    }
    let _ = camera.stop_stream();
}

// Flip left-right (mirror) and swap red/blue (GPUI wants BGRA).
fn mirror_rgba_to_bgra(rgba: &[u8], width: usize, height: usize) -> Vec<u8> {
    let stride = width * 4;
    let mut out = vec![0u8; rgba.len()];
    for y in 0..height {
        let src = &rgba[y * stride..(y + 1) * stride];
        let dst = &mut out[y * stride..(y + 1) * stride];
        for x in 0..width {
            let s = x * 4;
            let d = (width - 1 - x) * 4;
            dst[d] = src[s + 2]; // blue
            dst[d + 1] = src[s + 1]; // green
            dst[d + 2] = src[s]; // red
            dst[d + 3] = src[s + 3]; // alpha
        }
    }
    out
}

impl Render for RearviewMirror {
    fn render(&mut self, window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        // Take the newest camera frame and turn it into a GPUI image.
        let newest = self.shared.frame.lock().unwrap().take();
        if let Some(f) = newest {
            if let Some(buf) = image::RgbaImage::from_raw(f.width, f.height, f.bgra) {
                let new_image = Arc::new(RenderImage::new(vec![image::Frame::new(buf)]));
                if let Some(old) = self.image.replace(new_image) {
                    let _ = window.drop_image(old); // free the old picture
                }
            }
        }

        let content = if let (true, Some(image)) = (self.running, self.image.clone()) {
            img(image)
                .size_full()
                .object_fit(ObjectFit::Contain)
                .into_any_element()
        } else {
            let text = if self.running {
                self.shared.status.lock().unwrap().clone()
            } else {
                "Camera stopped".to_string()
            };
            div()
                .text_color(gpui::white())
                .child(text)
                .into_any_element()
        };

        div()
            .size_full()
            .bg(gpui::black())
            .flex()
            .items_center()
            .justify_center()
            .child(content)
    }
}

fn main() {
    gpui_platform::application().run(|cx: &mut App| {
        // macOS only: ask the user for camera permission.
        #[cfg(target_os = "macos")]
        nokhwa::nokhwa_initialize(|granted| {
            println!("camera permission granted: {granted}");
        });

        cx.bind_keys([KeyBinding::new("cmd-q", QuitApp, None)]);

        cx.set_menus(vec![
            Menu {
                name: "Rearview Mirror".into(),
                disabled: false,
                items: vec![
                    MenuItem::action("Always on Top", ToggleAlwaysOnTop),
                    MenuItem::separator(),
                    MenuItem::action("Quit Application", QuitApp),
                ],
            },
            Menu {
                name: "Camera".into(),
                disabled: false,
                items: vec![
                    MenuItem::action("Start Camera", StartCamera),
                    MenuItem::action("Stop Camera", StopCamera),
                ],
            },
        ]);

        let bounds = Bounds::centered(None, size(px(640.0), px(360.0)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |window, cx| {
                let view = cx.new(|_| RearviewMirror::new());

                window.on_window_should_close(cx, |_, _| true);
                cx.observe_release(&view, |mirror, cx| mirror.stop(cx))
                    .detach();

                let view_handle = view.clone();
                cx.on_action(move |_: &StartCamera, cx| {
                    view_handle.update(cx, |m, cx| m.start(cx));
                });

                let view_handle = view.clone();
                cx.on_action(move |_: &StopCamera, cx| {
                    view_handle.update(cx, |m, cx| {
                        m.stop(cx);
                        cx.notify();
                    });
                });

                let view_handle = view.clone();
                cx.on_action(move |_: &ToggleAlwaysOnTop, cx| {
                    view_handle.update(cx, |m, cx| {
                        m.always_on_top = !m.always_on_top;
                        // Apply platform top-most window flag here.
                        cx.notify();
                    });
                });

                let view_handle = view.clone();
                cx.on_action(move |_: &QuitApp, cx| {
                    view_handle.update(cx, |m, cx| m.stop(cx)); // turn the camera off first
                    cx.quit();
                });

                view
            },
        )
        .detach_and_log_err(cx);

        cx.activate(true);
    });
}