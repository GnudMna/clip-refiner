use std::borrow::Cow;
use std::time::Duration;

use super::base64_clipboard::{write_base64_image, write_image_as_base64};
use super::context::{RefineContext, RefineSkipReason};
use super::mode::RefineMode;
use super::parse_failure::ParseFailure;
use super::pipeline::{apply_text_pipeline, split_pipeline};
use super::text_clipboard::{ClipboardIoError, HtmlClipboard, ImageClipboard, TextClipboard};
use super::transform::html::{contains_tag, decode_tagless_fragment};
use super::transform::markdown::markdown_to_rich_text_html;
use crate::consts::{
    MAX_BASE64_IMAGE_DIMENSION, MAX_BASE64_IMAGE_PIXELS, MAX_CLIPBOARD_TEXT_BYTES,
    MAX_HTML_NESTING_DEPTH, MAX_PARSER_INPUT_BYTES, REGEX_MATCH_TIMEOUT_MS,
};
use crate::security::{format_mib, is_within_clipboard_limit, is_within_parser_limit};

// ======================================================================
// 定数
// ======================================================================
/// Excel コピー時に描画ビットマップの到着を待つ最大試行回数
const EXCEL_IMAGE_RETRY_ATTEMPTS: u32 = 12;

/// 描画ビットマップ待機のリトライ間隔
const EXCEL_IMAGE_RETRY_INTERVAL: Duration = Duration::from_millis(50);

// ======================================================================
// クリップボード処理
// ======================================================================
/// クリップボード加工の成功結果
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClipboardProcessOutcome {
    /// 加工してクリップボードへ書き戻した
    Processed(String),
    /// 加工して画像をクリップボードへ書き込んだ
    ImageProcessed { width: u32, height: u32 },
    /// テキストに変更がなかった
    Unchanged,
}

/// クリップボード加工の失敗理由
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ClipboardProcessError {
    /// クリップボードが空、またはテキスト形式ではない
    #[error("クリップボードにテキストがありません")]
    NoText,
    /// クリップボード本文が処理上限を超えている
    #[error("クリップボードのテキストが処理上限を超えています")]
    TextTooLarge,
    /// 正規表現マッチが制限時間を超過した
    #[error("正規表現の実行が制限時間を超えました")]
    RegexTimedOut,
    /// 正規表現パターンが構文エラーか長さ上限超過でコンパイルできない
    #[error("正規表現パターンが無効です")]
    InvalidRegex,
    /// JSON / YAML / Markdown パーサー入力が上限を超えている
    #[error("テキストがパーサー上限を超えています")]
    ParserInputTooLarge,
    /// HTML の要素の入れ子が上限を超えている
    #[error("HTML の入れ子が上限を超えています")]
    HtmlNestingTooDeep,
    /// JSON / YAML を読み取れない、または変換できず、変更がなかった
    #[error("JSON / YAML を変換できませんでした")]
    ParseFailed(ParseFailure),
    /// クリップボードの読み取りに失敗
    #[error("クリップボードの読み取りに失敗しました")]
    ReadFailed(String),
    /// クリップボードへの書き込みに失敗
    #[error("クリップボードへの書き込みに失敗しました")]
    WriteFailed(String),
    /// クリップボードに Excel の描画画像がない
    #[error("クリップボードに Excel の描画画像がありません")]
    NoImage,
    /// Base64 と相互変換する画像が辺長またはピクセル数の上限を超えている
    #[error("画像が処理上限を超えています")]
    ImageTooLarge,
}

impl ClipboardProcessError {
    /// ユーザー向けのエラーメッセージを返す
    ///
    /// # Arguments
    /// * `self` - この `ClipboardProcessError`
    ///
    /// # Returns
    /// * `Cow<'_, str>` - 各エラー種別に対応する表示用文字列。上限値を含むものは定数から組み立てる
    #[must_use]
    pub fn user_message(&self) -> Cow<'_, str> {
        match self {
            Self::NoText => Cow::Borrowed("クリップボードにテキストがありません"),
            Self::TextTooLarge => Cow::Owned(format!(
                "テキストが処理上限 ({}) を超えているため加工しませんでした",
                format_mib(MAX_CLIPBOARD_TEXT_BYTES)
            )),
            Self::RegexTimedOut => Cow::Owned(format!(
                "正規表現の実行が制限時間 ({} 秒) を超えたため、元のテキストを維持しました",
                REGEX_MATCH_TIMEOUT_MS / 1000
            )),
            Self::InvalidRegex => {
                Cow::Borrowed("正規表現パターンが無効なため、元のテキストを維持しました")
            }
            Self::ParserInputTooLarge => Cow::Owned(format!(
                "テキストがパーサー上限 ({}) を超えているため加工しませんでした",
                format_mib(MAX_PARSER_INPUT_BYTES)
            )),
            Self::HtmlNestingTooDeep => Cow::Owned(format!(
                "HTML の入れ子が上限 ({MAX_HTML_NESTING_DEPTH} 階層) を超えているため加工しませんでした"
            )),
            Self::ParseFailed(failure) => Cow::Borrowed(failure.user_message()),
            Self::ReadFailed(_) => Cow::Borrowed("クリップボードの読み取りに失敗しました"),
            Self::WriteFailed(_) => Cow::Borrowed("クリップボードへの書き込みに失敗しました"),
            Self::NoImage => Cow::Borrowed("クリップボードに Excel の描画画像がありません"),
            Self::ImageTooLarge => {
                // ピクセル数の上限は正方形の一辺で表示する
                let side = MAX_BASE64_IMAGE_PIXELS.isqrt();
                Cow::Owned(format!(
                    "画像が処理上限 ({MAX_BASE64_IMAGE_DIMENSION} px / {side}×{side} ピクセル) を超えているため変換しませんでした"
                ))
            }
        }
    }

    /// 上限超過・タイムアウト・パース失敗など、加工を打ち切ったスキップか判定する
    ///
    /// # Arguments
    /// * `self` - この `ClipboardProcessError`
    ///
    /// # Returns
    /// * `bool` - スキップ理由なら `true`
    #[must_use]
    pub fn is_skip(&self) -> bool {
        matches!(
            self,
            Self::TextTooLarge
                | Self::RegexTimedOut
                | Self::InvalidRegex
                | Self::ParserInputTooLarge
                | Self::HtmlNestingTooDeep
                | Self::ParseFailed(_)
                | Self::ImageTooLarge
        )
    }
}

impl From<ClipboardIoError> for ClipboardProcessError {
    fn from(err: ClipboardIoError) -> Self {
        match err {
            ClipboardIoError::ReadFailed(detail) => Self::ReadFailed(detail),
            ClipboardIoError::TextUnavailable => Self::NoText,
            ClipboardIoError::WriteFailed(detail) => Self::WriteFailed(detail),
            ClipboardIoError::ImageUnavailable => Self::NoImage,
        }
    }
}

/// テキストに加工パイプラインを順に適用する
///
/// クリップボード I/O は行わない。入力または加工結果がサイズ上限を超える場合は `TextTooLarge` を返す
///
/// # Arguments
/// * `text` - 加工前のテキスト
/// * `pipeline` - 適用する変換モード列
/// * `ctx` - 設定依存の加工パラメータ
///
/// # Returns
/// * `Ok(ClipboardProcessOutcome::Processed)` - 加工結果がある
/// * `Ok(ClipboardProcessOutcome::Unchanged)` - 変更がなかった
/// * `Err(ClipboardProcessError::NoText)` - テキストが空
///
/// # Errors
/// テキストが空、サイズ上限を超えている場合、または変更がなく無効な正規表現パターン・正規表現のタイムアウト・パーサー入力上限超過・HTML の入れ子上限超過・JSON / YAML のパース失敗で打ち切られた場合
pub fn apply_pipeline_to_text(
    text: &str,
    pipeline: &[RefineMode],
    ctx: &RefineContext,
) -> Result<ClipboardProcessOutcome, ClipboardProcessError> {
    if text.is_empty() {
        return Err(ClipboardProcessError::NoText);
    }
    if !is_within_clipboard_limit(text) {
        return Err(ClipboardProcessError::TextTooLarge);
    }

    let (text_modes, image_tail) = split_pipeline(pipeline);
    if text_modes.is_empty() && image_tail.is_some() {
        return Ok(ClipboardProcessOutcome::Unchanged);
    }

    ctx.clear_skip_reason();
    match apply_text_pipeline(text, &text_modes, ctx) {
        Some(result) => {
            // 前段で変更済みなら後段のスキップは部分成功として扱う
            let _ = ctx.take_skip_reason();
            Ok(ClipboardProcessOutcome::Processed(result))
        }
        None => match ctx.take_skip_reason() {
            Some(RefineSkipReason::RegexTimedOut) => Err(ClipboardProcessError::RegexTimedOut),
            Some(RefineSkipReason::InvalidRegex) => Err(ClipboardProcessError::InvalidRegex),
            Some(RefineSkipReason::ParserInputTooLarge) => {
                Err(ClipboardProcessError::ParserInputTooLarge)
            }
            Some(RefineSkipReason::HtmlNestingTooDeep) => {
                Err(ClipboardProcessError::HtmlNestingTooDeep)
            }
            Some(RefineSkipReason::ParseFailed(failure)) => {
                Err(ClipboardProcessError::ParseFailed(failure))
            }
            Some(RefineSkipReason::OutputTooLarge) => Err(ClipboardProcessError::TextTooLarge),
            None => Ok(ClipboardProcessOutcome::Unchanged),
        },
    }
}

/// クリップボードのテキストを取得し、指定されたモードで加工して書き戻す
///
/// テキストが変更された場合のみクリップボードを更新する
///
/// # Arguments
/// * `clipboard` - テキスト・画像・HTML クリップボード実装 (`OwnedClipboard` など)
/// * `mode` - 適用する変換モード (`RefineMode`)
/// * `ctx` - 設定依存の加工パラメータ
///
/// # Returns
/// * `Ok(ClipboardProcessOutcome::Processed)` - 加工して書き戻した
/// * `Ok(ClipboardProcessOutcome::Unchanged)` - 変更がなかった
/// * `Err(ClipboardProcessError)` - 読み取り・書き込み失敗、またはテキストがない
///
/// # Errors
/// クリップボード I/O 失敗、空テキスト、サイズ上限超過、無効な正規表現パターン、正規表現のタイムアウト、画像取得失敗のいずれか
pub fn process_clipboard<C: TextClipboard + ImageClipboard + HtmlClipboard>(
    clipboard: &mut C,
    mode: RefineMode,
    ctx: &RefineContext,
) -> Result<ClipboardProcessOutcome, ClipboardProcessError> {
    process_clipboard_pipeline(clipboard, &[mode], ctx)
}

/// クリップボードのテキストを取得し、指定されたパイプラインで加工して書き戻す
///
/// テキストが変更された場合のみクリップボードを更新する
///
/// # Arguments
/// * `clipboard` - テキスト・画像・HTML クリップボード実装 (`OwnedClipboard` など)
/// * `pipeline` - 適用する変換モード列
/// * `ctx` - 設定依存の加工パラメータ
///
/// # Returns
/// * `Ok(ClipboardProcessOutcome::Processed)` - 加工して書き戻した
/// * `Ok(ClipboardProcessOutcome::Unchanged)` - 変更がなかった
/// * `Err(ClipboardProcessError)` - 読み取り・書き込み失敗、またはテキストがない
///
/// # Errors
/// クリップボード I/O 失敗、空テキスト、サイズ上限超過、無効な正規表現パターン、正規表現のタイムアウト、画像取得失敗のいずれか
pub fn process_clipboard_pipeline<C: TextClipboard + ImageClipboard + HtmlClipboard>(
    clipboard: &mut C,
    pipeline: &[RefineMode],
    ctx: &RefineContext,
) -> Result<ClipboardProcessOutcome, ClipboardProcessError> {
    process_clipboard_pipeline_io(clipboard, pipeline, ctx)
}

/// クリップボード上の Excel 描画ビットマップを画像として書き込む
pub(crate) fn process_image_clipboard<C: TextClipboard + ImageClipboard>(
    clipboard: &mut C,
    mode: RefineMode,
    _ctx: &RefineContext,
) -> Result<ClipboardProcessOutcome, ClipboardProcessError> {
    debug_assert!(mode.produces_image());

    // Excel コピーは Unicode テキストより描画ビットマップが先に載ることがある
    let text = clipboard.get_text().unwrap_or_default();

    if !text.is_empty() && !is_within_clipboard_limit(&text) {
        return Err(ClipboardProcessError::TextTooLarge);
    }

    // 通常のテキストは TSV と区別できないため、待つかどうかは Excel 固有の形式で判断する
    let expect_excel_bitmap = clipboard.has_excel_format();
    let (width, height, rgba) = match wait_for_clipboard_image(clipboard, expect_excel_bitmap) {
        Ok(image) => image,
        Err(()) if text.is_empty() => return Err(ClipboardProcessError::NoText),
        Err(()) if is_excel_tsv(&text) => return Err(ClipboardProcessError::NoImage),
        Err(()) => return Ok(ClipboardProcessOutcome::Unchanged),
    };

    clipboard.set_image_as_file(width, height, rgba)?;

    Ok(ClipboardProcessOutcome::ImageProcessed { width, height })
}

/// クリップボードから画像を取得する
///
/// Excel コピーは Unicode テキストより `CF_DIB` の到着が遅れることがあるため、
/// Excel 固有の形式がある場合 (`expect_excel_bitmap` が `true`) は短い間隔でリトライする
fn wait_for_clipboard_image<C: ImageClipboard>(
    clipboard: &mut C,
    expect_excel_bitmap: bool,
) -> Result<(u32, u32, Vec<u8>), ()> {
    let attempts = if expect_excel_bitmap {
        EXCEL_IMAGE_RETRY_ATTEMPTS
    } else {
        1
    };

    for attempt in 0..attempts {
        if attempt > 0 {
            std::thread::sleep(EXCEL_IMAGE_RETRY_INTERVAL);
        }
        if let Ok(image) = clipboard.get_image() {
            return Ok(image);
        }
    }

    Err(())
}

/// Excel(TSV) としてパース可能か判定する
fn is_excel_tsv(text: &str) -> bool {
    if text.is_empty() || !is_within_parser_limit(text) {
        return false;
    }

    let mut reader = csv::ReaderBuilder::new()
        .delimiter(b'\t')
        .has_headers(false)
        .flexible(true)
        .from_reader(text.as_bytes());

    reader.records().any(|r| r.is_ok())
}

/// テキスト・画像・HTML クリップボード実装に対して加工パイプラインを適用する
///
/// 先頭が HTML 入力モードなら `CF_HTML` をテキストより優先して読む
/// テキスト加工の最終段がリッチテキスト出力モードなら、`CF_HTML` と代替テキストを書き込む
///
/// # Arguments
/// * `clipboard` - テキスト・画像・HTML クリップボード実装
/// * `pipeline` - 適用する変換モード列
/// * `ctx` - 設定依存の加工パラメータ
///
/// # Returns
/// * `Ok(ClipboardProcessOutcome::Processed)` - 加工して書き戻した
/// * `Ok(ClipboardProcessOutcome::Unchanged)` - 変更がなかった
/// * `Ok(ClipboardProcessOutcome::ImageProcessed)` - 画像をクリップボードへ書き込んだ
/// * `Err(ClipboardProcessError)` - 読み取り・書き込み失敗、またはテキストがない
///
/// # Errors
/// パイプラインが空、クリップボード I/O 失敗、空テキスト、サイズ上限超過、無効な正規表現パターン、正規表現のタイムアウト、画像取得失敗のいずれか
pub fn process_clipboard_pipeline_io<C: TextClipboard + ImageClipboard + HtmlClipboard>(
    clipboard: &mut C,
    pipeline: &[RefineMode],
    ctx: &RefineContext,
) -> Result<ClipboardProcessOutcome, ClipboardProcessError> {
    if pipeline.is_empty() {
        return Err(ClipboardProcessError::NoText);
    }

    let (all_text_modes, image_tail) = split_pipeline(pipeline);

    // 最終的に画像で置き換わるため、前段のテキストは書き戻さない
    // 先に書くと `EmptyClipboard` で Excel の描画ビットマップが消え、画像を読めなくなる
    if let Some(image_mode) = image_tail {
        return process_image_clipboard(clipboard, image_mode, ctx);
    }

    let mut text_modes = all_text_modes.as_slice();
    let Some(&first_mode) = text_modes.first() else {
        return Err(ClipboardProcessError::NoText);
    };

    let mut html_source = if first_mode.reads_html() {
        read_html_source(clipboard)
    } else {
        None
    };
    let text_result = clipboard.get_text();
    // タグのない断片は `&amp;` などがエスケープされたままになるため、テキストか文字参照を戻した断片を使う
    // どちらも変換済みの内容にあたるため、HTML としての変換は行わない
    if let Some(html) = html_source.as_deref().filter(|html| !contains_tag(html)) {
        html_source = match &text_result {
            Ok(text) if !text.is_empty() => None,
            _ => decode_tagless_fragment(html),
        };
        text_modes = &text_modes[1..];
    }
    // 断片は文字から始まることがあるため、テキストとは別の基準で HTML と判定させる
    let _html_scope = ctx.clipboard_html_scope(html_source.as_deref());

    // テキストが無く画像だけがあるときは、画像を Base64 テキストへ変換する
    if html_source.is_none()
        && text_result.as_ref().map_or(true, String::is_empty)
        && let Some(outcome) = write_image_as_base64(clipboard, text_modes, ctx)?
    {
        return Ok(outcome);
    }

    let text = match text_result {
        Ok(text) => text,
        // HTML 形式だけのコピーでも変換できるようにする
        Err(_) if html_source.is_some() => String::new(),
        Err(e) => return Err(e.into()),
    };
    let source = html_source.as_deref().unwrap_or(&text);

    // Base64 デコードの結果が画像なら、テキストではなく画像として書き込む
    if let Some(outcome) = write_base64_image(clipboard, source, text_modes, ctx)? {
        return Ok(outcome);
    }

    let text_outcome = if text_modes
        .last()
        .is_some_and(|mode| mode.produces_rich_text())
    {
        write_rich_text(clipboard, source, text_modes, ctx)?
    } else {
        match apply_pipeline_to_text(source, text_modes, ctx)? {
            // HTML 入力の変換結果が既存のテキストと同じなら書き戻さない
            ClipboardProcessOutcome::Processed(result) if result == text => {
                ClipboardProcessOutcome::Unchanged
            }
            ClipboardProcessOutcome::Processed(result) => {
                clipboard.set_text(result.clone())?;
                ClipboardProcessOutcome::Processed(result)
            }
            ClipboardProcessOutcome::Unchanged
                if text_modes.iter().any(|mode| mode.strips_formatting())
                    && clipboard.has_rich_format() =>
            {
                // テキストの書き込みで `CF_HTML` や RTF などの形式が消える
                clipboard.set_text(text.clone())?;
                ClipboardProcessOutcome::Processed(text)
            }
            outcome => outcome,
        }
    };

    match text_outcome {
        ClipboardProcessOutcome::ImageProcessed { .. } => Ok(ClipboardProcessOutcome::Unchanged),
        outcome => Ok(outcome),
    }
}

/// HTML 入力モード向けに `CF_HTML` の断片を読む
///
/// 読み取りに失敗した場合はテキストへフォールバックさせるため `None` を返す
fn read_html_source<C: HtmlClipboard>(clipboard: &mut C) -> Option<String> {
    match clipboard.get_html() {
        Ok(html) => html.filter(|html| !html.trim().is_empty()),
        Err(e) => {
            tracing::debug!("CF_HTML の読み取りに失敗したためテキストを使用: {}", e);
            None
        }
    }
}

/// 最終段を除くテキスト加工を適用し、結果の Markdown をリッチテキストとして書き込む
///
/// `CF_UNICODETEXT` には Markdown を、`CF_HTML` には変換した HTML を置く
///
/// # Arguments
/// * `clipboard` - 書き込み先の HTML クリップボード実装
/// * `source` - 加工前のテキスト
/// * `text_modes` - 最終段がリッチテキスト出力モードのテキスト加工列
/// * `ctx` - 設定依存の加工パラメータ
///
/// # Returns
/// * `Ok(ClipboardProcessOutcome::Processed)` - 書き込んだ代替テキスト (Markdown)
/// * `Ok(ClipboardProcessOutcome::Unchanged)` - HTML が空になり書き込まなかった
fn write_rich_text<C: HtmlClipboard>(
    clipboard: &mut C,
    source: &str,
    text_modes: &[RefineMode],
    ctx: &RefineContext,
) -> Result<ClipboardProcessOutcome, ClipboardProcessError> {
    let preceding = &text_modes[..text_modes.len() - 1];
    let markdown = match apply_pipeline_to_text(source, preceding, ctx)? {
        ClipboardProcessOutcome::Processed(result) => result,
        ClipboardProcessOutcome::Unchanged | ClipboardProcessOutcome::ImageProcessed { .. } => {
            source.to_string()
        }
    };
    if !is_within_parser_limit(&markdown) {
        return Err(ClipboardProcessError::ParserInputTooLarge);
    }

    let html = markdown_to_rich_text_html(&markdown);
    if html.is_empty() {
        return Ok(ClipboardProcessOutcome::Unchanged);
    }

    clipboard.set_html(html, markdown.clone())?;
    Ok(ClipboardProcessOutcome::Processed(markdown))
}

#[cfg(test)]
mod tests;
