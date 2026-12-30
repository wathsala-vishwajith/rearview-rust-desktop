#![cfg(target_os = "macos")]

use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

use gpui::{App, NativeView, Window};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{class, msg_send};
use objc2_av_foundation::{
    AVCaptureDevice, AVCaptureDeviceDiscoverySession, AVCaptureDeviceInput,
    AVCaptureDevicePosition, AVCaptureDeviceTypeBuiltInWideAngleCamera,
    AVCaptureDeviceTypeExternal, AVCaptureSession, AVCaptureVideoPreviewLayer,
    AVLayerVideoGravityResizeAspectFill, AVMediaTypeVideo,
};
use objc2_foundation::{NSArray, NSPoint, NSRect, NSSize};

/// Owns the native preview layer and its `NativeView` handle.
pub struct MacosCameraPreview {
    session: Retained<AVCaptureSession>,
    _preview_layer: Retained<AVCaptureVideoPreviewLayer>,
    native_view: NativeView,
    stop: Arc<AtomicBool>,
}

impl MacosCameraPreview {
    /// Creates the session, configures the camera input, builds the preview layer,
    /// and embeds it into the GPUI window.
    ///
    /// Must be called on the main thread.
    pub fn new(window: &mut Window, cx: &mut App) -> Result<Self, String> {
        let session = unsafe { AVCaptureSession::new() };

        // 1. Discover a video capture device (prefer built-in wide angle, fall back to external).
        let device = discover_camera().ok_or_else(|| "no camera device found".to_string())?;

        // 2. Create the device input.
        let input = unsafe {
            AVCaptureDeviceInput::deviceInputWithDevice_error(&device)
        }
        .map_err(|e| format!("failed to create camera input: {e:?}"))?;

        if !unsafe { session.canAddInput(&input) } {
            return Err("session cannot add camera input".into());
        }
        unsafe {
            session.addInput(&input);
        }

        // 3. Create the preview layer bound to the session.
        let preview_layer = unsafe {
            AVCaptureVideoPreviewLayer::layerWithSession(&session)
        };
        // Aspect-fill is the native equivalent of ObjectFit::Cover.
        if let Some(gravity) = unsafe { AVLayerVideoGravityResizeAspectFill } {
            unsafe {
                preview_layer.setVideoGravity(gravity);
            }
        }

        // 4. Create a plain NSView that will host the layer.
        //    The layer fills the view's bounds and resizes with it.
        let ns_view: Retained<AnyObject> = unsafe {
            let view: *mut AnyObject = msg_send![class!(NSView), alloc];
            let view: *mut AnyObject = msg_send![view, initWithFrame: NSRect::new(
                NSPoint::new(0.0, 0.0),
                NSSize::new(640.0, 480.0),
            )];
            let view = Retained::from_raw(view).unwrap();
            let _: () = msg_send![&*view, setWantsLayer: true];
            let _: () = msg_send![&*view, setLayer: &*preview_layer];
            // Auto-resize mask: width and height sizable.
            let mask: usize = 0x02 | 0x10; // NSViewWidthSizable | NSViewHeightSizable
            let _: () = msg_send![&*view, setAutoresizingMask: mask];
            view
        };

        // 5. Embed the NSView into the GPUI window via NativeView.
        let native_view = unsafe {
            NativeView::new(
                NonNull::from(&*ns_view).cast::<c_void>(),
                window,
                cx,
            )
        }
        .map_err(|e| format!("failed to embed native view: {e:?}"))?;

        let stop = Arc::new(AtomicBool::new(false));

        // 6. Start the session on a background thread (startRunning is blocking;
        //    AVCaptureSession is thread-safe for startRunning/stopRunning).
        struct SendSession(Retained<AVCaptureSession>);
        unsafe impl Send for SendSession {}

        let session_clone = SendSession(session.clone());
        let stop_clone = stop.clone();
        std::thread::spawn(move || {
            let session_clone = session_clone;
            if !stop_clone.load(Ordering::Relaxed) {
                unsafe {
                    session_clone.0.startRunning();
                }
            }
        });

        Ok(Self {
            session,
            _preview_layer: preview_layer,
            native_view,
            stop,
        })
    }

    /// Returns a handle to the embedded `NativeView` for rendering in GPUI.
    pub fn native_view(&self) -> NativeView {
        self.native_view.clone()
    }

    /// Stops the capture session. Call this from your app's quit handler.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
        unsafe {
            self.session.stopRunning();
        }
    }
}

impl Drop for MacosCameraPreview {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Sets whether the main application window floats above normal windows.
pub fn set_always_on_top(always_on_top: bool) {
    const NS_NORMAL_WINDOW_LEVEL: isize = 0;
    const NS_FLOATING_WINDOW_LEVEL: isize = 3;

    let level = if always_on_top {
        NS_FLOATING_WINDOW_LEVEL
    } else {
        NS_NORMAL_WINDOW_LEVEL
    };

    unsafe {
        let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
        let mut window: *mut AnyObject = msg_send![app, mainWindow];
        if window.is_null() {
            window = msg_send![app, keyWindow];
        }
        if !window.is_null() {
            let _: () = msg_send![window, setLevel: level];
        }
    }
}

/// Returns the first available video capture device.
fn discover_camera() -> Option<Retained<AVCaptureDevice>> {
    let device_types = unsafe {
        [
            AVCaptureDeviceTypeBuiltInWideAngleCamera,
            AVCaptureDeviceTypeExternal,
        ]
    };

    let media_type = unsafe { AVMediaTypeVideo };

    let discovery = unsafe {
        AVCaptureDeviceDiscoverySession::discoverySessionWithDeviceTypes_mediaType_position(
            &NSArray::from_slice(&device_types),
            media_type,
            AVCaptureDevicePosition::Unspecified,
        )
    };

    unsafe { discovery.devices().firstObject() }
}