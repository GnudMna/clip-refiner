use std::sync::Arc;
use std::time::Instant;

use tao::event::WindowEvent;
use tao::event_loop::ControlFlow;
use tray_icon::menu::MenuEvent;

use super::features::{
    handle_app_control, handle_clips_event, handle_continuous_record_event, handle_favorites_event,
    handle_history_event, handle_refine_mode_event, handle_regex_preset_event,
};
use super::menu::TrayMenu;
use super::selector::{
    ClipSelectorWindow, QuickSelectorWindow, hide_with_retention as apply_selector_hide_retention,
};
use super::state::AppState;
use super::worker::ClipboardWorkerHandle;
use crate::config::SelectorWebviewRetention;

mod config_reload;
mod context;
mod loop_event;
mod ocr;
mod user_event;

#[cfg(test)]
pub(crate) use super::features::update_refine;
pub(crate) use super::features::{
    STALE_CLIP_MESSAGE, StaleClip, apply_refine_once, copy_registered_clip, delete_registered_clip,
    move_favorite_mode, move_registered_clip, refresh_clips_views, registered_clip_for_edit,
    request_registered_clip_image_preview, reset_registered_clip_counter, select_auto_refine_mode,
    set_auto_refine_enabled, set_continuous_record_enabled, set_history_enabled, set_refine_mode,
    set_registered_clip_template, show_registered_clip_full_text,
    show_registered_clip_image_preview, toggle_continuous_record, toggle_favorite_mode,
    undo_last_continuous_record, update_monitor_mode, update_registered_clip,
};
pub(crate) use config_reload::reload_config_with_notification;
pub(crate) use context::AppEventContext;
pub(crate) use loop_event::handle_loop_event;
pub(crate) use ocr::dispatch_ocr_result;

// ======================================================================
// テスト
// ======================================================================
#[cfg(test)]
mod menu_event_tests;

/// セレクター (クイック / 登録クリップ) のフォーカス喪失時に非表示へ遷移すべきか判定する
///
/// 表示直後のフォーカスロスト (Windows の Alt キーイベント等) は無視する
pub(crate) fn should_hide_selector_on_focus_loss(elapsed_ms: u128) -> bool {
    elapsed_ms > 200
}

/// フォーカス喪失で自動非表示する UI ウィンドウ
pub(crate) trait FocusDismissibleSelector {
    /// 保持方針に従ってウィンドウを非表示にする
    fn hide_with_retention(&self, retention: SelectorWebviewRetention);
    /// ウィンドウが表示中かどうか
    fn is_visible(&self) -> bool;
}

impl FocusDismissibleSelector for QuickSelectorWindow {
    fn hide_with_retention(&self, retention: SelectorWebviewRetention) {
        apply_selector_hide_retention(self, retention);
    }

    fn is_visible(&self) -> bool {
        QuickSelectorWindow::is_visible(self)
    }
}

impl FocusDismissibleSelector for ClipSelectorWindow {
    fn hide_with_retention(&self, retention: SelectorWebviewRetention) {
        apply_selector_hide_retention(self, retention);
    }

    fn is_visible(&self) -> bool {
        ClipSelectorWindow::is_visible(self)
    }
}

// ======================================================================
// メニューイベント処理
// ======================================================================
/// システムトレイアイコンのメニューから受信したイベントを処理する
///
/// クリックされたメニュー項目の ID に基づいて、アプリケーション設定の変更、
/// 履歴操作、変換モードの切り替え、またはプログラムの終了などを実行する
///
/// # Arguments
/// * `event` - 受信したメニューイベント
/// * `menu` - トレイメニュー構造体
/// * `state` - アプリケーションの共有状態
/// * `clipboard_worker` - クリップボード・ワーカー
/// * `quick_selector` - クイックセレクター (お気に入り・変換モード操作時の表示更新用、無い場合は `None`)
/// * `control_flow` - イベントループの制御フロー (終了選択時に `Exit` にする)
pub fn handle_menu_event(
    event: &MenuEvent,
    menu: &TrayMenu,
    state: &Arc<AppState>,
    clipboard_worker: &ClipboardWorkerHandle,
    quick_selector: Option<&QuickSelectorWindow>,
    control_flow: &mut ControlFlow,
) {
    if handle_app_control(&event.id, menu, state, control_flow) {
        return;
    }
    if handle_history_event(&event.id, menu, state, clipboard_worker) {
        return;
    }
    if handle_continuous_record_event(&event.id, menu, state, clipboard_worker) {
        return;
    }
    if handle_clips_event(&event.id, menu, state, clipboard_worker) {
        return;
    }
    if handle_favorites_event(&event.id, menu, state, quick_selector) {
        return;
    }
    if handle_refine_mode_event(&event.id, menu, state, clipboard_worker, quick_selector) {
        return;
    }
    handle_regex_preset_event(&event.id, menu, state);
}

/// UIウィンドウ (クイックセレクター / 登録クリップセレクター) に関連するイベントを処理する
///
/// 主にフォーカス喪失時の自動非表示処理などを行う
///
/// # Arguments
/// * `event` - 受信したウィンドウイベント
/// * `selector` - セレクターウィンドウのインスタンス
/// * `last_selector_show` - セレクターが最後に表示された時刻
/// * `state` - アプリケーションの共有状態 (保持方針の参照用)
pub fn handle_window_event<S: FocusDismissibleSelector>(
    event: &WindowEvent,
    selector: &S,
    last_selector_show: &Instant,
    state: &AppState,
) {
    // E2E 中は Playwright 操作でフォーカスが外れるため自動非表示しない
    if crate::tray::e2e::is_active() {
        return;
    }
    if let WindowEvent::Focused(focused) = event
        && !focused
        && selector.is_visible()
        && should_hide_selector_on_focus_loss(last_selector_show.elapsed().as_millis())
    {
        let retention = state.with_config(|c| c.selector_webview_retention);
        selector.hide_with_retention(retention);
    }
}
