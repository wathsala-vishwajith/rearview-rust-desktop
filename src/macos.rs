#![cfg(target_os = "macos")]

use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

use gpui::{App, Context, NativeView, Window};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{class, msg_send};
use objc2_av_foundation::{
    AVCaptureDevice, AVCaptureDeviceDiscoverySession, AVCaptureDeviceInput, AVCaptureDevicePosition,
    AVCaptureDeviceType, AVCaptureSession, AVCaptureVideoPreviewLayer, AVMediaType,
};
use objc2_foundation::NSArray;

/// Owns the native preview layer and its `NativeView` handle.
pub struct MacosCameraPreview {
    session: Retained<AVCaptureSession>,
    preview_layer: Retained<AVCaptureVideoPreviewLayer>,
    native_view: NativeView,
    stop: Arc<AtomicBool>,
}

impl MacosCameraPreview {
    /// Creates the session, configures the camera input, builds the preview layer,
    /// and embeds it into the GPUI window.
    ///
    /// Must be called on the main thread.
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Result<Self, String> {
        let session = unsafe { AVCaptureSession::new() };

        // 1. Discover a video capture device (prefer built-in wide angle, fall back to external).
        let device = discover_camera().ok_or_else(|| "no camera device found".to_string())?;

        // 2. Create the device input.
        let input = unsafe {
            AVCaptureDeviceInput::deviceInputWithDevice_error(&device)
        }
        .map_err(|e| format!("failed to create camera input: {e:?}"))?;

        if !session.canAddInput(&input) {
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
        unsafe {
            let _: () = msg_send![&*preview_layer, setVideoGravity: &*ns_string(c"resizeAspectFill")];
        }

        // 4. Create a plain NSView that will host the layer.
        //    The layer fills the view's bounds and resizes with it.
        let ns_view: Retained<AnyObject> = unsafe {
            let view: *mut AnyObject = msg_send![class!(NSView), alloc];
            let view: *mut AnyObject = msg_send![view, initWithFrame: CGRect::new(
                CGPoint::new(0.0, 0.0),
                CGSize::new(640.0, 480.0),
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

        // 6. Start the session on a background queue (startRunning is blocking).
        let session_clone = session.clone();
        let stop_clone = stop.clone();
        std::thread::spawn(move || {
            if !stop_clone.load(Ordering::Relaxed) {
                unsafe {
                    session_clone.startRunning();
                }
            }
        });

        Ok(Self {
            session,
            preview_layer,
            native_view,
            stop,
        })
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

/// Returns the first available video capture device.
fn discover_camera() -> Option<Retained<AVCaptureDevice>> {
    let device_types = [
        AVCaptureDeviceType::BuiltInWideAngleCamera,
        AVCaptureDeviceType::External,
    ];

    let media_type = unsafe { AVMediaType::Video };

    let discovery = unsafe {
        AVCaptureDeviceDiscoverySession::discoverySessionWithDeviceTypes_mediaType_position(
            &NSArray::from_slice(&device_types),
            Some(media_type),
            AVCaptureDevicePosition::Unspecified,
        )
    };

    discovery.devices().firstObject().cloned()
}