use serde::{Deserialize, Serialize};

// ======================================================================
// セレクター WebView 保持方針
// ======================================================================
/// クイック / 登録クリップセレクターの `WebView` 保持方針
///
/// 既定は `DisposeAfterIdle` (再表示が続く間は保持し、使わなくなったらメモリを返す)
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SelectorWebviewRetention {
    /// 非表示後も `WebView` を保持する
    Keep,
    /// 非表示時に `WebView` を破棄する
    DisposeOnHide,
    /// 非表示から一定時間経過後に `WebView` を破棄する
    #[default]
    DisposeAfterIdle,
}

/// アイドル破棄までの既定分数を返す
///
/// # Returns
/// * `u64` - 既定のアイドル分数
pub fn default_selector_webview_idle_minutes() -> u64 {
    crate::consts::DEFAULT_SELECTOR_WEBVIEW_IDLE_MINUTES
}
