use tauri::webview::{NewWindowFeatures, NewWindowResponse};
use tauri::{AppHandle, Runtime, WebviewUrl, WebviewWindowBuilder};
use tauri_plugin_opener::OpenerExt;
use url::Url;

#[cfg(target_os = "ios")]
use objc2::{
    runtime::{AnyClass, AnyObject, Imp, Sel},
    AnyThread, MainThreadOnly,
};
#[cfg(target_os = "ios")]
use objc2_foundation::ns_string;
#[cfg(target_os = "ios")]
use objc2_ui_kit::{UIColor, UIImage, UIImageView, UIView};

mod session;

const MAIN: &str = "main";

pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_deep_link::init())
        .plugin(tauri_plugin_auth_session::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_huddle::init())
        .plugin(tauri_plugin_push::init())
        .invoke_handler(tauri::generate_handler![
            session::load_session,
            session::save_session,
            session::forget_session
        ])
        .setup(|app| {
            session::use_device_store()?;
            let handle = app.handle();
            #[cfg_attr(target_os = "android", allow(unused_variables))]
            let window = WebviewWindowBuilder::new(app, MAIN, WebviewUrl::default())
                .on_navigation(stay_in_app(handle))
                .on_new_window(open_outside(handle))
                .build()?;
            #[cfg(target_os = "ios")]
            window.with_webview(|webview| {
                fill_screen_above_keyboard(webview.inner());
                hide_form_accessory_bar();
            })?;
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("the app could not start");
}

#[cfg(target_os = "ios")]
fn fill_screen_above_keyboard(webview: *mut std::ffi::c_void) {
    let view = unsafe { &*webview.cast::<UIView>() };
    let Some(parent) = view.superview() else {
        return;
    };
    show_launch_screen_behind(view, &parent);
    let safe = parent.safeAreaLayoutGuide();
    let keyboard = parent.keyboardLayoutGuide();
    keyboard.setUsesBottomSafeArea(false);
    view.setTranslatesAutoresizingMaskIntoConstraints(false);
    for constraint in [
        view.topAnchor()
            .constraintEqualToAnchor(&parent.topAnchor()),
        view.bottomAnchor()
            .constraintEqualToAnchor(&keyboard.topAnchor()),
        view.leadingAnchor()
            .constraintEqualToAnchor(&safe.leadingAnchor()),
        view.trailingAnchor()
            .constraintEqualToAnchor(&safe.trailingAnchor()),
    ] {
        constraint.setActive(true);
    }
}

#[cfg(target_os = "ios")]
fn show_launch_screen_behind(webview: &UIView, parent: &UIView) {
    parent.setBackgroundColor(UIColor::colorNamed(ns_string!("LaunchBackground")).as_deref());
    webview.setOpaque(false);
    webview.setBackgroundColor(Some(&UIColor::clearColor()));
    let Some(image) = UIImage::imageNamed(ns_string!("LaunchLogo")) else {
        return;
    };
    let logo = UIImageView::initWithImage(webview.mtm().alloc(), Some(&image));
    logo.setTranslatesAutoresizingMaskIntoConstraints(false);
    parent.insertSubview_belowSubview(&logo, webview);
    logo.centerXAnchor()
        .constraintEqualToAnchor(&parent.centerXAnchor())
        .setActive(true);
    logo.centerYAnchor()
        .constraintEqualToAnchor(&parent.centerYAnchor())
        .setActive(true);
}

#[cfg(target_os = "ios")]
fn hide_form_accessory_bar() {
    type AccessoryView = extern "C-unwind" fn(*mut AnyObject, Sel) -> *mut AnyObject;
    extern "C-unwind" fn no_accessory_view(_: *mut AnyObject, _: Sel) -> *mut AnyObject {
        std::ptr::null_mut()
    }
    let Some(content_view) = AnyClass::get(c"WKContentView") else {
        return;
    };
    unsafe {
        objc2::ffi::class_replaceMethod(
            std::ptr::from_ref(content_view).cast_mut(),
            objc2::sel!(inputAccessoryView),
            std::mem::transmute::<AccessoryView, Imp>(no_accessory_view),
            c"@@:".as_ptr(),
        );
    }
}

fn in_app(target: &Url) -> bool {
    matches!(target.scheme(), "tauri" | "about" | "blob" | "data")
        || target.host_str() == Some("tauri.localhost")
}

fn open_externally<R: Runtime>(app: &AppHandle<R>, target: &Url) {
    if matches!(target.scheme(), "https" | "http" | "mailto" | "tel") {
        let _ = app.opener().open_url(target.as_str(), None::<&str>);
    }
}

fn stay_in_app<R: Runtime>(app: &AppHandle<R>) -> impl Fn(&Url) -> bool + Send + 'static {
    let app = app.clone();
    move |target| {
        if in_app(target) {
            return true;
        }
        open_externally(&app, target);
        false
    }
}

fn open_outside<R: Runtime>(
    app: &AppHandle<R>,
) -> impl Fn(Url, NewWindowFeatures) -> NewWindowResponse<R> + Send + 'static {
    let app = app.clone();
    move |target, _| {
        open_externally(&app, &target);
        NewWindowResponse::Deny
    }
}
