use super::*;
use crate::test_helpers::InMemoryTextClipboard;

fn empty_ctx() -> RefineContext {
    RefineContext::default()
}

/// `ClipboardProcessError` がユーザー向けメッセージを返すようにすること
#[test]
fn test_clipboard_process_error_user_message() {
    assert_eq!(
        ClipboardProcessError::NoText.user_message(),
        "クリップボードにテキストがありません"
    );
    // 上限値を含む案内文は定数から組み立てた文字列と一致させる
    assert_eq!(
        ClipboardProcessError::TextTooLarge.user_message(),
        format!(
            "テキストが処理上限 ({}) を超えているため加工しませんでした",
            format_mib(MAX_CLIPBOARD_TEXT_BYTES)
        )
    );
    assert_eq!(
        ClipboardProcessError::RegexTimedOut.user_message(),
        format!(
            "正規表現の実行が制限時間 ({} 秒) を超えたため、元のテキストを維持しました",
            REGEX_MATCH_TIMEOUT_MS / 1000
        )
    );
    assert_eq!(
        ClipboardProcessError::ParserInputTooLarge.user_message(),
        format!(
            "テキストがパーサー上限 ({}) を超えているため加工しませんでした",
            format_mib(MAX_PARSER_INPUT_BYTES)
        )
    );
    assert_eq!(
        ClipboardProcessError::ReadFailed("detail".to_string()).user_message(),
        "クリップボードの読み取りに失敗しました"
    );
    assert_eq!(
        ClipboardProcessError::WriteFailed("detail".to_string()).user_message(),
        "クリップボードへの書き込みに失敗しました"
    );
    assert_eq!(
        ClipboardProcessError::NoImage.user_message(),
        "クリップボードに Excel の描画画像がありません"
    );
    assert!(ClipboardProcessError::ImageTooLarge.is_skip());
    let side = MAX_BASE64_IMAGE_PIXELS.isqrt();
    assert_eq!(
        ClipboardProcessError::ImageTooLarge.user_message(),
        format!(
            "画像が処理上限 ({MAX_BASE64_IMAGE_DIMENSION} px / {side}×{side} ピクセル) を超えているため変換しませんでした"
        )
    );
    assert!(ClipboardProcessError::TextTooLarge.is_skip());
    assert!(ClipboardProcessError::RegexTimedOut.is_skip());
    assert!(ClipboardProcessError::ParserInputTooLarge.is_skip());
    assert!(ClipboardProcessError::HtmlNestingTooDeep.is_skip());
    assert_eq!(
        ClipboardProcessError::HtmlNestingTooDeep.user_message(),
        format!(
            "HTML の入れ子が上限 ({MAX_HTML_NESTING_DEPTH} 階層) を超えているため加工しませんでした"
        )
    );
    assert!(!ClipboardProcessError::NoText.is_skip());
}

/// パーサー上限超過は `ParserInputTooLarge` になるようにすること
#[test]
fn apply_pipeline_to_text_reports_parser_input_too_large() {
    let oversized = "a".repeat(crate::consts::MAX_PARSER_INPUT_BYTES + 1);
    assert_eq!(
        apply_pipeline_to_text(&oversized, &[RefineMode::JsonFormat], &empty_ctx()),
        Err(ClipboardProcessError::ParserInputTooLarge)
    );
}

/// 無効な正規表現パターンは変更なしではなく `InvalidRegex` になること
#[test]
fn apply_pipeline_to_text_reports_invalid_regex() {
    let ctx = RefineContext::with_regex(crate::config::RegexSettings::single("(", ""));
    let result = apply_pipeline_to_text("text", &[RefineMode::RegexReplace], &ctx);
    // 打ち切りとして扱う
    assert_eq!(result, Err(ClipboardProcessError::InvalidRegex));
    assert!(ClipboardProcessError::InvalidRegex.is_skip());
}

/// 変更がなくパースに失敗した場合は、理由付きの `ParseFailed` になるようにすること
#[test]
fn apply_pipeline_to_text_reports_parse_failure() {
    for (input, mode, failure) in [
        ("{\"a\":", RefineMode::JsonFormat, ParseFailure::InvalidJson),
        (
            "{\"a\":1,\"a\":2}",
            RefineMode::JsonToYaml,
            ParseFailure::DuplicateKey,
        ),
        (
            "a: .inf\n",
            RefineMode::YamlToJson,
            ParseFailure::NonFiniteNumber,
        ),
    ] {
        assert_eq!(
            apply_pipeline_to_text(input, &[mode], &empty_ctx()),
            Err(ClipboardProcessError::ParseFailed(failure)),
            "{input:?}"
        );
    }
    // 整形済みの JSON は失敗ではなく変更なしとして扱う
    assert_eq!(
        apply_pipeline_to_text("{}", &[RefineMode::JsonFormat], &empty_ctx()),
        Ok(ClipboardProcessOutcome::Unchanged)
    );
}

/// 前段で変更があれば、後段のパース失敗は部分成功として扱うこと
#[test]
fn apply_pipeline_to_text_ignores_parse_failure_after_change() {
    assert_eq!(
        apply_pipeline_to_text(
            "  {\"a\":  ",
            &[RefineMode::Trim, RefineMode::JsonFormat],
            &empty_ctx(),
        ),
        Ok(ClipboardProcessOutcome::Processed("{\"a\":".to_string()))
    );
}

/// パース失敗はスキップとして通知し、メッセージに理由を含めること
#[test]
fn parse_failed_is_skip_with_reason_message() {
    let err = ClipboardProcessError::ParseFailed(ParseFailure::DuplicateKey);
    assert!(err.is_skip());
    assert_eq!(
        err.user_message(),
        ParseFailure::DuplicateKey.user_message()
    );
    assert!(
        ClipboardProcessError::ParseFailed(ParseFailure::NonFiniteNumber)
            .user_message()
            .contains(".inf")
    );
}

/// 空文字列は `NoText` エラーになるようにすること
#[test]
fn apply_pipeline_to_text_rejects_empty() {
    assert_eq!(
        apply_pipeline_to_text("", &[RefineMode::Trim], &empty_ctx()),
        Err(ClipboardProcessError::NoText)
    );
}

/// 上限超過は `TextTooLarge` エラーになるようにすること
#[test]
fn apply_pipeline_to_text_rejects_oversized() {
    let oversized = "a".repeat(crate::consts::MAX_CLIPBOARD_TEXT_BYTES + 1);
    assert_eq!(
        apply_pipeline_to_text(&oversized, &[RefineMode::Trim], &empty_ctx()),
        Err(ClipboardProcessError::TextTooLarge)
    );
}

/// 変更がある場合は `Processed` を返すようにすること
#[test]
fn apply_pipeline_to_text_returns_processed() {
    assert_eq!(
        apply_pipeline_to_text("  hello  ", &[RefineMode::Trim], &empty_ctx()),
        Ok(ClipboardProcessOutcome::Processed("hello".to_string()))
    );
}

/// 加工パイプラインが順に適用されるようにすること
#[test]
fn apply_pipeline_to_text_chains_modes() {
    let input = "  %E3%81%82  ";
    assert_eq!(
        apply_pipeline_to_text(
            input,
            &[RefineMode::UrlDecode, RefineMode::Trim],
            &empty_ctx(),
        ),
        Ok(ClipboardProcessOutcome::Processed("あ".to_string()))
    );
}

/// 加工パイプラインで変更がない場合は `Unchanged` を返すようにすること
#[test]
fn apply_pipeline_to_text_returns_unchanged() {
    assert_eq!(
        apply_pipeline_to_text("hello", &[RefineMode::Trim], &empty_ctx()),
        Ok(ClipboardProcessOutcome::Unchanged)
    );
}

/// 加工してクリップボードへ書き戻すようにすること
#[test]
fn process_clipboard_trims_and_writes_back() {
    let mut cb = InMemoryTextClipboard::with_text("  hello  ");

    assert_eq!(
        process_clipboard(&mut cb, RefineMode::Trim, &empty_ctx()),
        Ok(ClipboardProcessOutcome::Processed("hello".to_string()))
    );
    assert_eq!(cb.text(), "hello");
}

/// 変更がない場合はクリップボードを更新しないようにすること
#[test]
fn process_clipboard_leaves_unchanged_text() {
    let mut cb = InMemoryTextClipboard::with_text("hello");

    assert_eq!(
        process_clipboard(&mut cb, RefineMode::Trim, &empty_ctx()),
        Ok(ClipboardProcessOutcome::Unchanged)
    );
    assert_eq!(cb.text(), "hello");
}

/// 読み取り失敗時は `ReadFailed` を返すようにすること
#[test]
fn process_clipboard_read_failure() {
    let mut cb = InMemoryTextClipboard::with_text("x").fail_on_read();

    assert_eq!(
        process_clipboard(&mut cb, RefineMode::Trim, &empty_ctx()),
        Err(ClipboardProcessError::ReadFailed("read failed".to_string()))
    );
}

/// 書き込み失敗時は `WriteFailed` を返し、元の内容を維持すること
#[test]
fn process_clipboard_write_failure() {
    let mut cb = InMemoryTextClipboard::with_text("  x  ").fail_on_write();

    assert_eq!(
        process_clipboard(&mut cb, RefineMode::Trim, &empty_ctx()),
        Err(ClipboardProcessError::WriteFailed(
            "write failed".to_string()
        ))
    );
    assert_eq!(cb.text(), "  x  ");
}

/// TSV 形式だが描画画像がない場合は `NoImage` を返すようにすること
#[test]
fn process_image_clipboard_returns_no_image_without_bitmap() {
    let mut cb = InMemoryTextClipboard::with_text("A\tB\n1\t2");

    assert_eq!(
        process_image_clipboard(&mut cb, RefineMode::ExcelToImage, &empty_ctx()),
        Err(ClipboardProcessError::NoImage)
    );
}

/// Excel 固有の形式がある場合は描画画像の到着をリトライして待つこと
#[test]
fn process_image_clipboard_waits_with_excel_format() {
    let mut cb = InMemoryTextClipboard::with_text("A\tB\n1\t2").with_excel_format();

    assert_eq!(
        process_image_clipboard(&mut cb, RefineMode::ExcelToImage, &empty_ctx()),
        Err(ClipboardProcessError::NoImage)
    );
    assert!(cb.image_reads() > 1);
}

/// Excel 固有の形式が無い場合は描画画像を待たないこと
#[test]
fn process_image_clipboard_does_not_wait_without_excel_format() {
    let mut cb = InMemoryTextClipboard::with_text("hello");

    assert_eq!(
        process_image_clipboard(&mut cb, RefineMode::ExcelToImage, &empty_ctx()),
        Err(ClipboardProcessError::NoImage)
    );
    assert_eq!(cb.image_reads(), 1);
}

/// 描画画像がある場合はクリップボードへ書き込むようにすること
#[test]
fn process_image_clipboard_writes_excel_bitmap() {
    let rgba = vec![255_u8; 4 * 2 * 2];
    let mut cb = InMemoryTextClipboard::with_text("A\tB\n1\t2").with_source_image(2, 2, rgba);

    assert_eq!(
        process_image_clipboard(&mut cb, RefineMode::ExcelToImage, &empty_ctx()),
        Ok(ClipboardProcessOutcome::ImageProcessed {
            width: 2,
            height: 2
        })
    );
    assert_eq!(cb.written_image_size(), Some((2, 2)));
    // エクスプローラへ貼り付けられるよう、ファイルとしても載せる
    assert!(cb.image_written_as_file());
}

/// Unicode テキストが無くても描画画像があれば書き込むようにすること
#[test]
fn process_image_clipboard_succeeds_when_text_unavailable() {
    let rgba = vec![255_u8; 4 * 2 * 2];
    let mut cb = InMemoryTextClipboard::with_text("unused")
        .fail_on_read()
        .with_source_image(2, 2, rgba);

    assert_eq!(
        process_image_clipboard(&mut cb, RefineMode::ExcelToImage, &empty_ctx()),
        Ok(ClipboardProcessOutcome::ImageProcessed {
            width: 2,
            height: 2
        })
    );
    assert_eq!(cb.written_image_size(), Some((2, 2)));
}

/// Unicode テキストも描画画像も無い場合は `NoText` を返すようにすること
#[test]
fn process_image_clipboard_returns_no_text_without_bitmap() {
    let mut cb = InMemoryTextClipboard::with_text("unused").fail_on_read();

    assert_eq!(
        process_image_clipboard(&mut cb, RefineMode::ExcelToImage, &empty_ctx()),
        Err(ClipboardProcessError::NoText)
    );
}

/// `CF_HTML` があれば HTML→Markdown の入力に優先して使うようにすること
#[test]
fn html_to_markdown_prefers_clipboard_html() {
    let mut cb = InMemoryTextClipboard::with_text(
        "Title
bold",
    )
    .with_html("<h1>Title</h1><p><b>bold</b></p>");

    assert_eq!(
        process_clipboard_pipeline_io(&mut cb, &[RefineMode::HtmlToMarkdown], &empty_ctx()),
        Ok(ClipboardProcessOutcome::Processed(
            "# Title

**bold**"
                .to_string()
        ))
    );
    // テキストとして書き戻し、HTML 形式は残さない
    assert_eq!(
        cb.text(),
        "# Title

**bold**"
    );
    assert_eq!(cb.html(), None);
}

/// 文字から始まる `CF_HTML` の断片も変換するようにすること
#[test]
fn html_to_markdown_converts_clipboard_html_starting_with_text() {
    let mut cb = InMemoryTextClipboard::with_text("Hello world").with_html("Hello <b>world</b>");

    assert_eq!(
        process_clipboard_pipeline_io(&mut cb, &[RefineMode::HtmlToMarkdown], &empty_ctx()),
        Ok(ClipboardProcessOutcome::Processed(
            "Hello **world**".to_string()
        ))
    );
}

/// タグを含まない `CF_HTML` の断片は変換しないようにすること
#[test]
fn html_to_markdown_ignores_clipboard_html_without_tags() {
    let code = "let a_b = 1;\n    a_b";
    let mut cb = InMemoryTextClipboard::with_text(code).with_html(code);

    assert_eq!(
        process_clipboard_pipeline_io(&mut cb, &[RefineMode::HtmlToMarkdown], &empty_ctx()),
        Ok(ClipboardProcessOutcome::Unchanged)
    );
    assert_eq!(cb.text(), code);
}

/// タグを含まない `CF_HTML` の断片は、後段へエスケープされていないテキストを渡すこと
///
/// テキストがタグの形でも、HTML としては変換しない
#[test]
fn html_to_markdown_passes_text_for_fragment_without_tags() {
    for (text, expected) in [(" A & B ", "A & B"), (" <p>x</p> ", "<p>x</p>")] {
        let fragment = text.replace('&', "&amp;").replace('<', "&lt;");
        let mut cb = InMemoryTextClipboard::with_text(text).with_html(fragment);

        assert_eq!(
            process_clipboard_pipeline_io(
                &mut cb,
                &[RefineMode::HtmlToMarkdown, RefineMode::Trim],
                &empty_ctx(),
            ),
            Ok(ClipboardProcessOutcome::Processed(expected.to_string()))
        );
        assert_eq!(cb.text(), expected);
    }
}

/// テキストがなくタグを含まない `CF_HTML` の断片は、文字参照を戻して後段へ渡すこと
#[test]
fn html_to_markdown_decodes_fragment_without_tags_and_text() {
    let mut cb = InMemoryTextClipboard::with_text("").with_html(" A &amp; B ");

    assert_eq!(
        process_clipboard_pipeline_io(
            &mut cb,
            &[RefineMode::HtmlToMarkdown, RefineMode::Trim],
            &empty_ctx(),
        ),
        Ok(ClipboardProcessOutcome::Processed("A & B".to_string()))
    );
    assert_eq!(cb.text(), "A & B");
}

/// 変換結果が空の場合は、読み取ったままの断片を後段へ渡すようにすること
#[test]
fn html_to_markdown_passes_original_fragment_when_result_is_empty() {
    let mut cb = InMemoryTextClipboard::with_text("x").with_html("  <style>p{}</style>  ");

    assert_eq!(
        process_clipboard_pipeline_io(
            &mut cb,
            &[RefineMode::HtmlToMarkdown, RefineMode::Trim],
            &empty_ctx(),
        ),
        Ok(ClipboardProcessOutcome::Processed(
            "<style>p{}</style>".to_string()
        ))
    );
}

/// `CF_HTML` が無い場合はテキストを HTML ソースとして変換するようにすること
#[test]
fn html_to_markdown_falls_back_to_text() {
    let mut cb = InMemoryTextClipboard::with_text("<p><em>x</em></p>");

    assert_eq!(
        process_clipboard_pipeline_io(&mut cb, &[RefineMode::HtmlToMarkdown], &empty_ctx()),
        Ok(ClipboardProcessOutcome::Processed("*x*".to_string()))
    );
}

/// HTML 由来の変換結果が既存テキストと同じなら書き戻さないようにすること
#[test]
fn html_to_markdown_unchanged_when_result_matches_text() {
    let mut cb = InMemoryTextClipboard::with_text("hello").with_html("<span>hello</span>");

    assert_eq!(
        process_clipboard_pipeline_io(&mut cb, &[RefineMode::HtmlToMarkdown], &empty_ctx()),
        Ok(ClipboardProcessOutcome::Unchanged)
    );
    assert_eq!(cb.html(), Some("<span>hello</span>"));
}

/// 先頭以外の HTML→Markdown は `CF_HTML` を読まないようにすること
#[test]
fn html_to_markdown_reads_clipboard_html_only_at_head() {
    let mut cb = InMemoryTextClipboard::with_text("  <b>text</b>  ").with_html("<i>html</i>");

    assert_eq!(
        process_clipboard_pipeline_io(
            &mut cb,
            &[RefineMode::Trim, RefineMode::HtmlToMarkdown],
            &empty_ctx(),
        ),
        Ok(ClipboardProcessOutcome::Processed("**text**".to_string()))
    );
}

/// 入れ子が上限を超える HTML は `HtmlNestingTooDeep` になるようにすること
#[test]
fn html_to_markdown_reports_too_deep_nesting() {
    let depth = crate::consts::MAX_HTML_NESTING_DEPTH + 1;
    let html = format!("{}x{}", "<div>".repeat(depth), "</div>".repeat(depth));
    let mut cb = InMemoryTextClipboard::with_text("x").with_html(html);

    assert_eq!(
        process_clipboard_pipeline_io(&mut cb, &[RefineMode::HtmlToMarkdown], &empty_ctx()),
        Err(ClipboardProcessError::HtmlNestingTooDeep)
    );
    assert_eq!(cb.text(), "x");
}

/// プレーンテキストへ変換すると、テキストを変えずに `CF_HTML` を取り除くこと
#[test]
fn to_plain_text_removes_clipboard_html() {
    let mut cb = InMemoryTextClipboard::with_text("bold").with_html("<b>bold</b>");

    assert_eq!(
        process_clipboard_pipeline_io(&mut cb, &[RefineMode::ToPlainText], &empty_ctx()),
        Ok(ClipboardProcessOutcome::Processed("bold".to_string()))
    );
    assert_eq!(cb.text(), "bold");
    assert_eq!(cb.html(), None);
}

/// HTML 形式が無いテキストは書き戻さないこと
#[test]
fn to_plain_text_unchanged_without_html() {
    let mut cb = InMemoryTextClipboard::with_text("plain");

    assert_eq!(
        process_clipboard_pipeline_io(&mut cb, &[RefineMode::ToPlainText], &empty_ctx()),
        Ok(ClipboardProcessOutcome::Unchanged)
    );
}

/// パイプラインの途中にあっても、後段が変更しなければ `CF_HTML` を取り除くこと
#[test]
fn to_plain_text_in_pipeline_removes_html_when_later_modes_do_nothing() {
    let mut cb = InMemoryTextClipboard::with_text("x").with_html("<i>x</i>");

    assert_eq!(
        process_clipboard_pipeline_io(
            &mut cb,
            &[RefineMode::ToPlainText, RefineMode::Trim],
            &empty_ctx(),
        ),
        Ok(ClipboardProcessOutcome::Processed("x".to_string()))
    );
    assert_eq!(cb.html(), None);
}

/// HTML 形式が無く RTF だけが載っていても、書式を取り除くこと
#[test]
fn to_plain_text_removes_rtf_without_html() {
    let mut cb = InMemoryTextClipboard::with_text("bold").with_rtf(r"{\rtf1\b bold}");

    assert_eq!(
        process_clipboard_pipeline_io(&mut cb, &[RefineMode::ToPlainText], &empty_ctx()),
        Ok(ClipboardProcessOutcome::Processed("bold".to_string()))
    );
    assert_eq!(cb.text(), "bold");
    assert!(!cb.has_rich_format());
}

/// 最終段がリッチテキスト出力モードなら、その書き込みが優先されること
///
/// `ToPlainText` は前段にあっても効かず、`CF_HTML` が書き込まれる
#[test]
fn to_plain_text_before_rich_text_is_overridden_by_rich_text() {
    let mut cb = InMemoryTextClipboard::with_text("**x**").with_html("<i>old</i>");

    assert_eq!(
        process_clipboard_pipeline_io(
            &mut cb,
            &[RefineMode::ToPlainText, RefineMode::MarkdownToRichText],
            &empty_ctx(),
        ),
        Ok(ClipboardProcessOutcome::Processed("**x**".to_string()))
    );
    assert_eq!(cb.html(), Some("<p><strong>x</strong></p>"));
}

/// Markdown をリッチテキストとして書き込み、代替テキストに Markdown を残すようにすること
#[test]
fn markdown_to_rich_text_writes_html_with_markdown_alt() {
    let mut cb = InMemoryTextClipboard::with_text("**bold**");

    assert_eq!(
        process_clipboard_pipeline_io(&mut cb, &[RefineMode::MarkdownToRichText], &empty_ctx(),),
        Ok(ClipboardProcessOutcome::Processed("**bold**".to_string()))
    );
    assert_eq!(cb.text(), "**bold**");
    assert_eq!(cb.html(), Some("<p><strong>bold</strong></p>"));
}

/// 前段の加工結果をリッチテキストにするようにすること
#[test]
fn markdown_to_rich_text_applies_preceding_modes() {
    let mut cb = InMemoryTextClipboard::with_text(
        "A	B
1	2",
    );

    assert_eq!(
        process_clipboard_pipeline_io(
            &mut cb,
            &[RefineMode::ExcelToMarkdown, RefineMode::MarkdownToRichText],
            &empty_ctx(),
        ),
        Ok(ClipboardProcessOutcome::Processed(
            "| A | B |
|---|---|
| 1 | 2 |"
                .to_string()
        ))
    );
    let html = cb.html().expect("CF_HTML が書き込まれる");
    assert!(html.contains("<table border=\"1\""), "{html}");
    assert!(html.contains("<td>1</td>"), "{html}");
}

/// HTML→Markdown→リッチテキストの連鎖で `CF_HTML` を読み書きするようにすること
#[test]
fn html_to_markdown_then_rich_text_roundtrips() {
    let mut cb = InMemoryTextClipboard::with_text("x").with_html("<p><b>x</b></p>");

    assert_eq!(
        process_clipboard_pipeline_io(
            &mut cb,
            &[RefineMode::HtmlToMarkdown, RefineMode::MarkdownToRichText],
            &empty_ctx(),
        ),
        Ok(ClipboardProcessOutcome::Processed("**x**".to_string()))
    );
    assert_eq!(cb.html(), Some("<p><strong>x</strong></p>"));
}

/// リッチテキストの書き込み失敗時は `WriteFailed` を返すようにすること
#[test]
fn markdown_to_rich_text_write_failure() {
    let mut cb = InMemoryTextClipboard::with_text("**x**").fail_on_write();

    assert_eq!(
        process_clipboard_pipeline_io(&mut cb, &[RefineMode::MarkdownToRichText], &empty_ctx(),),
        Err(ClipboardProcessError::WriteFailed(
            "write failed".to_string()
        ))
    );
    assert_eq!(cb.html(), None);
}

/// Excel TSV 判定は空文字列を除外し、表形式と単一セルを TSV とみなすようにすること
#[test]
fn is_excel_tsv_detects_tabular_and_single_cell() {
    assert!(!is_excel_tsv(""));
    assert!(is_excel_tsv("A\tB\n1\t2"));
    assert!(is_excel_tsv("hello"));
}
