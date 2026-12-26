//! セレクター系 `WebView` UI

mod clip;
mod lazy;
mod preview_worker;
mod quick;
mod retention;
mod show_timing;
mod ui;
mod view_model;
mod webview_policy;
mod webview_script;
mod window;

pub use clip::ClipSelectorWindow;
#[cfg(test)]
pub(crate) use clip::clip_selector_image_preview_script;
#[cfg(test)]
pub(crate) use clip::{clip_selector_focus_script, clip_selector_refresh_script};
pub(crate) use preview_worker::{request_clip_thumbnails, request_hover_preview};
pub use quick::QuickSelectorWindow;
#[cfg(test)]
pub(crate) use quick::{quick_selector_focus_script, quick_selector_refresh_script};
pub(crate) use retention::{apply_idle_control_flow, hide_with_retention, sync_selector_retention};
pub use ui::SelectorUi;
pub(crate) use view_model::{
    cached_clip_hover_preview, clip_hover_text, clip_selector_json, clip_selector_value,
    quick_selector_current_mode, quick_selector_json, quick_selector_value,
};
#[cfg(test)]
pub(crate) use webview_policy::assert_inline_scripts_allowed_by_csp;
pub(crate) use webview_policy::{apply_webview_csp, inline_script_block};
pub(crate) use webview_script::{json_parse_call_script, settings_load_script};
pub(crate) use window::{
    WebSelectorWindow, WebViewWindowOptions, WindowVerticalAlign, position_window_on_monitor,
};
