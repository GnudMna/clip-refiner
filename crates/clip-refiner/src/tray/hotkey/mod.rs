//! グローバルホットキーの解決・登録・イベント処理

mod convert;
#[cfg(any(test, feature = "test-helpers"))]
mod fake;
mod handler;
mod register;
mod resolve;
pub(crate) mod settings;

use std::sync::{Mutex, Once};

use global_hotkey::GlobalHotKeyEvent;
use tao::event_loop::EventLoopProxy;

use super::dispatch;
use super::state::{AppEvent, HotkeyEvent, LockExt};

#[cfg(any(test, feature = "test-helpers"))]
pub(crate) use fake::FakeRegistrar;
pub use handler::HotkeyEventContext;
pub use register::HotkeyHandler;
pub(crate) use register::{format_registration_failures, notify_registration_failures};

// ======================================================================
// イベントの転送先
// ======================================================================
/// ホットキーイベントの転送先 (転送を止めている間は `None`)
///
/// `GlobalHotKeyEvent::set_event_handler` はプロセスで 1 回しか設定できないため、
/// ハンドラは固定し、転送先だけを差し替える
static HOTKEY_EVENT_TARGET: Mutex<Option<EventLoopProxy<AppEvent>>> = Mutex::new(None);

/// ハンドラの設定を 1 回に限る
static INSTALL_HOTKEY_EVENT_HANDLER: Once = Once::new();

/// ホットキーイベントを現在の転送先へ送る (転送先が無ければ捨てる)
fn forward_hotkey_event(event: GlobalHotKeyEvent) {
    if let Some(proxy) = HOTKEY_EVENT_TARGET.lock_ignore_poison().as_ref() {
        dispatch::send_app_event(proxy, HotkeyEvent::Received(event).into());
    }
}

// ======================================================================
// 転送の停止制御
// ======================================================================
/// ホットキーイベントの転送を止めるガード
///
/// 破棄すると転送先を外し、以降のイベントを捨てる
pub(crate) struct HotkeyListenerStop {
    _private: (),
}

impl Drop for HotkeyListenerStop {
    fn drop(&mut self) {
        *HOTKEY_EVENT_TARGET.lock_ignore_poison() = None;
    }
}

impl HotkeyHandler {
    /// ホットキーイベントをメインのイベントループへ転送し始める
    ///
    /// イベントは `global-hotkey` のハンドラから直接 `proxy` へ送るため、受信用のスレッドや
    /// 定期的な起床を持たない
    ///
    /// # Arguments
    /// * `proxy` - UI スレッド (イベントループ) へイベントを送信するためのプロキシ
    ///
    /// # Returns
    /// * `HotkeyListenerStop` - 破棄すると転送を止めるガード
    pub fn start_event_listener(proxy: EventLoopProxy<AppEvent>) -> HotkeyListenerStop {
        *HOTKEY_EVENT_TARGET.lock_ignore_poison() = Some(proxy);
        INSTALL_HOTKEY_EVENT_HANDLER.call_once(|| {
            GlobalHotKeyEvent::set_event_handler(Some(forward_hotkey_event));
        });
        HotkeyListenerStop { _private: () }
    }
}

#[cfg(test)]
mod tests;
