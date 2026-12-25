use std::sync::Arc;

use super::decision::{should_process_clipboard, should_record_continuous_clipboard};
use super::guard::ObservedClipboard;
use crate::refiner::{
    ClipboardIoError, ClipboardProcessError, ClipboardProcessOutcome, HtmlClipboard,
    ImageClipboard, RefineContext, RefineMode, TextClipboard, process_clipboard_pipeline_io,
};
use crate::security::is_within_clipboard_limit;
use crate::tray::notify;
use crate::tray::state::{AppState, MonitorSnapshot};
use crate::user_error::{UserNotification, continuous_record_text_too_large};

// ======================================================================
// 定数
// ======================================================================
/// リスナ未使用時にシーケンストークンを peek する間隔 (ミリ秒)
pub(crate) const EVENT_POLL_MS: u64 = 100;

/// クリップボード観測の結果
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ClipboardObserveResult {
    /// クリップボード本文を読み取れず、変更トークンを進めない
    ReadFailed,
    /// 観測のみ (連続記録・スキップ・変更なし)
    Observed,
    /// 加工によりクリップボードを書き換えた
    ///
    /// 値は書き戻し直後の変更トークン。取得できない環境では `None`
    ClipboardWritten(Option<u64>),
}

/// クリップボード変更を検知した経路
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ClipboardTrigger {
    /// イベント監視で変更を検知した。同一内容の再コピーも加工する
    Event,
    /// ポーリングで変更トークンの更新を確認した
    PollingChanged,
    /// ポーリングで変更トークンを取得できず、変更の有無を確認できない
    PollingUnconfirmed,
}

// ======================================================================
// クリップボード更新処理
// ======================================================================
/// 監視世代の再同期後に取りこぼした連続記録を回復する
///
/// 世代更新とコピーが同じタイミングで重なった場合、トークンだけ進んで
/// キューへ積まれないことがあるため、未観測の新規コピーのみ積む
/// 前回の再同期で連続記録が無効だった場合は、有効化前のコピーのため積まない
///
/// # Arguments
/// * `state` - アプリケーションの共有状態
/// * `text` - 再同期時に読み取ったクリップボード本文
/// * `token_changed` - 前回トークンから変化した場合は `true`
/// * `already_seen` - 再同期前に既に観測済みの本文だった場合は `true`
/// * `was_recording` - 前回の再同期の時点で連続記録が有効だった場合は `true` (初回同期は `false`)
pub(crate) fn recover_continuous_record_on_reset(
    state: &Arc<AppState>,
    text: &str,
    token_changed: bool,
    already_seen: bool,
    was_recording: bool,
) {
    if !was_recording
        || !token_changed
        || already_seen
        || !state.with_config(|c| c.continuous_record_enabled)
    {
        return;
    }

    if !is_within_clipboard_limit(text) {
        state.clipboard_session().record_clipboard_observed(text);
        return;
    }

    let should_record = state
        .clipboard_session()
        .with_processed_state(|ps| should_record_continuous_clipboard(ps, text));
    if !should_record {
        return;
    }

    state.clipboard_session().record_clipboard_observed(text);
    state.enqueue_continuous_record(text);
}

/// クリップボードの内容更新を検知し、必要に応じて加工処理を行う
///
/// 内容に変更があった場合、現在の変換モードを適用し、結果をクリップボードに書き戻す
/// 通知の表示や履歴への追加もここで行われる
///
/// # Arguments
/// * `clipboard` - クリップボード操作用のインスタンス
/// * `state` - アプリケーションの共有状態
/// * `snap` - ループ先頭で取得済みの設定スナップショット
/// * `trigger` - 変更を検知した経路
/// * `ctx` - 加工コンテキスト (正規表現コンパイルキャッシュを保持)
///
/// # Returns
/// * `ClipboardObserveResult` - 観測結果。`ReadFailed` のとき呼び出し元は変更トークンを進めない
pub(crate) fn handle_clipboard_update<C: TextClipboard + ImageClipboard + HtmlClipboard>(
    clipboard: &mut C,
    state: &Arc<AppState>,
    snap: &MonitorSnapshot,
    trigger: ClipboardTrigger,
    ctx: &RefineContext,
) -> ClipboardObserveResult {
    if !snap.auto_processing_enabled() {
        return ClipboardObserveResult::Observed;
    }

    // 除外判定から書き戻しまでの間に別のコピーが入ったかを後で照合するため、先に控える
    let token = clipboard.change_token();

    // パスワードマネージャー等の除外指定付きコピーは本文を読まずに観測済みとする
    if clipboard.is_excluded_from_monitoring() {
        crate::log_debug!("監視除外が指定されたクリップボード内容のため加工をスキップ");
        return ClipboardObserveResult::Observed;
    }

    let text = match clipboard.get_text() {
        Ok(text) => text,
        // テキストが無い (画像・ファイル・空) 場合は読み取り失敗ではなく観測済みとして扱う
        Err(ClipboardIoError::TextUnavailable) => String::new(),
        Err(_) if snap.produces_image() => String::new(),
        Err(_) => return ClipboardObserveResult::ReadFailed,
    };

    // 除外判定の後に別のコピーが入った場合、読んだ本文は判定対象と異なるため扱わない
    // 加工結果が変更なしだと書き戻し前の照合を通らないため、ここで確認する
    if token.is_some() && clipboard.change_token() != token {
        crate::log_debug!("読み取り中にクリップボードが更新されたため加工をスキップ");
        return ClipboardObserveResult::Observed;
    }

    if text.is_empty() {
        // 登録クリップのコピーや手動加工など、自身が書き込んだ画像は加工しない
        if state.clipboard_session().is_image_set(token) {
            return ClipboardObserveResult::Observed;
        }
        // テキストの無い画像は本文で重複を判定できないため、変更を確認できた場合のみ加工する
        if !snap.produces_image() || trigger == ClipboardTrigger::PollingUnconfirmed {
            return ClipboardObserveResult::Observed;
        }
    } else {
        let event_driven = trigger == ClipboardTrigger::Event;
        let should_process = state
            .clipboard_session()
            .with_processed_state(|ps| should_process_clipboard(ps, &text, event_driven));

        if !should_process {
            return ClipboardObserveResult::Observed;
        }

        if !is_within_clipboard_limit(&text) {
            crate::log_warn!("クリップボードのテキストが上限を超えているため加工をスキップ");
            state.clipboard_session().record_clipboard_observed(&text);
            UserNotification::from(ClipboardProcessError::TextTooLarge).notify_skip();
            return ClipboardObserveResult::Observed;
        }
    }

    // 判定に使った本文をそのまま加工し、書き戻し前に別のコピーが入っていれば上書きしない
    let mut observed = ObservedClipboard::new(clipboard, &text, token);
    let outcome = process_clipboard_pipeline_io(&mut observed, &snap.pipeline, ctx);
    if observed.is_superseded() {
        crate::log_debug!("加工中にクリップボードが更新されたため書き戻しを見送り");
        return ClipboardObserveResult::Observed;
    }
    let updated = record_clipboard_outcome(state, snap, &outcome, &text, observed.token());

    match &outcome {
        Ok(ClipboardProcessOutcome::Processed(processed)) => {
            notify::show_process_notification(state, &snap.pipeline, processed.as_str());
        }
        Ok(ClipboardProcessOutcome::ImageProcessed { width, height }) => {
            notify::show_image_process_notification(
                state,
                snap.pipeline
                    .last()
                    .copied()
                    .unwrap_or(RefineMode::ExcelToImage),
                *width,
                *height,
            );
        }
        Ok(ClipboardProcessOutcome::Unchanged) | Err(ClipboardProcessError::NoText) => {}
        Err(ClipboardProcessError::NoImage) => {
            // Excel 描画ビットマップの到着待ち。次回のクリップボード更新で再試行する
            crate::log_debug!("Excel 描画画像を待機中");
        }
        // 自動変換ではコピーのたびに JSON / YAML 以外の文字列が通るため、通知せずログだけ残す
        Err(e @ ClipboardProcessError::ParseFailed(_)) => {
            crate::log_debug!("加工をスキップ: {}", e.user_message());
        }
        Err(e) if e.is_skip() => {
            UserNotification::from(e).notify_skip();
        }
        Err(e) => {
            UserNotification::from(e).notify_with_debug(e);
        }
    }

    if updated {
        ClipboardObserveResult::ClipboardWritten(observed.token())
    } else {
        ClipboardObserveResult::Observed
    }
}

/// 連続記録モードでクリップボードの内容更新を検知し、元テキストをキューへ積む
///
/// 加工は行わず、クリップボードへの書き戻しや通知も発生しない
/// 監視除外が指定された内容は本文を読まずに記録対象外とする
///
/// # Arguments
/// * `clipboard` - クリップボード操作用のインスタンス
/// * `state` - アプリケーションの共有状態
///
/// # Returns
/// * `ClipboardObserveResult` - 読み取り失敗時は `ReadFailed`、それ以外は `Observed`
pub(crate) fn observe_continuous_record<C: TextClipboard>(
    clipboard: &mut C,
    state: &Arc<AppState>,
) -> ClipboardObserveResult {
    let token = clipboard.change_token();

    if clipboard.is_excluded_from_monitoring() {
        crate::log_debug!("監視除外が指定されたクリップボード内容のため記録をスキップ");
        return ClipboardObserveResult::Observed;
    }

    let text = match clipboard.get_text() {
        Ok(text) => text,
        // テキストが無い内容は記録対象が無いため観測済みとして扱う
        Err(ClipboardIoError::TextUnavailable) => return ClipboardObserveResult::Observed,
        Err(_) => return ClipboardObserveResult::ReadFailed,
    };

    // 除外判定の後に別のコピーが入った場合、読んだ本文は判定対象と異なるため記録しない
    if token.is_some() && clipboard.change_token() != token {
        crate::log_debug!("読み取り中にクリップボードが更新されたため記録をスキップ");
        return ClipboardObserveResult::Observed;
    }

    let should_record = state
        .clipboard_session()
        .with_processed_state(|ps| should_record_continuous_clipboard(ps, &text));

    if !should_record {
        return ClipboardObserveResult::Observed;
    }

    if !is_within_clipboard_limit(&text) {
        crate::log_warn!("クリップボードのテキストが上限を超えているため記録をスキップ");
        state.clipboard_session().record_clipboard_observed(&text);
        continuous_record_text_too_large().notify_skip();
        return ClipboardObserveResult::Observed;
    }

    state.clipboard_session().record_clipboard_observed(&text);
    state.enqueue_continuous_record(&text);
    ClipboardObserveResult::Observed
}

/// 加工結果に応じて共有状態と履歴を更新する
///
/// # Arguments
/// * `state` - アプリケーションの共有状態
/// * `snap` - 監視設定スナップショット
/// * `outcome` - `process_clipboard_pipeline_io` の結果
/// * `observed_text` - 加工前に観測したクリップボード本文
/// * `written_token` - 書き戻し直後の変更トークン。取得できない環境では `None`
///
/// # Returns
/// * `bool` - クリップボードが加工更新された場合は `true`
pub(crate) fn record_clipboard_outcome(
    state: &Arc<AppState>,
    snap: &MonitorSnapshot,
    outcome: &Result<ClipboardProcessOutcome, ClipboardProcessError>,
    observed_text: &str,
    written_token: Option<u64>,
) -> bool {
    match outcome {
        Ok(ClipboardProcessOutcome::Processed(processed)) => {
            state
                .clipboard_session()
                .record_undo_source(observed_text, processed);
            state
                .clipboard_session()
                .record_processing_success(processed);
            if snap.history_enabled {
                state.add_to_history(processed.clone());
            }
            true
        }
        Ok(ClipboardProcessOutcome::ImageProcessed { .. }) => {
            state
                .clipboard_session()
                .record_image_undo_source(observed_text, written_token);
            state.clipboard_session().record_image_written();
            true
        }
        // パース失敗と無効な正規表現は加工されなかった入力として、変更なしと同じく履歴に残す
        Ok(ClipboardProcessOutcome::Unchanged)
        | Err(
            ClipboardProcessError::ReadFailed(_)
            | ClipboardProcessError::WriteFailed(_)
            | ClipboardProcessError::NoImage
            | ClipboardProcessError::ParseFailed(_)
            | ClipboardProcessError::InvalidRegex,
        ) => {
            state
                .clipboard_session()
                .record_clipboard_observed(observed_text);
            if snap.history_enabled {
                state.add_to_history(observed_text);
            }
            false
        }
        Err(
            ClipboardProcessError::NoText
            | ClipboardProcessError::TextTooLarge
            | ClipboardProcessError::RegexTimedOut
            | ClipboardProcessError::ParserInputTooLarge
            | ClipboardProcessError::HtmlNestingTooDeep
            | ClipboardProcessError::ImageTooLarge,
        ) => {
            state
                .clipboard_session()
                .record_clipboard_observed(observed_text);
            false
        }
    }
}

// ======================================================================
// テスト
// ======================================================================
#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::config::MonitorMode;
    use crate::refiner::RefineMode;
    use crate::test_helpers::InMemoryTextClipboard;

    fn test_snapshot(
        pipeline: Vec<RefineMode>,
        history_enabled: bool,
        continuous_record_enabled: bool,
    ) -> MonitorSnapshot {
        MonitorSnapshot {
            pipeline,
            interval_ms: 1000,
            auto_refine_enabled: true,
            history_enabled,
            continuous_record_enabled,
            monitor_mode: MonitorMode::default(),
        }
    }

    /// 加工成功時に `processed_state` と履歴が更新されるようにすること
    #[test]
    fn record_outcome_processed_updates_state_and_history() {
        let state = Arc::new(crate::tray::state::test_app_state());
        let snap = test_snapshot(vec![RefineMode::Trim], true, false);
        let outcome = Ok(ClipboardProcessOutcome::Processed("trimmed".to_string()));

        assert!(record_clipboard_outcome(
            &state,
            &snap,
            &outcome,
            "  trimmed  ",
            None
        ));

        let ps = state
            .clipboard_session()
            .with_processed_state(|s| s.clone());
        assert!(ps.matches_last_seen("trimmed"));
        assert!(ps.matches_last_written("trimmed"));
        assert_eq!(
            state.clipboard_session().history_texts(),
            vec!["trimmed".to_string()]
        );
        assert_eq!(
            state
                .clipboard_session()
                .take_undo_source()
                .as_ref()
                .map(|s| s.as_str()),
            Some("  trimmed  ")
        );
    }

    /// 変更なし時は観測のみ記録し、履歴に元テキストを追加すること
    #[test]
    fn record_outcome_unchanged_observes_and_adds_history() {
        let state = Arc::new(crate::tray::state::test_app_state());
        let snap = test_snapshot(vec![RefineMode::Trim], true, false);
        let outcome = Ok(ClipboardProcessOutcome::Unchanged);

        assert!(!record_clipboard_outcome(
            &state,
            &snap,
            &outcome,
            "unchanged",
            None
        ));

        let ps = state
            .clipboard_session()
            .with_processed_state(|s| s.clone());
        assert!(ps.matches_last_seen("unchanged"));
        assert!(!ps.matches_last_written("unchanged"));
        assert_eq!(
            state.clipboard_session().history_texts(),
            vec!["unchanged".to_string()]
        );
    }

    /// 履歴無効時は履歴に追加しないようにすること
    #[test]
    fn record_outcome_skips_history_when_disabled() {
        let state = Arc::new(crate::tray::state::test_app_state());
        let snap = test_snapshot(vec![RefineMode::Trim], false, false);
        let outcome = Ok(ClipboardProcessOutcome::Processed("x".to_string()));

        record_clipboard_outcome(&state, &snap, &outcome, "x", None);
        assert_eq!(state.clipboard_session().history_len(), 0);
    }

    /// `NoText` エラー時は観測のみ記録し履歴に追加しないようにすること
    #[test]
    fn record_outcome_no_text_observes_only() {
        let state = Arc::new(crate::tray::state::test_app_state());
        let snap = test_snapshot(vec![RefineMode::Trim], true, false);
        let outcome = Err(ClipboardProcessError::NoText);

        assert!(!record_clipboard_outcome(&state, &snap, &outcome, "", None));

        let ps = state
            .clipboard_session()
            .with_processed_state(|s| s.clone());
        assert!(ps.matches_last_seen(""));
        assert_eq!(state.clipboard_session().history_len(), 0);
    }

    /// スキップ系エラー時は観測のみ記録し履歴に追加しないようにすること
    #[test]
    fn record_outcome_skip_errors_observe_only() {
        let state = Arc::new(crate::tray::state::test_app_state());
        let snap = test_snapshot(vec![RefineMode::JsonFormat], true, false);

        for outcome in [
            Err(ClipboardProcessError::TextTooLarge),
            Err(ClipboardProcessError::RegexTimedOut),
            Err(ClipboardProcessError::ParserInputTooLarge),
        ] {
            assert!(!record_clipboard_outcome(
                &state, &snap, &outcome, "skipped", None
            ));
        }

        assert_eq!(state.clipboard_session().history_len(), 0);
    }

    /// 読み取り失敗時は観測を記録し履歴に追加すること
    #[test]
    fn record_outcome_read_error_observes_and_adds_history() {
        let state = Arc::new(crate::tray::state::test_app_state());
        let snap = test_snapshot(vec![RefineMode::Trim], true, false);
        let outcome = Err(ClipboardProcessError::ReadFailed("detail".to_string()));

        assert!(!record_clipboard_outcome(
            &state, &snap, &outcome, "source", None
        ));

        assert_eq!(
            state.clipboard_session().history_texts(),
            vec!["source".to_string()]
        );
    }

    /// パース失敗時は変更なしと同じく観測を記録し履歴に追加すること
    #[test]
    fn record_outcome_parse_failure_observes_and_adds_history() {
        let state = Arc::new(crate::tray::state::test_app_state());
        let snap = test_snapshot(vec![RefineMode::JsonFormat], true, false);
        let outcome = Err(ClipboardProcessError::ParseFailed(
            crate::refiner::ParseFailure::InvalidJson,
        ));

        assert!(!record_clipboard_outcome(
            &state, &snap, &outcome, "{bad", None
        ));

        assert_eq!(
            state.clipboard_session().history_texts(),
            vec!["{bad".to_string()]
        );
    }

    /// 無効な正規表現は変更なしと同じく観測を記録し履歴に追加すること
    #[test]
    fn record_outcome_invalid_regex_observes_and_adds_history() {
        let state = Arc::new(crate::tray::state::test_app_state());
        let snap = test_snapshot(vec![RefineMode::RegexReplace], true, false);
        let outcome = Err(ClipboardProcessError::InvalidRegex);

        assert!(!record_clipboard_outcome(
            &state, &snap, &outcome, "text", None
        ));

        assert_eq!(
            state.clipboard_session().history_texts(),
            vec!["text".to_string()]
        );
    }

    /// 画像だけのコピーを画像加工した場合は、空文字の取り消し用エントリを残さないこと
    #[test]
    fn record_outcome_image_without_text_keeps_no_undo_entry() {
        let state = Arc::new(crate::tray::state::test_app_state());
        let snap = test_snapshot(vec![RefineMode::ExcelToImage], true, false);
        let outcome = Ok(ClipboardProcessOutcome::ImageProcessed {
            width: 1,
            height: 1,
        });

        assert!(record_clipboard_outcome(
            &state,
            &snap,
            &outcome,
            "",
            Some(5)
        ));

        assert!(state.clipboard_session().take_undo_source().is_none());
    }

    /// 監視除外指定付きの内容は加工・履歴記録しないようにすること
    #[test]
    fn handle_update_skips_excluded_content() {
        let state = Arc::new(crate::tray::state::test_app_state());
        let snap = test_snapshot(vec![RefineMode::Trim], true, false);
        let mut clipboard =
            InMemoryTextClipboard::with_text("  secret  ").excluded_from_monitoring();

        let result = handle_clipboard_update(
            &mut clipboard,
            &state,
            &snap,
            ClipboardTrigger::Event,
            &RefineContext::default(),
        );

        // 書き戻さず、観測済み扱いで変更トークンを進める
        assert_eq!(result, ClipboardObserveResult::Observed);
        assert_eq!(clipboard.text(), "  secret  ");
        assert_eq!(
            state.clipboard_session().history_texts(),
            Vec::<String>::new()
        );
        let ps = state
            .clipboard_session()
            .with_processed_state(|s| s.clone());
        assert!(!ps.matches_last_seen("  secret  "));
    }

    /// 読み取り後に監視除外指定付きのコピーが入っても、その内容を加工・上書きしないようにすること
    ///
    /// 判定に使った本文と書き戻し時のクリップボードが食い違うため、履歴と Undo 元も残さない
    #[test]
    fn handle_update_keeps_excluded_copy_made_after_read() {
        let state = Arc::new(crate::tray::state::test_app_state());
        let snap = test_snapshot(vec![RefineMode::Trim], true, false);
        let mut clipboard = InMemoryTextClipboard::with_text("  public  ")
            .with_external_copy_after_read("  secret  ", true);

        let result = handle_clipboard_update(
            &mut clipboard,
            &state,
            &snap,
            ClipboardTrigger::Event,
            &RefineContext::default(),
        );

        // 秘密情報は加工されず、除外指定のまま残る
        assert_eq!(result, ClipboardObserveResult::Observed);
        assert_eq!(clipboard.text(), "  secret  ");
        assert!(clipboard.is_excluded_from_monitoring());
        assert_eq!(
            state.clipboard_session().history_texts(),
            Vec::<String>::new()
        );
        assert!(state.clipboard_session().take_undo_source().is_none());
        let ps = state
            .clipboard_session()
            .with_processed_state(|s| s.clone());
        assert!(!ps.matches_last_seen("  public  "));
        assert!(!ps.matches_last_written("public"));
    }

    /// 除外判定の後に監視除外指定付きのコピーが入り、加工結果が変更なしでも履歴に残さないこと
    #[test]
    fn handle_update_skips_unchanged_excluded_copy_made_after_check() {
        let state = Arc::new(crate::tray::state::test_app_state());
        let snap = test_snapshot(vec![RefineMode::Trim], true, false);
        let mut clipboard = InMemoryTextClipboard::with_text("public")
            .with_external_copy_after_read("secret", true);

        let result = handle_clipboard_update(
            &mut clipboard,
            &state,
            &snap,
            ClipboardTrigger::Event,
            &RefineContext::default(),
        );

        assert_eq!(result, ClipboardObserveResult::Observed);
        assert_eq!(
            state.clipboard_session().history_texts(),
            Vec::<String>::new()
        );
    }

    /// 読み取り後に別のコピーが入った場合、加工結果で上書きしないようにすること
    #[test]
    fn handle_update_does_not_overwrite_copy_made_after_read() {
        let state = Arc::new(crate::tray::state::test_app_state());
        let snap = test_snapshot(vec![RefineMode::Trim], true, false);
        let mut clipboard = InMemoryTextClipboard::with_text("  first  ")
            .with_external_copy_after_read("  second  ", false);

        let result = handle_clipboard_update(
            &mut clipboard,
            &state,
            &snap,
            ClipboardTrigger::Event,
            &RefineContext::default(),
        );

        assert_eq!(result, ClipboardObserveResult::Observed);
        assert_eq!(clipboard.text(), "  second  ");

        // 次の更新検知で、新しい内容が改めて加工される
        let result = handle_clipboard_update(
            &mut clipboard,
            &state,
            &snap,
            ClipboardTrigger::Event,
            &RefineContext::default(),
        );
        // 返すトークンは、書き戻し直後のもの
        assert_eq!(
            result,
            ClipboardObserveResult::ClipboardWritten(clipboard.change_token())
        );
        assert_eq!(clipboard.text(), "second");
    }

    /// ポーリングで変更を確認できないときは、テキストの無い画像を加工しないようにすること
    #[test]
    fn handle_update_skips_textless_image_when_polling_change_unconfirmed() {
        let state = Arc::new(crate::tray::state::test_app_state());
        let snap = test_snapshot(vec![RefineMode::ExcelToImage], false, false);
        let mut clipboard =
            InMemoryTextClipboard::with_text("").with_source_image(1, 1, vec![0; 4]);

        let result = handle_clipboard_update(
            &mut clipboard,
            &state,
            &snap,
            ClipboardTrigger::PollingUnconfirmed,
            &RefineContext::default(),
        );

        assert_eq!(result, ClipboardObserveResult::Observed);
        assert_eq!(clipboard.written_image_size(), None);
    }

    /// ポーリングで変更トークンの更新を確認したときは、テキストの無い画像を加工すること
    #[test]
    fn handle_update_processes_textless_image_when_polling_change_confirmed() {
        let state = Arc::new(crate::tray::state::test_app_state());
        let snap = test_snapshot(vec![RefineMode::ExcelToImage], false, false);
        let mut clipboard =
            InMemoryTextClipboard::with_text("").with_source_image(1, 1, vec![0; 4]);

        let result = handle_clipboard_update(
            &mut clipboard,
            &state,
            &snap,
            ClipboardTrigger::PollingChanged,
            &RefineContext::default(),
        );

        assert_eq!(
            result,
            ClipboardObserveResult::ClipboardWritten(clipboard.change_token())
        );
        assert_eq!(clipboard.written_image_size(), Some((1, 1)));
    }

    /// テキストが無いクリップボードは読み取り失敗ではなく観測済みとして扱うこと
    ///
    /// `ReadFailed` では変更トークンが進まず、同じ内容を繰り返し読み続けてしまう
    #[test]
    fn handle_update_treats_missing_text_as_observed() {
        let state = Arc::new(crate::tray::state::test_app_state());
        let snap = test_snapshot(vec![RefineMode::Trim], true, false);
        let mut clipboard = InMemoryTextClipboard::with_text("").text_unavailable();

        let result = handle_clipboard_update(
            &mut clipboard,
            &state,
            &snap,
            ClipboardTrigger::PollingChanged,
            &RefineContext::default(),
        );

        assert_eq!(result, ClipboardObserveResult::Observed);
        assert_eq!(state.clipboard_session().history_len(), 0);
    }

    /// テキスト以外の読み取り失敗は `ReadFailed` として再試行対象にすること
    #[test]
    fn handle_update_reports_read_failure() {
        let state = Arc::new(crate::tray::state::test_app_state());
        let snap = test_snapshot(vec![RefineMode::Trim], true, false);
        let mut clipboard = InMemoryTextClipboard::with_text("x").fail_on_read();

        let result = handle_clipboard_update(
            &mut clipboard,
            &state,
            &snap,
            ClipboardTrigger::PollingChanged,
            &RefineContext::default(),
        );

        assert_eq!(result, ClipboardObserveResult::ReadFailed);
    }

    /// 連続記録でテキストが無いクリップボードは観測済みとして扱うこと
    #[test]
    fn continuous_record_treats_missing_text_as_observed() {
        let state = Arc::new(crate::tray::state::test_app_state());
        state.with_config_mut(|c| c.continuous_record_enabled = true);
        let mut clipboard = InMemoryTextClipboard::with_text("").text_unavailable();

        assert_eq!(
            observe_continuous_record(&mut clipboard, &state),
            ClipboardObserveResult::Observed
        );
        assert_eq!(
            state.clipboard_session().continuous_record_texts(),
            Vec::<String>::new()
        );
    }

    /// 監視除外指定付きの内容は連続記録キューへ積まないようにすること
    #[test]
    fn continuous_record_skips_excluded_content() {
        let state = Arc::new(crate::tray::state::test_app_state());
        state.with_config_mut(|c| c.continuous_record_enabled = true);
        let mut clipboard = InMemoryTextClipboard::with_text("secret").excluded_from_monitoring();

        assert_eq!(
            observe_continuous_record(&mut clipboard, &state),
            ClipboardObserveResult::Observed
        );
        assert_eq!(
            state.clipboard_session().continuous_record_texts(),
            Vec::<String>::new()
        );
    }

    /// 除外判定の後に監視除外指定付きのコピーが入っても、連続記録キューへ積まないようにすること
    #[test]
    fn continuous_record_skips_excluded_copy_made_after_check() {
        let state = Arc::new(crate::tray::state::test_app_state());
        state.with_config_mut(|c| c.continuous_record_enabled = true);
        let mut clipboard = InMemoryTextClipboard::with_text("public")
            .with_external_copy_after_read("secret", true);

        assert_eq!(
            observe_continuous_record(&mut clipboard, &state),
            ClipboardObserveResult::Observed
        );
        assert_eq!(
            state.clipboard_session().continuous_record_texts(),
            Vec::<String>::new()
        );
    }

    /// 連続記録モードでは元テキストを加工せず連続記録キューへ積み、履歴には追加しないようにすること
    #[test]
    fn continuous_record_stores_observed_text_without_processing() {
        let state = Arc::new(crate::tray::state::test_app_state());
        state.with_config_mut(|c| c.continuous_record_enabled = true);
        let mut clipboard = InMemoryTextClipboard::with_text("  raw  ");

        assert_eq!(
            observe_continuous_record(&mut clipboard, &state),
            ClipboardObserveResult::Observed
        );
        assert_eq!(clipboard.text(), "  raw  ");
        assert_eq!(
            state.clipboard_session().continuous_record_texts(),
            vec!["  raw  ".to_string()]
        );
        assert_eq!(
            state.clipboard_session().history_texts(),
            Vec::<String>::new()
        );
    }

    /// 監視再同期時は既観測テキストを連続記録キューへ積まないようにすること
    #[test]
    fn recover_continuous_record_skips_already_seen_text() {
        let state = Arc::new(crate::tray::state::test_app_state());
        state.with_config_mut(|c| c.continuous_record_enabled = true);
        state
            .clipboard_session()
            .record_clipboard_observed("existing");

        recover_continuous_record_on_reset(&state, "existing", true, true, true);

        assert_eq!(
            state.clipboard_session().continuous_record_texts(),
            Vec::<String>::new()
        );
    }

    /// 前回の再同期で無効だった場合 (初回同期を含む) は既存クリップボードを記録しないようにすること
    #[test]
    fn recover_continuous_record_skips_when_not_recording() {
        let state = Arc::new(crate::tray::state::test_app_state());
        state.with_config_mut(|c| c.continuous_record_enabled = true);

        recover_continuous_record_on_reset(&state, "startup", true, false, false);

        assert_eq!(
            state.clipboard_session().continuous_record_texts(),
            Vec::<String>::new()
        );
    }

    /// 監視再同期と同時の未観測コピーは連続記録キューへ積むようにすること
    #[test]
    fn recover_continuous_record_enqueues_unseen_copy_on_reset() {
        let state = Arc::new(crate::tray::state::test_app_state());
        state.with_config_mut(|c| c.continuous_record_enabled = true);

        recover_continuous_record_on_reset(&state, "fresh-copy", true, false, true);

        assert_eq!(
            state.clipboard_session().continuous_record_texts(),
            vec!["fresh-copy".to_string()]
        );
    }
}
