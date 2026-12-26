use clip_refiner_core::hotkey_binding::parse_hotkey_or_default_labeled;
use global_hotkey::hotkey::HotKey;

use super::convert::to_global_hotkey;
use crate::config::HotkeySettings;
use crate::consts;

// ======================================================================
// 解決済みホットキー
// ======================================================================
/// 設定から解決した固定ホットキー割り当て (`None` は無効)
pub(super) struct ResolvedHotkeys {
    pub quick_selector: Option<HotKey>,
    pub notification: Option<HotKey>,
    pub auto_refine: Option<HotKey>,
    pub quit: Option<HotKey>,
    pub undo: Option<HotKey>,
    pub clip_selector: Option<HotKey>,
    pub continuous_record: Option<HotKey>,
    pub continuous_record_undo: Option<HotKey>,
    pub continuous_record_paste: Option<HotKey>,
    pub ocr: Option<HotKey>,
}

impl ResolvedHotkeys {
    /// 設定から各ホットキーを解決する
    ///
    /// # Arguments
    /// * `hotkeys` - 設定ファイルから読み込んだホットキー割り当て
    ///
    /// # Returns
    /// * `Self` - 解決済み固定ホットキー割り当て
    pub fn from_settings(hotkeys: &HotkeySettings) -> Self {
        Self {
            quick_selector: resolve_hotkey(
                &hotkeys.quick_selector,
                consts::DEFAULT_HOTKEY_QUICK_SELECTOR,
                "quick_selector",
            ),
            notification: resolve_hotkey(
                &hotkeys.notification,
                consts::DEFAULT_HOTKEY_NOTIFICATION,
                "notification",
            ),
            auto_refine: resolve_hotkey(
                &hotkeys.auto_refine,
                consts::DEFAULT_HOTKEY_AUTO_REFINE,
                "auto_refine",
            ),
            quit: resolve_hotkey(&hotkeys.quit, consts::DEFAULT_HOTKEY_QUIT, "quit"),
            undo: resolve_hotkey(&hotkeys.undo, consts::DEFAULT_HOTKEY_UNDO, "undo"),
            clip_selector: resolve_hotkey(
                &hotkeys.clip_selector,
                consts::DEFAULT_HOTKEY_CLIP_SELECTOR,
                "clip_selector",
            ),
            continuous_record: resolve_hotkey(
                &hotkeys.continuous_record,
                consts::DEFAULT_HOTKEY_CONTINUOUS_RECORD,
                "continuous_record",
            ),
            continuous_record_undo: resolve_hotkey(
                &hotkeys.continuous_record_undo,
                consts::DEFAULT_HOTKEY_CONTINUOUS_RECORD_UNDO,
                "continuous_record_undo",
            ),
            continuous_record_paste: resolve_hotkey(
                &hotkeys.continuous_record_paste,
                consts::DEFAULT_HOTKEY_CONTINUOUS_RECORD_PASTE,
                "continuous_record_paste",
            ),
            ocr: resolve_hotkey(&hotkeys.ocr, consts::DEFAULT_HOTKEY_OCR, "ocr"),
        }
    }
}

/// 設定値を解析し、失敗時はデフォルトへフォールバックする。空文字は無効として `None` を返す
fn resolve_hotkey(binding: &str, default_binding: &str, label: &str) -> Option<HotKey> {
    if binding.trim().is_empty() {
        return None;
    }
    Some(to_global_hotkey(parse_hotkey_or_default_labeled(
        binding,
        default_binding,
        label,
    )))
}
