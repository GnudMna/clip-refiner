use htmd::HtmlToMarkdown;
use htmd::node::{Node, Tree};
use htmd::options::{BrStyle, BulletListMarker, HrStyle, Options};

use crate::consts::MAX_HTML_NESTING_DEPTH;

// ======================================================================
// 定数
// ======================================================================
/// Markdown へ変換せず本文ごと捨てる要素
///
/// `CF_HTML` の断片やページ全体のコピーに含まれる非表示要素を除く
const SKIPPED_TAGS: [&str; 8] = [
    "head", "link", "meta", "noscript", "script", "style", "template", "title",
];

/// HTML と判定する要素名 (廃止要素を含む)
const KNOWN_TAGS: [&str; 126] = [
    "a",
    "abbr",
    "acronym",
    "address",
    "area",
    "article",
    "aside",
    "audio",
    "b",
    "base",
    "bdi",
    "bdo",
    "big",
    "blockquote",
    "body",
    "br",
    "button",
    "canvas",
    "caption",
    "center",
    "cite",
    "code",
    "col",
    "colgroup",
    "data",
    "datalist",
    "dd",
    "del",
    "details",
    "dfn",
    "dialog",
    "dir",
    "div",
    "dl",
    "dt",
    "em",
    "embed",
    "fieldset",
    "figcaption",
    "figure",
    "font",
    "footer",
    "form",
    "frame",
    "frameset",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "head",
    "header",
    "hgroup",
    "hr",
    "html",
    "i",
    "iframe",
    "img",
    "input",
    "ins",
    "kbd",
    "label",
    "legend",
    "li",
    "link",
    "main",
    "map",
    "mark",
    "math",
    "menu",
    "meta",
    "meter",
    "nav",
    "nobr",
    "noframes",
    "noscript",
    "object",
    "ol",
    "optgroup",
    "option",
    "output",
    "p",
    "param",
    "picture",
    "pre",
    "progress",
    "q",
    "rp",
    "rt",
    "ruby",
    "s",
    "samp",
    "script",
    "search",
    "section",
    "select",
    "slot",
    "small",
    "source",
    "span",
    "strike",
    "strong",
    "style",
    "sub",
    "summary",
    "sup",
    "svg",
    "table",
    "tbody",
    "td",
    "template",
    "textarea",
    "tfoot",
    "th",
    "thead",
    "time",
    "title",
    "tr",
    "track",
    "tt",
    "u",
    "ul",
    "var",
    "video",
    "wbr",
];

/// 終了タグを持たない要素
const VOID_TAGS: [&str; 14] = [
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source",
    "track", "wbr",
];

/// 終了タグを省略でき、同種の開始で暗黙に閉じる要素
///
/// 入れ子にならないため深さに数えない
const OPTIONAL_END_TAGS: [&str; 16] = [
    "li", "p", "td", "th", "tr", "thead", "tbody", "tfoot", "dt", "dd", "option", "optgroup",
    "colgroup", "caption", "rt", "rp",
];

/// 内側の要素で `/>` が自己終了になる外部要素のルート
const FOREIGN_ROOT_TAGS: [&str; 2] = ["svg", "math"];

/// 中身をタグとして解釈しない要素
const RAW_TEXT_TAGS: [&str; 4] = ["script", "style", "textarea", "title"];

// ======================================================================
// 変換結果
// ======================================================================
/// HTML→Markdown 変換の結果
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum HtmlToMarkdownResult {
    /// 変換した Markdown
    Converted(String),
    /// HTML のタグで始まらないため変換しなかった
    NotHtml,
    /// 要素の入れ子が `MAX_HTML_NESTING_DEPTH` を超えたため変換しなかった
    TooDeep,
}

// ======================================================================
// HTML → Markdown
// ======================================================================
/// `HTML` を `Markdown` へ変換する
///
/// 見出し・段落・強調・リンク・画像・リスト・引用・コードブロック・表 (GFM) に対応する
/// `script` / `style` などの非表示要素は出力しない
/// タグで始まらないテキストは、改行や Markdown 記号を壊さないよう変換しない
///
/// # Arguments
/// * `html` - 変換対象の HTML (断片またはページ全体)
///
/// # Returns
/// * `HtmlToMarkdownResult` - 変換結果、または変換しなかった理由
pub(crate) fn html_to_markdown(html: &str) -> HtmlToMarkdownResult {
    if !looks_like_html(html) {
        return HtmlToMarkdownResult::NotHtml;
    }
    convert_html(html)
}

/// クリップボードの HTML 形式 (`CF_HTML`) の断片を `Markdown` へ変換する
///
/// 断片は文字から始まることがあるため、タグが途中にあるだけでも変換する
/// タグを含まない断片は変換しない
///
/// # Arguments
/// * `html` - 変換対象の `CF_HTML` 断片
///
/// # Returns
/// * `HtmlToMarkdownResult` - 変換結果、または変換しなかった理由
pub(crate) fn clipboard_html_to_markdown(html: &str) -> HtmlToMarkdownResult {
    if !contains_tag(html) {
        return HtmlToMarkdownResult::NotHtml;
    }
    convert_html(html)
}

/// タグを含まない HTML 断片の文字参照 (`&amp;` など) を元の文字へ戻す
///
/// 空白と改行は維持する
///
/// # Arguments
/// * `html` - `contains_tag` が `false` の HTML 断片
///
/// # Returns
/// * `Option<String>` - 復元した文字列。パースに失敗した場合は `None`
pub(crate) fn decode_tagless_fragment(html: &str) -> Option<String> {
    // `textarea` の中身は文字参照だけが解釈される。開始タグ直後の改行は捨てられるため 1 つ足す
    // パーサは CR を LF に正規化するため、文字参照にして渡す
    let html = html.replace('\r', "&#13;");
    let tree = HtmlToMarkdown::new()
        .html_to_tree(&format!("<textarea>\n{html}</textarea>"))
        .ok()?;
    let node = tree.root().find(|node| node.text().is_some())?;
    node.text().map(|text| text.to_string())
}

/// `<名前` / `</名前` / `<!` を含むか判定する
pub(crate) fn contains_tag(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.windows(2).enumerate().any(|(i, pair)| {
        if pair[0] != b'<' {
            return false;
        }
        match pair[1] {
            b'!' => true,
            b'/' => bytes.get(i + 2).is_some_and(u8::is_ascii_alphabetic),
            next => next.is_ascii_alphabetic(),
        }
    })
}

/// HTML と判定した入力をパースして `Markdown` へ変換する
fn convert_html(html: &str) -> HtmlToMarkdownResult {
    // パース時間は入れ子の深さに対して二乗で増えるため、パース前に文字列走査で弾く
    if scan_exceeds_nesting_depth(html, MAX_HTML_NESTING_DEPTH) {
        tracing::debug!("HTML の入れ子が上限を超えているためスキップ (html_to_markdown)");
        return HtmlToMarkdownResult::TooDeep;
    }

    let converter = HtmlToMarkdown::builder()
        .options(markdown_options())
        .skip_tags(SKIPPED_TAGS.to_vec())
        .build();

    let tree = match converter.html_to_tree(html) {
        Ok(tree) => tree,
        Err(e) => {
            tracing::debug!("HTML のパースに失敗 (html_to_markdown): {}", e);
            return HtmlToMarkdownResult::NotHtml;
        }
    };

    // 変換器の DOM 走査は再帰のため、走査前に深さを検査する
    if exceeds_nesting_depth(&tree, MAX_HTML_NESTING_DEPTH) {
        tracing::debug!("HTML の入れ子が上限を超えているためスキップ (html_to_markdown)");
        return HtmlToMarkdownResult::TooDeep;
    }

    match converter.convert(&tree) {
        Ok(markdown) => HtmlToMarkdownResult::Converted(markdown.trim().to_string()),
        Err(e) => {
            tracing::debug!("HTML の変換に失敗 (html_to_markdown): {}", e);
            HtmlToMarkdownResult::NotHtml
        }
    }
}

/// 先頭が既知の要素のタグか文書型宣言であるかを判定する (前置の空白・BOM・コメントは読み飛ばす)
///
/// 文中にタグを含むだけの Markdown やコードは、変換すると改行や記号が壊れるため HTML とみなさない
fn looks_like_html(text: &str) -> bool {
    let mut rest = text
        .trim_start_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
        .as_bytes();
    while rest.starts_with(b"<!--") {
        rest = rest[find_after(rest, 4, b"-->")..].trim_ascii_start();
    }
    match rest {
        [b'<', b'!', name @ ..] => name
            .get(..7)
            .is_some_and(|head| head.eq_ignore_ascii_case(b"doctype")),
        [b'<', b'/', name @ ..] | [b'<', name @ ..] => is_known_tag(name),
        _ => false,
    }
}

/// 先頭が既知の要素名で、直後がタグ名の区切りであるか判定する
fn is_known_tag(bytes: &[u8]) -> bool {
    let len = bytes
        .iter()
        .take_while(|b| b.is_ascii_alphanumeric())
        .count();
    let (name, rest) = bytes.split_at(len);
    let delimited = rest
        .first()
        .is_some_and(|&b| b == b'>' || b == b'/' || b.is_ascii_whitespace());
    delimited
        && KNOWN_TAGS
            .iter()
            .any(|tag| name.eq_ignore_ascii_case(tag.as_bytes()))
}

/// 変換で使う Markdown の記法
///
/// 行末空白は保存先で消えやすいため、改行はバックスラッシュで表す
fn markdown_options() -> Options {
    Options {
        hr_style: HrStyle::Dashes,
        br_style: BrStyle::Backslash,
        bullet_list_marker: BulletListMarker::Dash,
        ul_bullet_spacing: 1,
        ol_number_spacing: 1,
        ..Options::default()
    }
}

/// パース前に、開きタグの積み上げ数が `limit` を超えるか判定する
///
/// 空要素・終了タグ省略可の要素・生テキスト要素は数えず、対応する開きタグのない
/// 終了タグは無視する。外部要素 (SVG・MathML) の内側の `/>` は自己終了として数えない
/// 終了タグ省略可の要素を使ってパーサが深い木を作る入力は数えきれず、その場合はパース時間を
/// 守れない。スタック枯渇はパース後の検査で防ぐ
/// 走査は入力長に線形で、積み上げが `limit` を超えた時点で打ち切る
///
/// # Arguments
/// * `html` - 検査対象の HTML
/// * `limit` - 許容する入れ子の最大深さ
///
/// # Returns
/// * `bool` - 上限を超える場合は `true`
fn scan_exceeds_nesting_depth(html: &str, limit: usize) -> bool {
    let bytes = html.as_bytes();
    let mut open: Vec<String> = Vec::new();
    let mut i = 0;
    while let Some(offset) = bytes[i..].iter().position(|&b| b == b'<') {
        i += offset + 1;
        let Some(&next) = bytes.get(i) else { break };
        if next == b'!' {
            i = if bytes[i..].starts_with(b"!--") {
                find_after(bytes, i + 3, b"-->")
            } else {
                find_after(bytes, i, b">")
            };
            continue;
        }
        let closing = next == b'/';
        let name_start = if closing { i + 1 } else { i };
        let name_len = bytes[name_start.min(bytes.len())..]
            .iter()
            .take_while(|b| b.is_ascii_alphanumeric())
            .count();
        if name_len == 0 || !bytes[name_start].is_ascii_alphabetic() {
            continue;
        }
        let name = html[name_start..name_start + name_len].to_ascii_lowercase();
        let (end, self_closed) = skip_tag_end(bytes, name_start + name_len);
        i = end;
        // 外部要素 (SVG・MathML) の `/>` は自己終了として扱われる。HTML 要素の `<div/>` は開きタグ
        let foreign = FOREIGN_ROOT_TAGS.contains(&name.as_str())
            || open.iter().any(|n| FOREIGN_ROOT_TAGS.contains(&n.as_str()));
        if !closing && self_closed && foreign {
            continue;
        }
        if closing {
            if let Some(pos) = open.iter().rposition(|n| *n == name) {
                open.truncate(pos);
            }
            continue;
        }
        if RAW_TEXT_TAGS.contains(&name.as_str()) {
            i = find_after(bytes, i, format!("</{name}").as_bytes());
        } else if !VOID_TAGS.contains(&name.as_str()) && !OPTIONAL_END_TAGS.contains(&name.as_str())
        {
            open.push(name);
            if open.len() > limit {
                return true;
            }
        }
    }
    false
}

/// `needle` を (大文字小文字を区別せず) 探し、直後の位置を返す。無ければ入力末尾
fn find_after(bytes: &[u8], from: usize, needle: &[u8]) -> usize {
    let from = from.min(bytes.len());
    bytes[from..]
        .windows(needle.len())
        .position(|w| w.eq_ignore_ascii_case(needle))
        .map_or(bytes.len(), |p| from + p + needle.len())
}

/// タグ内の属性を読み飛ばし、`>` の直後の位置と `/>` で終わったかを返す
///
/// `>` が無ければ入力末尾を返す。`=` の直後に現れる引用符だけを属性値の開始として扱う
fn skip_tag_end(bytes: &[u8], from: usize) -> (usize, bool) {
    let mut i = from;
    let mut prev = 0u8;
    while let Some(&b) = bytes.get(i) {
        match b {
            b'>' => return (i + 1, prev == b'/'),
            b'"' | b'\'' if prev == b'=' => {
                i = bytes[i + 1..]
                    .iter()
                    .position(|&c| c == b)
                    .map_or(bytes.len(), |p| i + 1 + p);
                prev = b;
            }
            _ if b.is_ascii_whitespace() => {}
            _ => prev = b,
        }
        i += 1;
    }
    (bytes.len(), false)
}

/// DOM の深さが `limit` を超えるか判定する
///
/// スタック枯渇を避けるため、明示的なスタックで反復的に走査する
fn exceeds_nesting_depth(tree: &Tree, limit: usize) -> bool {
    let mut stack: Vec<(Node<'_>, usize)> = vec![(tree.root(), 0)];
    while let Some((node, depth)) = stack.pop() {
        if depth > limit {
            return true;
        }
        let mut child = node.first_child();
        while let Some(current) = child {
            child = current.next_sibling();
            stack.push((current, depth + 1));
        }
    }
    false
}

// ======================================================================
// テスト
// ======================================================================
#[cfg(test)]
mod tests {
    use std::borrow::Cow;

    use super::*;

    /// 変換しなかった場合は元の文字列を返す形で `html_to_markdown` を呼び出す
    fn html_to_markdown_text(html: &str) -> Cow<'_, str> {
        match html_to_markdown(html) {
            HtmlToMarkdownResult::Converted(markdown) if markdown != html => Cow::Owned(markdown),
            _ => Cow::Borrowed(html),
        }
    }

    /// 見出し・強調・リンクを Markdown へ変換できるようにすること
    #[test]
    fn converts_inline_and_heading() {
        let html = r#"<h2>Title</h2><p><strong>bold</strong> and <em>em</em> <a href="https://example.com/">link</a></p>"#;
        assert_eq!(
            html_to_markdown_text(html),
            "## Title\n\n**bold** and *em* [link](https://example.com/)"
        );
    }

    /// 箇条書きと番号付きリストを変換できるようにすること
    #[test]
    fn converts_lists() {
        let html = "<ul><li>a</li><li>b</li></ul><ol><li>one</li><li>two</li></ol>";
        assert_eq!(html_to_markdown_text(html), "- a\n- b\n\n1. one\n2. two");
    }

    /// `<br>` で改行した行頭の記号は、箇条書き・見出し・番号付きリストにならないようエスケープすること
    #[test]
    fn escapes_markers_after_line_break() {
        for (marker, expected) in [("- b", r"\- b"), ("# b", r"\# b"), ("1. b", r"1\. b")] {
            for separator in ["", " ", "\n"] {
                let html = format!("<p>a<br>{separator}{marker}</p>");
                assert_eq!(
                    html_to_markdown_text(&html),
                    format!("a\\\n{expected}"),
                    "{html:?}"
                );
            }
        }
    }

    /// 表を GFM の表へ変換できるようにすること
    #[test]
    fn converts_table() {
        let html = "<table><thead><tr><th>A</th><th>B</th></tr></thead>\
                    <tbody><tr><td>1</td><td>2</td></tr></tbody></table>";
        let markdown = html_to_markdown_text(html);
        assert!(markdown.contains("| A | B |"), "{markdown}");
        assert!(markdown.contains("| 1 | 2 |"), "{markdown}");
    }

    /// コードブロックをフェンス付きで変換できるようにすること
    #[test]
    fn converts_code_block() {
        let html = "<pre><code class=\"language-rust\">fn main() {}\n</code></pre>";
        assert_eq!(html_to_markdown_text(html), "```rust\nfn main() {}\n```");
    }

    /// `script` / `style` / `head` の中身を出力しないようにすること
    #[test]
    fn skips_invisible_elements() {
        let html = "<html><head><title>t</title><style>p{color:red}</style></head>\
                    <body><script>alert(1)</script><p>visible</p></body></html>";
        assert_eq!(html_to_markdown_text(html), "visible");
    }

    /// ブラウザがコピーする `CF_HTML` 断片の装飾を除いて変換できるようにすること
    #[test]
    fn converts_browser_fragment() {
        let html = "<meta charset='utf-8'><span style=\"color: rgb(0, 0, 0);\">Hello </span>\
                    <b style=\"font-weight: 700;\">world</b>";
        assert_eq!(html_to_markdown_text(html), "Hello **world**");
    }

    /// タグを含まないテキストは変換しないようにすること
    #[test]
    fn leaves_plain_text() {
        for text in ["plain *text* with_underscore", "a < b && c > d", "1 <2"] {
            assert_eq!(html_to_markdown(text), HtmlToMarkdownResult::NotHtml);
            assert_eq!(html_to_markdown_text(text), text);
        }
    }

    /// 型引数を含むコードは HTML とみなさず変換しないこと
    #[test]
    fn leaves_code_with_type_parameters() {
        for text in [
            "Vec<String> と Option<T> を使う",
            "Vec<Option<u8>>",
            "List<Object> と Array<Map>",
            "impl<I> Trait<S> for Foo<P>",
            "HashMap<K, V>::new()",
            "連絡先は <user@example.com>、詳細は <https://example.com/>",
            "<user@example.com> 宛て",
        ] {
            assert_eq!(
                html_to_markdown(text),
                HtmlToMarkdownResult::NotHtml,
                "{text}"
            );
        }
    }

    /// タグを途中に含むだけの Markdown やコードは変換しないこと
    #[test]
    fn leaves_text_with_embedded_tags() {
        for text in [
            "# 見出し\n\n- *項目*<br>次の行\n- `Vec<String>` と `<div>`",
            "fn f() -> Vec<String> {\n    // <br> を置換\n}",
            "if a<b && c>d {}",
            "`<p>x</p>` の書き方",
            "<!-- メモ -->\n# 見出し<br>",
        ] {
            assert_eq!(
                html_to_markdown(text),
                HtmlToMarkdownResult::NotHtml,
                "{text}"
            );
        }
    }

    /// 前置の空白・BOM・コメントを読み飛ばして判定すること
    #[test]
    fn converts_html_after_leading_comment() {
        let html = "\u{feff}\n <!--StartFragment--> <p>x</p>";
        assert_eq!(html_to_markdown_text(html), "x");
    }

    /// 大文字表記の HTML も変換すること
    #[test]
    fn converts_uppercase_html() {
        assert_eq!(html_to_markdown_text("<P><B>x</B></P>"), "**x**");
        assert_eq!(html_to_markdown_text("<!DOCTYPE html><P>x"), "x");
    }

    /// タグのない断片は、空白を維持して文字参照だけを戻すこと
    #[test]
    fn decodes_tagless_fragment() {
        assert_eq!(
            decode_tagless_fragment("\n  a &amp; b &lt;p&gt;\n\nc < d ").as_deref(),
            Some("\n  a & b <p>\n\nc < d ")
        );
        // CRLF と単独の CR も変えないこと
        assert_eq!(
            decode_tagless_fragment("\r\na &amp;\r\nb\rc\r\n").as_deref(),
            Some("\r\na &\r\nb\rc\r\n")
        );
    }

    /// 入れ子が上限を超える HTML は変換しないようにすること
    #[test]
    fn rejects_too_deep_nesting() {
        let depth = MAX_HTML_NESTING_DEPTH + 1;
        let html = format!("{}x{}", "<div>".repeat(depth), "</div>".repeat(depth));
        assert_eq!(html_to_markdown(&html), HtmlToMarkdownResult::TooDeep);
    }

    /// 深い入れ子をパースせずに弾き、短時間で返すこと
    #[test]
    fn rejects_deep_nesting_quickly_before_parsing() {
        let started = std::time::Instant::now();
        for html in [
            "<div>".repeat(200_000),
            "<ul><li>".repeat(100_000),
            "<div></b>".repeat(100_000),
        ] {
            assert_eq!(html_to_markdown(&html), HtmlToMarkdownResult::TooDeep);
        }
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
    }

    /// 終了タグを省略した平坦なリストは入れ子として数えないこと
    #[test]
    fn flat_unclosed_items_are_not_deep() {
        let html = format!("<ul>{}</ul>", "<li>a".repeat(5_000));
        assert!(matches!(
            html_to_markdown(&html),
            HtmlToMarkdownResult::Converted(_)
        ));
    }

    /// SVG 内に並ぶ自己終了タグを入れ子として数えないこと
    #[test]
    fn svg_self_closing_elements_are_not_deep() {
        let html = format!(
            "<p>a</p><svg>{}</svg>",
            "<path d=\"M0 0\"/>".repeat(MAX_HTML_NESTING_DEPTH + 44)
        );
        assert!(matches!(
            html_to_markdown(&html),
            HtmlToMarkdownResult::Converted(_)
        ));
    }

    /// HTML 要素の `<div/>` は開きタグとして数え、深い入れ子を弾くこと
    #[test]
    fn html_self_closing_div_counts_as_open() {
        let html = "<div/>".repeat(MAX_HTML_NESTING_DEPTH + 1);
        assert_eq!(html_to_markdown(&html), HtmlToMarkdownResult::TooDeep);
    }

    /// 上限付近の入れ子を Windows の既定スタック (1 MiB) 内で変換できるようにすること
    #[test]
    fn converts_nesting_near_limit_within_default_stack() {
        // 文書 → html → body → div 群 → b → テキストの深さが上限ちょうどになる
        let divs = MAX_HTML_NESTING_DEPTH - 4;
        let html = format!("{}<b>x</b>{}", "<div>".repeat(divs), "</div>".repeat(divs));
        let result = std::thread::Builder::new()
            .stack_size(1024 * 1024)
            .spawn(move || html_to_markdown(&html))
            .expect("スレッド生成に失敗")
            .join()
            .expect("変換スレッドが異常終了");
        assert_eq!(result, HtmlToMarkdownResult::Converted("**x**".to_string()));
    }
}
