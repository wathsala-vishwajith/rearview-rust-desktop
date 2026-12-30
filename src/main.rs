mod fallback;
mod macos;
#[cfg(not(target_os = "macos"))]
mod shared;

#[cfg(not(target_os = "macos"))]
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

#[cfg(not(target_os = "macos"))]
use gpui::{img, ObjectFit, RenderImage, Task};
use gpui::{
    actions, div, point, prelude::*, px, size, App, Bounds, Context, Global, KeyBinding, Menu,
    MenuItem, Render, SystemMenuType, TitlebarOptions, Window, WindowBounds, WindowOptions,
};

actions!(mirror, [QuitApp, ToggleAlwaysOnTop]);

struct AppState {
    always_on_top: bool,
}

impl Global for AppState {}

fn set_app_menus(cx: &mut App) {
    let always_on_top = cx.global::<AppState>().always_on_top;
    cx.set_menus([
        Menu::new("Rearview").items([
            MenuItem::os_submenu("Services", SystemMenuType::Services),
            MenuItem::separator(),
            MenuItem::action("Quit Rearview", QuitApp),
        ]),
        Menu::new("Window").items([
            MenuItem::action("Always on Top", ToggleAlwaysOnTop).checked(always_on_top),
        ]),
    ]);
}

// ---------------------------------------------------------------------------
// GPUI view for the fallback path (Windows / Linux)
// ---------------------------------------------------------------------------
#[cfg(not(target_os = "macos"))]
struct CameraView {
    frame: Option<Arc<RenderImage>>,
    _task: Task<()>,
    _camera_thread: Option<std::thread::JoinHandle<()>>,
}

#[cfg(not(target_os = "macos"))]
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

// ---------------------------------------------------------------------------
// GPUI view for the macOS native path
// ---------------------------------------------------------------------------
#[cfg(target_os = "macos")]
struct MacosCameraView {
    preview: Option<macos::MacosCameraPreview>,
}

#[cfg(target_os = "macos")]
impl Render for MacosCameraView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(preview) = &self.preview {
            div()
                .w_full()
                .h_full()
                .child(preview.native_view())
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
                .child("Camera unavailable")
                .into_any_element()
        }
    }
}

fn main() {
    gpui_platform::application().run(|cx: &mut App| {
        cx.set_global(AppState {
            always_on_top: false,
        });
        cx.on_action(|_: &QuitApp, cx| {
            cx.quit();
        });
        cx.on_action(|_: &ToggleAlwaysOnTop, cx| {
            let always_on_top = {
                let state = cx.global_mut::<AppState>();
                state.always_on_top = !state.always_on_top;
                state.always_on_top
            };
            set_app_menus(cx);
            #[cfg(target_os = "macos")]
            macos::set_always_on_top(always_on_top);
            #[cfg(not(target_os = "macos"))]
            let _ = always_on_top;
        });
        cx.bind_keys([KeyBinding::new("cmd-q", QuitApp, None)]);
        set_app_menus(cx);
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();

        let bounds = Bounds::new(point(px(0.), px(0.)), size(px(1280.), px(720.)));
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some("Rearview".into()),
                ..Default::default()
            }),
            ..Default::default()
        };

        #[cfg(target_os = "macos")]
        {
            cx.open_window(options, |window, cx| {
                let preview = macos::MacosCameraPreview::new(window, cx)
                    .map_err(|e| eprintln!("[macos] failed to start camera preview: {e}"))
                    .ok();
                cx.new(|_cx| MacosCameraView { preview })
            })
            .detach_and_log_err(cx);
        }

        #[cfg(not(target_os = "macos"))]
        {
            // Bounded channel: capacity 1 keeps at most one frame in flight.
            let (frame_tx, frame_rx) = flume::bounded::<Arc<RenderImage>>(1);

            let stop = Arc::new(AtomicBool::new(false));
            let stop_for_thread = stop.clone();
            let stop_for_quit = stop.clone();

            let camera_thread = fallback::spawn_camera_thread(frame_tx, stop_for_thread);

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

            cx.open_window(options, |_window, _cx| view)
                .detach_and_log_err(cx);

            cx.on_app_quit(move |_| {
                let stop = stop_for_quit.clone();
                async move {
                    stop.store(true, Ordering::Relaxed);
                }
            })
            .detach();
        }

        cx.activate(true);
    });
}