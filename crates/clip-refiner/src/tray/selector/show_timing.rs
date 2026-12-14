//! `WebView` ウィンドウの表示時間の計測
//!
//! 表示要求からページの描画完了 (`SHOWN_IPC_MESSAGE` の受信) までの時間を debug ログへ出す。
//! E2E の準備完了通知もこの時点で出す

use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::tray::e2e;
use crate::tray::state::LockExt;

// ======================================================================
// 定数
// ======================================================================
/// ページが表示後の描画を終えたときに送る IPC メッセージ
///
/// `ui/shared/shown_ipc.ts` の `SHOWN_IPC_MESSAGE` と一致させる
pub(crate) const SHOWN_IPC_MESSAGE: &str = "__shown";

// ======================================================================
// 計測状態
// ======================================================================
/// 描画完了を待っている表示要求
#[derive(Clone, Copy)]
struct PendingShow {
    /// 計測の起点 (初回は `WebView` 構築の開始時刻)
    started: Instant,
    /// `WebView` の構築を含む初回表示か
    cold: bool,
}

/// 1 つの `WebView` ウィンドウの表示時間を計測する
pub(crate) struct ShowTiming {
    /// ログに出すウィンドウ名
    label: String,
    /// 描画完了を待っている表示要求 (無ければ `None`)
    pending: Mutex<Option<PendingShow>>,
}

impl ShowTiming {
    /// 計測状態を生成する
    ///
    /// # Arguments
    /// * `label` - ログに出すウィンドウ名
    ///
    /// # Returns
    /// * `Self` - 待機中の表示要求を持たない計測状態
    pub(crate) fn new(label: String) -> Self {
        Self {
            label,
            pending: Mutex::new(None),
        }
    }

    /// 表示要求を記録する (待機中の要求があれば置き換える)
    ///
    /// # Arguments
    /// * `started` - 計測の起点
    /// * `cold` - `WebView` の構築を含む初回表示か
    pub(crate) fn start(&self, started: Instant, cold: bool) {
        *self.pending.lock_ignore_poison() = Some(PendingShow { started, cold });
    }

    /// 待機中の表示要求を取り出し、経過時間を返す
    ///
    /// # Arguments
    /// * `now` - 描画完了を受け取った時刻
    ///
    /// # Returns
    /// * `Option<(Duration, bool)>` - 経過時間と初回表示か。待機中の要求が無ければ `None`
    fn finish(&self, now: Instant) -> Option<(Duration, bool)> {
        let pending = self.pending.lock_ignore_poison().take()?;
        Some((now.saturating_duration_since(pending.started), pending.cold))
    }

    /// 描画完了を受け取り、表示時間をログへ出して E2E の準備完了を通知する
    ///
    /// 表示要求を伴わない描画完了 (設定の再読み込みなど) は無視する
    pub(crate) fn report_shown(&self) {
        let Some((elapsed, cold)) = self.finish(Instant::now()) else {
            return;
        };
        crate::log_debug!(
            "WebView 表示時間: {} {} {} ms",
            self.label,
            if cold { "cold" } else { "warm" },
            elapsed.as_millis()
        );
        e2e::signal_ready();
    }
}

// ======================================================================
// テスト
// ======================================================================
#[cfg(test)]
mod tests {
    use super::*;

    /// 表示要求の起点からの経過時間と初回表示かを返すこと
    #[test]
    fn finish_returns_elapsed_since_start() {
        let timing = ShowTiming::new("test".into());
        let started = Instant::now();
        timing.start(started, true);

        let result = timing.finish(started + Duration::from_millis(250));
        assert_eq!(result, Some((Duration::from_millis(250), true)));
    }

    /// 1 回の表示要求に対して 1 回だけ経過時間を返すこと
    #[test]
    fn finish_consumes_pending_show() {
        let timing = ShowTiming::new("test".into());
        let started = Instant::now();
        timing.start(started, false);

        assert!(timing.finish(started).is_some());
        // 再読み込みなど表示要求を伴わない描画完了は無視する
        assert_eq!(timing.finish(started), None);
    }

    /// 全バンドルが同じ描画完了メッセージを送ること
    #[test]
    fn bundles_post_shown_message() {
        let quoted = format!("\"{SHOWN_IPC_MESSAGE}\"");
        for bundle in [
            include_str!("../../ui/selector/quick_selector.bundle.js"),
            include_str!("../../ui/selector/clip_selector.bundle.js"),
            include_str!("../../ui/settings/settings.bundle.js"),
        ] {
            assert!(bundle.contains(&quoted));
            assert!(bundle.contains("notifyShownAfterPaint()"));
        }
    }
}
