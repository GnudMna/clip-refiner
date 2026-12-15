use std::borrow::Cow;

use super::context::{RefineContext, RefineSkipReason};
use super::dispatch::Refiner;
use super::mode::RefineMode;
use crate::security::is_within_clipboard_limit;

// ======================================================================
// パイプライン分割
// ======================================================================
/// 加工パイプラインをテキスト用モード列と末尾の画像モードに分割する
///
/// 画像出力モードは末尾に1つのみ有効とみなす
///
/// # Arguments
/// * `pipeline` - 適用順の変換モード列
///
/// # Returns
/// * `(Vec<RefineMode>, Option<RefineMode>)` - テキスト用モード列と末尾の画像モード
pub fn split_pipeline(pipeline: &[RefineMode]) -> (Vec<RefineMode>, Option<RefineMode>) {
    if pipeline.is_empty() {
        return (Vec::new(), None);
    }

    if let Some(&last) = pipeline.last()
        && last.produces_image()
    {
        let text_modes = pipeline[..pipeline.len() - 1].to_vec();
        return (text_modes, Some(last));
    }

    (pipeline.to_vec(), None)
}

// ======================================================================
// テキスト加工
// ======================================================================
/// テキスト変換モード列を順に適用する
///
/// # Arguments
/// * `text` - 加工前のテキスト
/// * `modes` - 適用するテキスト変換モード列
/// * `ctx` - 設定依存の加工パラメータ
///
/// 各段の出力が `MAX_CLIPBOARD_TEXT_BYTES` を超えた場合はそこで打ち切り、
/// 途中結果は返さず `RefineSkipReason::OutputTooLarge` を記録して `None` を返す
///
/// # Returns
/// * `Option<String>` - いずれかの段で変更があった場合は加工後テキスト、変更がなければ `None`
pub fn apply_text_pipeline(
    text: &str,
    modes: &[RefineMode],
    ctx: &RefineContext,
) -> Option<String> {
    if modes.is_empty() {
        return None;
    }

    // 変更があるまで元テキストを借用し、全文のコピーを避ける
    let mut current = Cow::Borrowed(text);
    let mut changed = false;

    for mode in modes {
        let refined = mode.refine(&current, ctx);
        // 正規表現ステップは元テキストを返しつつ超過を記録するため、記録も見る
        if !is_within_clipboard_limit(&refined)
            || ctx.skip_reason() == Some(RefineSkipReason::OutputTooLarge)
        {
            // 先に記録された別理由より、出力超過を優先して報告する
            ctx.clear_skip_reason();
            ctx.record_skip(RefineSkipReason::OutputTooLarge);
            return None;
        }
        if refined.as_ref() != current.as_ref() {
            current = Cow::Owned(refined.into_owned());
            changed = true;
        }
    }

    changed.then(|| current.into_owned())
}

// ======================================================================
// テスト
// ======================================================================
#[cfg(test)]
mod tests {
    use super::*;

    /// 空パイプラインは分割結果が空となるようにすること
    #[test]
    fn split_empty_pipeline() {
        assert_eq!(split_pipeline(&[]), (Vec::new(), None));
    }

    /// テキストのみのパイプラインは画像モードなしで返るようにすること
    #[test]
    fn split_text_only_pipeline() {
        let pipeline = vec![RefineMode::UrlDecode, RefineMode::Trim];
        assert_eq!(split_pipeline(&pipeline), (pipeline.clone(), None));
    }

    /// 末尾の画像モードは分割されるようにすること
    #[test]
    fn split_trailing_image_mode() {
        let pipeline = vec![RefineMode::Trim, RefineMode::ExcelToImage];
        assert_eq!(
            split_pipeline(&pipeline),
            (vec![RefineMode::Trim], Some(RefineMode::ExcelToImage))
        );
    }

    /// テキスト加工パイプラインが順に適用されるようにすること
    #[test]
    fn apply_text_pipeline_chains_modes() {
        let ctx = RefineContext::default();
        let input = "  %E3%81%82  ";
        let result = apply_text_pipeline(input, &[RefineMode::UrlDecode, RefineMode::Trim], &ctx);
        assert_eq!(result, Some("あ".to_string()));
    }

    /// 加工結果が上限を超える場合は途中結果を返さず、超過を記録すること
    #[test]
    fn apply_text_pipeline_aborts_on_oversized_output() {
        use crate::config::RegexSettings;
        use crate::consts::MAX_CLIPBOARD_TEXT_BYTES;

        let ctx = RefineContext::with_regex(RegexSettings::single("x*", "y".repeat(64)));
        let input = format!("  {}  ", "a".repeat(MAX_CLIPBOARD_TEXT_BYTES / 2));
        // 前段で変更があっても、後段の超過で全体を打ち切る
        let modes = [RefineMode::Trim, RefineMode::RegexReplace];
        assert_eq!(apply_text_pipeline(&input, &modes, &ctx), None);
        assert_eq!(
            ctx.take_skip_reason(),
            Some(RefineSkipReason::OutputTooLarge)
        );
    }

    /// 変更がない場合は `None` を返すようにすること
    #[test]
    fn apply_text_pipeline_returns_none_when_unchanged() {
        let ctx = RefineContext::default();
        assert_eq!(
            apply_text_pipeline("hello", &[RefineMode::Trim], &ctx),
            None
        );
    }
}
