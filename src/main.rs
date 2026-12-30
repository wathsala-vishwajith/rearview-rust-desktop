use gpui::{
    actions, div, prelude::*, px, size, App, Bounds, Context, Menu, MenuItem,
    Render, Window, WindowBounds, WindowOptions,
};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::thread::{self, JoinHandle};

actions!(mirror, [StartCamera, StopCamera, ToggleAlwaysOnTop]);

struct RearviewMirror {
    running: bool,
    always_on_top: bool,
    stop_flag: Arc<AtomicBool>,
    capture_thread: Option<JoinHandle<()>>,
}

impl RearviewMirror {
    fn new() -> Self {
        Self {
            running: false,
            always_on_top: false,
            stop_flag: Arc::new(AtomicBool::new(false)),
            capture_thread: None,
        }
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        if self.running {
            return;
        }
        self.stop_flag.store(false, Ordering::SeqCst);
        let stop = self.stop_flag.clone();

        // Spawn webcam capture thread (nokhwa input-native, video only).
        // Decode + horizontal mirror -> push frame Arc<RenderImage> to UI handle.
        self.capture_thread = Some(thread::spawn(move || {
            while !stop.load(Ordering::SeqCst) {
                // Read frame, mirror horizontally, notify GPUI window to repaint.
                thread::sleep(std::time::Duration::from_millis(33));
            }
        }));

        self.running = true;
        cx.notify();
    }

    fn stop(&mut self) {
        if !self.running {
            return;
        }
        self.stop_flag.store(true, Ordering::SeqCst);
        if let Some(handle) = self.capture_thread.take() {
            let _ = handle.join();
        }
        self.running = false;
    }
}

impl Render for RearviewMirror {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        // Video-only surface: fills 100% of the resizable GPUI window.
        div()
            .size_full()
            .bg(gpui::black())
            .flex()
            .items_center()
            .justify_center()
            .child(
                // Replace with gpui::img(frame) once wired to your decoded RGBA frame buffer.
                div().text_color(gpui::white()).child(if self.running {
                    "Mirror active"
                } else {
                    "Camera stopped"
                }),
            )
    }
}

fn main() {
    gpui_platform::application().run(|cx: &mut App| {
        cx.set_menus(vec![Menu {
            name: "Rearview Mirror".into(),
            disabled: false,
            items: vec![
                MenuItem::action("Start Camera", StartCamera),
                MenuItem::action("Stop Camera", StopCamera),
                MenuItem::separator(),
                MenuItem::action("Always on Top", ToggleAlwaysOnTop),
            ],
        }]);

        let bounds = Bounds::centered(None, size(px(640.0), px(360.0)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |window, cx| {
                let view = cx.new(|_| RearviewMirror::new());

                window.on_window_should_close(cx, |_, _| true);
                cx.observe_release(&view, |mirror, _| mirror.stop());

                let view_handle = view.clone();
                cx.on_action(move |_: &StartCamera, cx| {
                    view_handle.update(cx, |m, cx| m.start(cx));
                });

                let view_handle = view.clone();
                cx.on_action(move |_: &StopCamera, cx| {
                    view_handle.update(cx, |m, cx| m.stop());
                });

                let view_handle = view.clone();
                cx.on_action(move |_: &ToggleAlwaysOnTop, cx| {
                    view_handle.update(cx, |m, cx| {
                        m.always_on_top = !m.always_on_top;
                        // Apply platform top-most window flag here.
                        cx.notify();
                    });
                });

                view
            },
        )
        .detach_and_log_err(cx); 
    });
}