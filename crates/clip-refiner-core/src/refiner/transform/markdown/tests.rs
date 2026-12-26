use super::*;

/// 見出しと太字の基本的な Markdown→HTML 変換できるようにすること
#[test]
fn test_markdown_to_html_basic() {
    let input = "# Header\n**bold**";
    let output = markdown_to_html(input);
    assert!(output.contains("<h1>Header</h1>"));
}

/// 太字・斜体の変換できるようにすること
#[test]
fn test_markdown_to_html_inline() {
    let output = markdown_to_html("**bold** and *italic*");
    assert!(output.contains("<strong>bold</strong>"));
    assert!(output.contains("<em>italic</em>"));
}

/// 取り消し線 (`ENABLE_STRIKETHROUGH`) を変換できるようにすること
#[test]
fn test_markdown_to_html_strikethrough() {
    let output = markdown_to_html("~~strike~~");
    assert!(output.contains("<del>strike</del>"));
}

/// `--` や引用符などの記号を置き換えないこと
#[test]
fn test_markdown_to_html_keeps_ascii_punctuation() {
    let input = r#"--dry-run --- "a" 'b' ..."#;
    assert_eq!(markdown_to_html(input), format!("<p>{input}</p>"));
}

/// テーブル (`ENABLE_TABLES`) を変換できるようにすること
#[test]
fn test_markdown_to_html_table() {
    let input = "| A | B |\n|---|---|\n| 1 | 2 |";
    let output = markdown_to_html(input);
    assert!(output.contains("<table>"));
    assert!(output.contains("<th>"));
    assert!(output.contains("<td>"));
}

/// リッチテキスト向け HTML では表に罫線を付けるようにすること
#[test]
fn test_markdown_to_rich_text_html_adds_table_border() {
    let output = markdown_to_rich_text_html(
        "| A |
|---|
| 1 |",
    );
    assert!(
        output.starts_with(r#"<table border="1" cellpadding="4""#),
        "{output}"
    );
    assert!(!output.contains("<table>"));
}

/// セル数が上限を超える表は加工せず元の文字列を返すこと
#[test]
fn test_table_conversion_cell_limit() {
    // 1 行だけ列が極端に多く、行数×列数が上限を超える入力は加工しないこと
    let wide = "\t".repeat(MAX_TABLE_CELLS / 2);
    let tsv = format!("{wide}\n{wide}\n{wide}\n");
    assert!(matches!(excel_to_markdown_table(&tsv), Cow::Borrowed(_)));

    let cells = "|".repeat(MAX_TABLE_CELLS / 2);
    let md = format!("{cells}\n{cells}\n|a|\n|b|\n|c|\n");
    assert!(matches!(markdown_table_to_excel(&md), Cow::Borrowed(_)));
}

/// 上限以内の表は変換すること
#[test]
fn test_table_conversion_within_cell_limit() {
    assert_eq!(
        excel_to_markdown_table("a\tb\n1\t2"),
        "| a | b |\n|---|---|\n| 1 | 2 |"
    );
}

/// `excel_to_markdown_table`: 基本的な TSV 変換できるようにすること
#[test]
fn test_excel_to_markdown_table_basic() {
    let input = "Name\tAge\nAlice\t30\nBob\t25";
    let output = excel_to_markdown_table(input);
    assert!(output.contains("| Name | Age |"));
    assert!(output.contains("|---|---|"));
    assert!(output.contains("| Alice | 30 |"));
    assert!(output.contains("| Bob | 25 |"));
}

/// `excel_to_markdown_table`: セル内の `|` がエスケープされるようにすること
#[test]
fn test_excel_to_markdown_table_pipe_escape() {
    let input = "A|B\tC";
    let output = excel_to_markdown_table(input);
    assert!(output.contains("A\\|B"));
}

/// `excel_to_markdown_table`: `|` 直前のバックスラッシュも重ねてエスケープし、往復で元に戻ること
#[test]
fn test_excel_to_markdown_table_escapes_backslash_before_pipe() {
    let input = "a\\|b\tc\\\\|d\ne\\f\tg";
    let output = excel_to_markdown_table(input);
    // `\|` は `\\\|`、`\\|` は `\\\\\|` になり、`|` に続かない `\` はそのまま
    assert!(output.contains("a\\\\\\|b"));
    assert!(output.contains("c\\\\\\\\\\|d"));
    assert!(output.contains("e\\f"));
    // 往復で元のセル値に戻る
    assert_eq!(markdown_table_to_excel(&output), input);
}

/// `excel_to_markdown_table`: 空入力は元の文字列を返すようにすること
#[test]
fn test_excel_to_markdown_table_empty() {
    let input = "";
    assert_eq!(excel_to_markdown_table(input), input);
}

/// `excel_to_markdown_table`: ヘッダーのみ (データ行なし) も動作すること
#[test]
fn test_excel_to_markdown_table_header_only() {
    let input = "Col1\tCol2\tCol3";
    let output = excel_to_markdown_table(input);
    assert!(output.contains("| Col1 | Col2 | Col3 |"));
    assert!(output.contains("|---|---|---|"));
}

/// `excel_to_markdown_table`: 閉じ引用符の直後が区切りでないセルは引用符を残すこと
#[test]
fn test_excel_to_markdown_table_literal_quote() {
    assert_eq!(
        excel_to_markdown_table("山田\t\"至急\" 対応"),
        "| 山田 | \"至急\" 対応 |\n|---|---|"
    );
}

/// `excel_to_markdown_table`: 閉じていない引用符があっても表を 1 セルにまとめないこと
#[test]
fn test_excel_to_markdown_table_unclosed_quote() {
    assert_eq!(
        excel_to_markdown_table("\"abc\tdef\nghi\tjkl\nmno\tpqr"),
        "| \"abc | def |\n|---|---|\n| ghi | jkl |\n| mno | pqr |"
    );
}

/// `excel_to_markdown_table`: Excel が囲んだセルは改行を `<br>`、`""` を `"` にして読むこと
#[test]
fn test_excel_to_markdown_table_excel_quoted_cell() {
    assert_eq!(
        excel_to_markdown_table("a\t\"x\ny \"\"z\"\"\"\nb\tc"),
        "| a | x<br>y \"z\" |\n|---|---|\n| b | c |"
    );
}

/// `excel_to_markdown_table`: 1 列の範囲の空セルを空の行として残すこと
#[test]
fn test_excel_to_markdown_table_single_column_empty_cell() {
    assert_eq!(
        excel_to_markdown_table("見出し\r\nA\r\n\r\nB\r\n"),
        "| 見出し |\n|---|\n| A |\n|  |\n| B |"
    );
}

/// `markdown_table_to_excel`: 基本的な Markdown 表変換できるようにすること
#[test]
fn test_markdown_table_to_excel_basic() {
    let input = "| Name | Age |\n|---|---|\n| Alice | 30 |\n| Bob | 25 |";
    let output = markdown_table_to_excel(input);
    assert_eq!(output, "Name\tAge\nAlice\t30\nBob\t25");
}

/// `markdown_table_to_excel`: セル内の `\|` が復元されるようにすること
#[test]
fn test_markdown_table_to_excel_pipe_unescape() {
    let input = "| A\\|B | C |\n|---|---|\n| 1 | 2 |";
    let output = markdown_table_to_excel(input);
    assert_eq!(output, "A|B\tC\n1\t2");
}

/// `markdown_table_to_excel`: セル内の `<br>` が改行に戻るようにすること
#[test]
fn test_markdown_table_to_excel_br_to_newline() {
    let input = "| Col |\n|---|\n| a<br>b |";
    let output = markdown_table_to_excel(input);
    assert_eq!(output, "Col\n\"a\nb\"");
}

/// `markdown_table_to_excel`: `<br/>`・`<br />`・大文字の `<BR>` も改行に戻すようにすること
#[test]
fn test_markdown_table_to_excel_br_variants_to_newline() {
    let input = "| Col |\n|---|\n| a<br/>b<br />c<BR>d<Br  />e |";
    assert_eq!(markdown_table_to_excel(input), "Col\n\"a\nb\nc\nd\ne\"");

    // `<br` で始まる別のタグや閉じていないタグはそのまま残す
    let input = "| Col |\n|---|\n| <bra> <br <b>x |";
    assert_eq!(markdown_table_to_excel(input), "Col\n<bra> <br <b>x");
}

/// `markdown_table_to_excel`: インラインコード内の `|` も GFM と同じく列の区切りとみなすこと
#[test]
fn test_markdown_table_to_excel_splits_pipe_in_code_span() {
    // バッククォートが片側だけのセルがあっても列数がずれない
    let input = "| A | B |\n|---|---|\n| `a | b` |";
    assert_eq!(markdown_table_to_excel(input), "A\tB\n`a\tb`");

    // 列数は最も多い行に合わせる
    let input = "| Cmd | Note |\n|---|---|\n| `a | b` | x |";
    assert_eq!(markdown_table_to_excel(input), "Cmd\tNote\t\n`a\tb`\tx");
}

/// `markdown_table_to_excel`: コードフェンス内の表を変換せずそのまま残すこと
#[test]
fn test_markdown_table_to_excel_skips_fenced_code() {
    let fenced = "```\n| a | b |\n|---|---|\n| 1 | 2 |\n```";
    assert_eq!(markdown_table_to_excel(fenced), fenced);

    // フェンスの前後の表は変換し、`~~~` や長いフェンスも扱う
    let input =
        "| x |\n|---|\n| 1 |\n~~~~\n| a |\n|---|\n~~~\n| b |\n|---|\n~~~~\n| y |\n|---|\n| 2 |";
    assert_eq!(
        markdown_table_to_excel(input),
        "x\n1\n~~~~\n| a |\n|---|\n~~~\n| b |\n|---|\n~~~~\ny\n2"
    );
}

/// 文字としての `<br>` が往復で改行に化けないこと
#[test]
fn test_markdown_excel_roundtrip_literal_br() {
    for cell in [
        "a<br>b",
        "<BR/>",
        "&lt;br&gt;",
        "&lt;br>",
        "&amp;lt;br>",
        "x &lt;br /> y",
        "<b>",
    ] {
        let tsv = format!("H\n{cell}");
        let markdown = excel_to_markdown_table(&tsv);
        assert_eq!(markdown_table_to_excel(&markdown), tsv, "{markdown}");
    }
    // 文字の `<br>` は Markdown 上で `<br>` タグにならない
    assert_eq!(
        excel_to_markdown_table("H\na<br>b"),
        "| H |\n|---|\n| a&lt;br>b |"
    );
}

/// `markdown_table_to_excel`: インラインコード内の `\|` も `|` に戻すようにすること
#[test]
fn test_markdown_table_to_excel_unescapes_pipe_in_code_span() {
    let input = "| Cmd |\n|---|\n| `a \\| b` |";
    assert_eq!(markdown_table_to_excel(input), "Cmd\n`a | b`");
}

/// `markdown_table_to_excel`: 行末の `|` を省いた行でも、末尾のセルの `\|` を `|` に戻すこと
#[test]
fn test_markdown_table_to_excel_keeps_trailing_escaped_pipe() {
    // 行末の区切りを省いた見出し行・データ行
    let input = "a | b\\|\n---|---\nx | y\\|";
    assert_eq!(markdown_table_to_excel(input), "a\tb|\nx\ty|");
    // エスケープ済みの `|` の後に行末の区切りがある行
    let input = "| a |\n|---|\n| y\\||";
    assert_eq!(markdown_table_to_excel(input), "a\ny|");
    // 偶数個のバックスラッシュに続く行末の `|` は区切り
    let input = "| a |\n|---|\n| y\\\\|";
    assert_eq!(markdown_table_to_excel(input), "a\ny\\");
}

/// `markdown_table_to_excel`: バックスラッシュが長く続くセルでも短時間で終わり、内容を維持すること
#[test]
fn test_markdown_table_to_excel_long_backslash_run() {
    let run = "\\".repeat(200_000);
    let start = std::time::Instant::now();
    // 直後が `|` でなければそのまま残す
    assert_eq!(
        markdown_table_to_excel(&format!("| H |\n|---|\n| {run}x |")),
        format!("H\n{run}x")
    );
    // 直後が `|` なら半分に戻す (偶数個なので `|` は区切り)
    assert_eq!(
        markdown_table_to_excel(&format!("| H | I |\n|---|---|\n| {run}|x |")),
        format!("H\tI\n{}\tx", "\\".repeat(100_000))
    );
    assert!(start.elapsed() < std::time::Duration::from_secs(2));
}

/// `excel_to_markdown_table`: バッククォートと `|` を含むセルが往復で元に戻ること
#[test]
fn test_markdown_excel_roundtrip_backtick_pipe() {
    let tsv = "A\tB\n`a | b\tc` | d";
    let markdown = excel_to_markdown_table(tsv);
    assert_eq!(markdown_table_to_excel(&markdown), tsv);
}

/// `markdown_table_to_excel`: 中身が空の行を区切り行とみなさず残すようにすること
#[test]
fn test_markdown_table_to_excel_keeps_empty_row() {
    let input = "| A | B |\n|:---|---:|\n| 1 | 2 |\n|  |  |\n| 3 | 4 |";
    let output = markdown_table_to_excel(input);
    // 空行は空セルのみの TSV 行として位置を保つ
    assert_eq!(output, "A\tB\n1\t2\n\t\n3\t4");
}

/// `markdown_table_to_excel`: セルがすべて `-` の見出し・データ行を区切り行とみなさず残すようにすること
#[test]
fn test_markdown_table_to_excel_keeps_dash_only_rows() {
    let input = "| - | - |\n|---|---|\n| 1 | 2 |\n| - | :-: |";
    assert_eq!(markdown_table_to_excel(input), "-\t-\n1\t2\n-\t:-:");
}

/// `markdown_table_to_excel`: 表ごとに 2 行目の区切り行を読み飛ばすようにすること
#[test]
fn test_markdown_table_to_excel_skips_separator_per_table() {
    // 表の間の空行は残し、列数は表ごとにそろえる
    let input = "| A |\n|---|\n| 1 |\n\n| B | C |\n|---|---|\n| 2 |";
    assert_eq!(markdown_table_to_excel(input), "A\n1\n\nB\tC\n2\t");
}

/// `markdown_table_to_excel`: 表の前後にある表以外の行を消さずに残すこと
#[test]
fn test_markdown_table_to_excel_keeps_non_table_lines() {
    let input = "intro text\n| a | b |\n|---|---|\n| 1 | 2 |\noutro";
    assert_eq!(
        markdown_table_to_excel(input),
        "intro text\na\tb\n1\t2\noutro"
    );

    // 表以外の行は `"` やタブを含んでもそのまま残す
    let input = "say \"hi\"\tnow\n\n| a |\n|---|\n| 1 |";
    assert_eq!(markdown_table_to_excel(input), "say \"hi\"\tnow\n\na\n1");
}

/// `markdown_table_to_excel`: 区切り行の無い `|` を含む文は表とみなさず元の文字列を返すこと
#[test]
fn test_markdown_table_to_excel_ignores_pipe_without_separator() {
    // シェルのパイプ
    let input = "cat a | grep b";
    assert_eq!(markdown_table_to_excel(input), input);

    // 区切り行の無い表らしい行
    let input = "| a | b |\n| 1 | 2 |";
    assert_eq!(markdown_table_to_excel(input), input);

    // 区切り行の列数が見出し行と異なる
    let input = "| a | b |\n|---|\n| 1 | 2 |";
    assert_eq!(markdown_table_to_excel(input), input);

    // `|` を含まない区切り行 (見出しの下線や水平線)
    let input = "a | b\n---\nc";
    assert_eq!(markdown_table_to_excel(input), input);
}

/// `markdown_table_to_excel`: 改行コードと末尾の改行を保つこと
#[test]
fn test_markdown_table_to_excel_keeps_line_endings() {
    assert_eq!(
        markdown_table_to_excel("text\r\n\r\n| a | b |\r\n|---|---|\r\n| 1 | 2 |\r\nafter\r\n"),
        "text\r\n\r\na\tb\r\n1\t2\r\nafter\r\n"
    );
    // 表で終わる入力の末尾の改行
    assert_eq!(markdown_table_to_excel("| a |\n|---|\n| 1 |\n"), "a\n1\n");
    // 混在した改行はそのまま残す
    assert_eq!(
        markdown_table_to_excel("x\r\n| a |\n|---|\n| 1 |\ny"),
        "x\r\na\n1\ny"
    );
}

/// `markdown_table_to_excel`: 空入力は元の文字列を返すようにすること
#[test]
fn test_markdown_table_to_excel_empty() {
    let input = "";
    assert_eq!(markdown_table_to_excel(input), input);
}

/// `markdown_table_to_excel`: 表でないテキストは元の文字列を返すようにすること
#[test]
fn test_markdown_table_to_excel_non_table() {
    let input = "plain text";
    assert_eq!(markdown_table_to_excel(input), input);
}

/// `markdown_table_to_excel`: Excel→Markdown の往復変換が成立すること
#[test]
fn test_markdown_excel_roundtrip() {
    let tsv = "Name\tAge\nAlice\t30\nBob\t25";
    let markdown = excel_to_markdown_table(tsv);
    let back = markdown_table_to_excel(&markdown);
    assert_eq!(back, tsv);
}
