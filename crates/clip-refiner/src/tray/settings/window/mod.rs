//! 設定編集用 `WebView` ウィンドウ
//!
//! HTML/JS 組み立ては `assets`、`SettingsEvent` 処理は `events` に分離する

mod assets;
mod events;

use std::cell::RefCell;
use std::ffi::c_void;
use std::sync::Arc;

use anyhow::{Context, Result};
use tao::event_loop::{EventLoopProxy, EventLoopWindowTarget};
use tao::platform::windows::WindowExtWindows;
use tao::window::{Theme, Window, WindowBuilder, WindowId};
use windows::Win32::Foundation::{COLORREF, HWND};
use windows::Win32::Graphics::Dwm::{
    DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR, DWMWINDOWATTRIBUTE, DwmSetWindowAttribute,
};

use super::apply::{SettingsApplyFeedback, should_notify_apply_error_via_desktop};
use super::geometry::{
    apply_geometry_to_builder, apply_saved_position, load_settings_window_geometry,
    save_settings_window_geometry,
};
use super::ipc::{dispatch_settings_ipc, parse_settings_ipc_message};
use super::regex_preview::RegexPreviewResponse;
use super::snapshot::SettingsSnapshot;
use crate::consts;
use crate::tray::menu::create_window_icon;
use crate::tray::selector::{
    WebSelectorWindow, WebViewWindowOptions, json_parse_call_script, request_clip_thumbnails,
    settings_load_script,
};
use crate::tray::state::{AppEvent, AppState, ClipRef};
use crate::user_error::titles;
use assets::{
    CLOSE_FROM_OS_SCRIPT, FLUSH_PENDING_APPLY_SCRIPT, assemble_settings_html,
    log_unparsed_settings_ipc,
};

// ======================================================================
// 設定ウィンドウ
// ======================================================================
/// 設定編集用 `WebView` ウィンドウ
///
/// `WebView` は初回表示時に生成し、非表示時に破棄してアイドル RSS を抑える
pub struct SettingsWindow {
    /// イベント送信用プロキシ
    proxy: EventLoopProxy<AppEvent>,
    /// 共有アプリケーション状態
    state: Arc<AppState>,
    /// 遅延生成された `WebView` (非表示時は `None`)
    inner: RefCell<Option<WebSelectorWindow>>,
}

impl SettingsWindow {
    /// `WebView` 未生成の空シェルを生成する
    ///
    /// # Arguments
    /// * `proxy` - イベント送信用プロキシ
    /// * `state` - アプリケーションの共有状態
    ///
    /// # Returns
    /// * `Self` - 遅延生成用の空シェル
    pub fn new_shell(proxy: EventLoopProxy<AppEvent>, state: Arc<AppState>) -> Self {
        Self {
            proxy,
            state,
            inner: RefCell::new(None),
        }
    }

    /// `WebView` を構築する
    fn build_webview(
        window: Window,
        proxy: &EventLoopProxy<AppEvent>,
        state: &Arc<AppState>,
    ) -> Result<WebSelectorWindow> {
        let html = assemble_settings_html();
        let proxy_clone = proxy.clone();
        let state_clone = Arc::clone(state);
        WebSelectorWindow::build(
            window,
            &html,
            proxy,
            move |req| {
                let msg = req.body();
                if let Some(action) = parse_settings_ipc_message(msg) {
                    dispatch_settings_ipc(&proxy_clone, &state_clone, action);
                } else {
                    log_unparsed_settings_ipc(msg);
                }
            },
            WebViewWindowOptions::OPAQUE,
        )
    }

    /// 未生成なら `WebView` を生成する
    fn ensure_created(&self, event_loop: &EventLoopWindowTarget<AppEvent>) -> Result<()> {
        if self.inner.borrow().is_some() {
            return Ok(());
        }
        let window = build_hidden_settings_window(event_loop)?;
        let webview = Self::build_webview(window, &self.proxy, &self.state)?;
        *self.inner.borrow_mut() = Some(webview);
        Ok(())
    }

    /// 設定ウィンドウを表示し、スナップショットを読み込む
    ///
    /// 未生成なら `WebView` を遅延生成する
    ///
    /// # Arguments
    /// * `event_loop` - 遅延生成用のイベントループ
    /// * `snapshot_json` - 設定スナップショット JSON
    pub fn show(&self, event_loop: &EventLoopWindowTarget<AppEvent>, snapshot_json: &str) {
        if let Err(err) = self.ensure_created(event_loop) {
            crate::user_error::notify_webview_window_init_failure("設定", &err);
            return;
        }
        let inner = self.inner.borrow();
        let Some(inner) = inner.as_ref() else {
            return;
        };
        let script = settings_load_script(snapshot_json, false, false);
        inner.show_with_script(&script);
    }

    /// 前面へフォーカスを移す
    ///
    /// # Arguments
    /// * `self` - この `SettingsWindow`
    pub fn focus(&self) {
        if let Some(inner) = self.inner.borrow().as_ref() {
            inner.focus();
        }
    }

    /// JavaScript へスナップショットを渡す
    ///
    /// # Arguments
    /// * `snapshot_json` - 設定スナップショット JSON
    pub fn load_snapshot(&self, snapshot_json: &str) {
        self.load_snapshot_with_options(snapshot_json, false, false);
    }

    /// JavaScript へスナップショットを渡す (`force` 時は編集中でも UI を再描画する)
    ///
    /// # Arguments
    /// * `snapshot_json` - 設定スナップショット JSON
    /// * `force` - 編集中でも強制的に UI を再描画するか
    /// * `external_sync` - 外部同期由来の更新かどうか
    pub fn load_snapshot_with_options(
        &self,
        snapshot_json: &str,
        force: bool,
        external_sync: bool,
    ) {
        let inner = self.inner.borrow();
        let Some(inner) = inner.as_ref() else {
            return;
        };
        let script = settings_load_script(snapshot_json, force, external_sync);
        inner.evaluate_script(&script);
    }

    /// 登録クリップ一覧のみ JavaScript へ反映する
    pub(crate) fn update_clips(&self, clips_json: &str) {
        let inner = self.inner.borrow();
        let Some(inner) = inner.as_ref() else {
            return;
        };
        let script = json_parse_call_script("updateClips", clips_json);
        inner.evaluate_script(&script);
    }

    /// 登録クリップの編集ダイアログを開く
    ///
    /// ウィンドウ非表示時は何もしない
    ///
    /// # Arguments
    /// * `index` - 登録クリップのインデックス
    /// * `token` - 登録クリップの識別トークン (保存時の照合に使う)
    /// * `label` - 現在の表示ラベル
    /// * `text` - 現在の本文
    pub(crate) fn show_clip_editor(&self, index: usize, token: u64, label: &str, text: &str) {
        let inner = self.inner.borrow();
        let Some(inner) = inner.as_ref() else {
            return;
        };
        let payload = clip_editor_payload(index, token, label, text);
        inner.evaluate_script(&json_parse_call_script(
            "showClipEditor",
            &payload.to_string(),
        ));
    }

    /// 登録クリップの編集結果を JavaScript へ通知する
    ///
    /// ウィンドウ非表示時は何もしない
    ///
    /// # Arguments
    /// * `ok` - 成功した場合は `true`
    /// * `message` - 失敗時に表示する理由
    pub(crate) fn notify_clip_edit_result(&self, ok: bool, message: &str) {
        let inner = self.inner.borrow();
        let Some(inner) = inner.as_ref() else {
            return;
        };
        let payload = clip_edit_result_payload(ok, message);
        inner.evaluate_script(&json_parse_call_script(
            "onClipEditResult",
            &payload.to_string(),
        ));
    }

    /// お気に入りとショートカット一覧のみ JavaScript へ反映する
    pub(crate) fn update_favorites_and_shortcuts(&self, json: &str) {
        let inner = self.inner.borrow();
        let Some(inner) = inner.as_ref() else {
            return;
        };
        let script = json_parse_call_script("updateFavoritesAndShortcuts", json);
        inner.evaluate_script(&script);
    }

    /// debounce 中の設定変更を即時送信する
    ///
    /// # Arguments
    /// * `self` - この `SettingsWindow`
    pub fn flush_pending_apply(&self) {
        let inner = self.inner.borrow();
        let Some(inner) = inner.as_ref() else {
            return;
        };
        inner.evaluate_script(FLUSH_PENDING_APPLY_SCRIPT);
    }

    /// 設定適用結果を JavaScript へ通知する
    ///
    /// ウィンドウ非表示時は適用エラーのみデスクトップ通知へフォールバックする
    pub(crate) fn notify_apply_feedback(&self, feedback: &SettingsApplyFeedback) {
        if self.is_visible() {
            let Ok(json) = serde_json::to_string(feedback) else {
                return;
            };
            let script = json_parse_call_script("onApplyFeedback", &json);
            if let Some(inner) = self.inner.borrow().as_ref() {
                inner.evaluate_script(&script);
            }
            return;
        }

        if should_notify_apply_error_via_desktop(self.is_visible(), feedback) {
            crate::platform::show_notification(titles::SETTINGS, &feedback.message);
        }
    }

    /// 正規表現プレビュー結果を JavaScript へ通知する
    pub(crate) fn notify_regex_preview(&self, response: &RegexPreviewResponse) {
        if !self.is_visible() {
            return;
        }
        let Ok(json) = serde_json::to_string(response) else {
            return;
        };
        let script = json_parse_call_script("onRegexPreview", &json);
        if let Some(inner) = self.inner.borrow().as_ref() {
            inner.evaluate_script(&script);
        }
    }

    /// 設定ウィンドウを非表示にし、`WebView` を破棄する
    ///
    /// # Arguments
    /// * `self` - この `SettingsWindow`
    pub fn hide(&self) {
        self.flush_pending_apply();
        {
            let guard = self.inner.borrow();
            if let Some(inner) = guard.as_ref() {
                save_settings_window_geometry(inner.window());
            }
        }
        *self.inner.borrow_mut() = None;
    }

    /// プロセスの異常終了で使えなくなった `WebView` を破棄する (次の表示で作り直す)
    ///
    /// 応答しない `WebView` へ未送信の変更を求めず、ウィンドウの位置だけを保存する
    ///
    /// # Arguments
    /// * `window_id` - 異常終了を通知したウィンドウ ID
    ///
    /// # Returns
    /// * `Option<bool>` - 破棄した場合は破棄前に表示中だったか。別のウィンドウなら `None`
    pub(crate) fn dispose_failed_webview(&self, window_id: WindowId) -> Option<bool> {
        let was_visible = {
            let guard = self.inner.borrow();
            let inner = guard.as_ref().filter(|inner| inner.id() == window_id)?;
            save_settings_window_geometry(inner.window());
            inner.is_visible()
        };
        *self.inner.borrow_mut() = None;
        Some(was_visible)
    }

    /// OS の閉じる操作向けに JS の `closeWindow` を実行する
    ///
    /// デバウンス中パッチを IPC 経由で先に送ってから非表示にする
    pub(crate) fn request_close_from_os(&self) {
        let inner = self.inner.borrow();
        let Some(inner) = inner.as_ref() else {
            return;
        };
        inner.evaluate_script(CLOSE_FROM_OS_SCRIPT);
    }

    /// 設定ウィンドウが表示中かどうか
    ///
    /// # Arguments
    /// * `self` - この `SettingsWindow`
    ///
    /// # Returns
    /// * `bool` - 表示中なら `true`
    pub fn is_visible(&self) -> bool {
        self.inner
            .borrow()
            .as_ref()
            .is_some_and(WebSelectorWindow::is_visible)
    }

    /// ウィンドウ ID を返す
    ///
    /// # Arguments
    /// * `self` - この `SettingsWindow`
    ///
    /// # Returns
    /// * `Option<WindowId>` - 生成済みならウィンドウ ID、未生成なら `None`
    pub fn id(&self) -> Option<WindowId> {
        self.inner.borrow().as_ref().map(WebSelectorWindow::id)
    }
}

// ======================================================================
// JavaScript へ渡すペイロード
// ======================================================================
/// `showClipEditor` に渡す登録クリップ編集ダイアログの初期値
///
/// # Arguments
/// * `index` - 登録クリップのインデックス
/// * `token` - 登録クリップの識別トークン
/// * `label` - 現在の表示ラベル
/// * `text` - 現在の本文
///
/// # Returns
/// * `serde_json::Value` - JavaScript の `ClipEditorPayload` (`ui/ipc.ts`)
pub(super) fn clip_editor_payload(
    index: usize,
    token: u64,
    label: &str,
    text: &str,
) -> serde_json::Value {
    serde_json::json!({
        "index": index,
        "token": ClipRef::format_token(token),
        "label": label,
        "text": text,
    })
}

/// `onClipEditResult` に渡す登録クリップ編集の結果
///
/// # Arguments
/// * `ok` - 成功した場合は `true`
/// * `message` - 失敗時に表示する理由
///
/// # Returns
/// * `serde_json::Value` - JavaScript の `ClipEditResult` (`ui/ipc.ts`)
pub(super) fn clip_edit_result_payload(ok: bool, message: &str) -> serde_json::Value {
    serde_json::json!({ "ok": ok, "message": message })
}

// ======================================================================
// ウィンドウ生成
// ======================================================================
/// タイトルバーの背景色 (`base.css` の `--bg-color` #25252b)
const TITLE_BAR_BACKGROUND: COLORREF = COLORREF(0x002b_2525);
/// タイトルバーの文字色 (`base.css` の `--text-color` #f2f2f4)
const TITLE_BAR_TEXT: COLORREF = COLORREF(0x00f4_f2f2);
/// `COLORREF` のバイト数 (DWM 属性の値サイズ)
const COLORREF_SIZE: u32 = 4;

/// タイトルバーの色を UI の配色へ合わせる
///
/// 色指定は Windows 11 以降のみ有効。未対応 OS では失敗を無視し、
/// `Theme::Dark` による暗色タイトルバーに留まる
fn apply_title_bar_colors(window: &Window) {
    let hwnd = HWND(window.hwnd() as *mut c_void);
    for (attribute, color) in [
        (DWMWA_CAPTION_COLOR, TITLE_BAR_BACKGROUND),
        (DWMWA_TEXT_COLOR, TITLE_BAR_TEXT),
    ] {
        if let Err(err) = set_dwm_color(hwnd, attribute, color) {
            tracing::debug!("タイトルバーの色指定をスキップ: {err}");
            return;
        }
    }
}

/// DWM のウィンドウ属性へ色を設定する
fn set_dwm_color(
    hwnd: HWND,
    attribute: DWMWINDOWATTRIBUTE,
    color: COLORREF,
) -> windows::core::Result<()> {
    // SAFETY: `hwnd` は生存中の `Window` のハンドルで、`color` は呼び出し中有効な `COLORREF` を指す
    unsafe {
        DwmSetWindowAttribute(
            hwnd,
            attribute,
            std::ptr::from_ref(&color).cast::<c_void>(),
            COLORREF_SIZE,
        )
    }
}

/// 保存済みの幾何 (未保存なら画面中央) で配置した非表示の設定ウィンドウを生成する
fn build_hidden_settings_window(event_loop: &EventLoopWindowTarget<AppEvent>) -> Result<Window> {
    let geometry = load_settings_window_geometry();
    let builder = WindowBuilder::new()
        .with_title(format!("{} 設定", consts::APP_NAME))
        .with_theme(Some(Theme::Dark))
        .with_window_icon(Some(
            create_window_icon().context("ウィンドウアイコンの読み込みに失敗")?,
        ))
        .with_visible(false)
        .with_resizable(true)
        .with_min_inner_size(tao::dpi::LogicalSize::new(640.0, 480.0));
    let builder = apply_geometry_to_builder(builder, geometry);
    let window = crate::tray::e2e::configure_window(builder).build(event_loop)?;
    apply_title_bar_colors(&window);
    apply_saved_position(&window, geometry);
    Ok(window)
}

/// 設定ウィンドウの空シェルを初期化する (`WebView` は初回表示まで作らない)
///
/// # Arguments
/// * `proxy` - イベント送信用プロキシ
/// * `state` - アプリケーションの共有状態
///
/// # Returns
/// * `SettingsWindow` - 遅延生成用シェル
pub fn init_settings_window(
    proxy: &EventLoopProxy<AppEvent>,
    state: &Arc<AppState>,
) -> SettingsWindow {
    SettingsWindow::new_shell(proxy.clone(), Arc::clone(state))
}

/// 設定ウィンドウを開く (既に表示中なら前面へ)
pub(crate) fn open_settings_window(
    event_loop: &EventLoopWindowTarget<AppEvent>,
    state: &Arc<AppState>,
    settings: &SettingsWindow,
) {
    let snapshot = state.with_config(SettingsSnapshot::from_config);
    // 未作成のサムネイルは別スレッドで作り、完了後に一覧を更新する
    request_clip_thumbnails(state);
    if settings.is_visible() {
        settings.load_snapshot(&snapshot.to_json());
        settings.focus();
        crate::tray::e2e::signal_ready();
    } else {
        // E2E の準備完了はページの描画完了を受け取った時点で通知する
        settings.show(event_loop, &snapshot.to_json());
    }
}

// ======================================================================
// テスト
// ======================================================================
#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::SettingsWindow;
    use crate::tray::state::test_app_state;

    /// 空シェルは非表示でウィンドウ ID もなく、未生成時の操作が no-op となるようにすること
    #[test]
    fn empty_shell_lifecycle_is_safe() {
        let state = Arc::new(test_app_state());
        let settings = SettingsWindow::new_shell(state.proxy.clone(), Arc::clone(&state));

        assert!(!settings.is_visible());
        assert!(settings.id().is_none());
        settings.load_snapshot("{}");
        settings.focus();
        settings.flush_pending_apply();
        settings.request_close_from_os();
        settings.hide();
        assert!(!settings.is_visible());
        assert!(settings.id().is_none());
    }

    /// 未生成の設定ウィンドウは異常終了の通知を自分宛てとして扱わないこと
    #[test]
    fn dispose_failed_webview_ignores_empty_shell() {
        let state = Arc::new(test_app_state());
        let settings = SettingsWindow::new_shell(state.proxy.clone(), Arc::clone(&state));

        // SAFETY: テスト用の識別子として比較にのみ使う
        let window_id = unsafe { tao::window::WindowId::dummy() };
        assert_eq!(settings.dispose_failed_webview(window_id), None);
    }
}
