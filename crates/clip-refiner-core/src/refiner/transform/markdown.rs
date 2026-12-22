use std::borrow::Cow;
use std::fmt::Write;

use pulldown_cmark::{Options, Parser, html};

use crate::consts::MAX_TABLE_CELLS;
use crate::security::is_within_parser_limit;

// ======================================================================
// Markdown → HTML
// ======================================================================
/// `Markdown` を `HTML` へ変換する
///
/// 入力されたMarkdownテキストを解析し、HTML形式の文字列に変換する
/// テーブル、脚注、取り消し線、タスクリスト、スマートパンクチュエーションなどの拡張機能をサポートしている
///
/// # Arguments
/// * `text` - 変換対象のMarkdownテキスト
///
/// # Returns
/// * `Cow<'_, str>` - 変換後のHTML文字列。変更がない場合や入力がパーサの上限を超える場合は元の文字列への参照を返す
pub fn markdown_to_html(text: &str) -> Cow<'_, str> {
    if !is_within_parser_limit(text) {
        tracing::debug!("Markdown 入力が上限を超えているためスキップ (markdown_to_html)");
        return Cow::Borrowed(text);
    }

    let mut options = Options::empty();
    options.insert(Options::ENABLE_TABLES);
    options.insert(Options::ENABLE_FOOTNOTES);
    options.insert(Options::ENABLE_STRIKETHROUGH);
    options.insert(Options::ENABLE_TASKLISTS);
    options.insert(Options::ENABLE_SMART_PUNCTUATION);

    let parser = Parser::new_ext(text, options);
    let mut html_output = String::new();
    html::push_html(&mut html_output, parser);
    let result = html_output.trim().to_string();

    if result == text {
        Cow::Borrowed(text)
    } else {
        Cow::Owned(result)
    }
}

/// `Markdown` をリッチテキスト貼り付け向けの `HTML` へ変換する
///
/// Word / Outlook は罫線指定のない表を枠なしで表示するため、表に罫線と余白を付ける
///
/// # Arguments
/// * `text` - 変換対象のMarkdownテキスト
///
/// # Returns
/// * `String` - `CF_HTML` の断片として書き込む HTML
pub(crate) fn markdown_to_rich_text_html(text: &str) -> String {
    markdown_to_html(text).replace(
        "<table>",
        r#"<table border="1" cellpadding="4" style="border-collapse: collapse;">"#,
    )
}

// ======================================================================
// Excel → Markdown 変換
// ======================================================================
/// 表のセルを Markdown 用にエスケープする
///
/// 改行は `<br>` に置換する。文字としての `<br>` は `&lt;br>` にし、`&lt;br>` のような文字列は `&` を重ねる。`|` は `\|` にし、直前に連続するバックスラッシュは
/// GFM で `\\` が先に読まれるため重ねてエスケープする (`a\|b` → `a\\\|b`)
fn escape_table_cell(cell: &str) -> String {
    let mut result = String::with_capacity(cell.len());
    // 直前に連続するバックスラッシュの数
    let mut backslashes = 0;
    let mut chars = cell.char_indices().peekable();

    while let Some((idx, ch)) = chars.next() {
        match ch {
            // 文字としての `<br>` は改行に化けないよう `<` をエスケープする
            '<' if br_tag_len(&cell[idx..]).is_some() => {
                result.push_str("&lt;");
                backslashes = 0;
            }
            // `&lt;br>` などの文字列は、エスケープ済みと区別できるよう `&` を重ねる
            '&' if br_entity_amps(&cell[idx..]).is_some() => {
                result.push_str("&amp;");
                backslashes = 0;
            }
            '\r' => {
                // `\r\n` は 1 つの改行として扱う
                if chars.peek().map(|&(_, c)| c) == Some('\n') {
                    chars.next();
                }
                result.push_str("<br>");
                backslashes = 0;
            }
            '\n' => {
                result.push_str("<br>");
                backslashes = 0;
            }
            '|' => {
                result.extend(std::iter::repeat_n('\\', backslashes));
                result.push_str("\\|");
                backslashes = 0;
            }
            '\\' => {
                result.push('\\');
                backslashes += 1;
            }
            _ => {
                result.push(ch);
                backslashes = 0;
            }
        }
    }

    result
}

/// Excel(TSV)形式のテキストをMarkdownの表形式へ変換する
///
/// タブ区切り(TSV)のテキストを解析し、Markdownのテーブル形式に変換する
/// セル内の改行は `<br>` タグに置換され、パイプ記号(`|`)はエスケープされる
/// 1行目はヘッダーとして扱う
///
/// # Arguments
/// * `text` - 変換対象のTSVテキスト
///
/// # Returns
/// * `Cow<'_, str>` - 変換後のMarkdownテーブル文字列。読み取れるレコードが無い場合 (空入力など) は元の文字列を返す
pub fn excel_to_markdown_table(text: &str) -> Cow<'_, str> {
    let records = parse_excel_records(text);
    // 改行だけの入力は表にしない
    if records.iter().all(|r| r.len() == 1 && r[0].is_empty()) {
        return Cow::Borrowed(text);
    }

    let max_cols = records.iter().map(Vec::len).max().unwrap_or(0);
    if max_cols == 0 {
        return Cow::Borrowed(text);
    }
    if !is_within_table_cell_limit(records.len(), max_cols) {
        tracing::debug!("表のセル数が上限を超えているためスキップ (excel_to_markdown_table)");
        return Cow::Borrowed(text);
    }

    let mut markdown = String::new();

    // 1行目をヘッダー行として出力
    let header_row = &records[0];
    markdown.push('|');
    for i in 0..max_cols {
        let cell = header_row.get(i).map_or("", |c| c.trim());
        let processed = escape_table_cell(cell);
        let _ = write!(markdown, " {processed} |");
    }
    markdown.push('\n');

    // 区切り行(`|---|`)を出力
    markdown.push('|');
    for _ in 0..max_cols {
        markdown.push_str("---|");
    }
    markdown.push('\n');

    // 2行目以降をデータ行として出力
    for record in records.iter().skip(1) {
        markdown.push('|');
        for i in 0..max_cols {
            let cell = record.get(i).map_or("", |c| c.trim());
            let processed = escape_table_cell(cell);
            let _ = write!(markdown, " {processed} |");
        }
        markdown.push('\n');
    }

    let result = markdown.trim().to_string();
    if result == text {
        Cow::Borrowed(text)
    } else {
        Cow::Owned(result)
    }
}

/// Excel のコピー形式 (TSV) をレコードとセルに分ける
///
/// Excel は改行・タブ・`"` を含むセルだけを `"` で囲み、中の `"` を `""` にする
/// 先頭が `"` でも、閉じ引用符の直後がタブ・改行・終端でなければ囲みとみなさず、`"` を含めた値として読む
/// 空行は 1 列の空セルのレコードとして残す (1 列の範囲の空セルで行がずれないようにする)
///
/// # Arguments
/// * `text` - 分割する対象の TSV テキスト
///
/// # Returns
/// * `Vec<Vec<String>>` - レコードごとのセルの一覧
fn parse_excel_records(text: &str) -> Vec<Vec<String>> {
    let bytes = text.as_bytes();
    let mut records: Vec<Vec<String>> = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut i = 0;

    while i < bytes.len() {
        // フィールドを 1 つ読む
        let (field, next) = read_quoted_field(text, i).unwrap_or_else(|| {
            let end = bytes[i..]
                .iter()
                .position(|&b| matches!(b, b'\t' | b'\n' | b'\r'))
                .map_or(bytes.len(), |p| i + p);
            (text[i..end].to_string(), end)
        });
        row.push(field);
        i = next;

        // フィールドの後ろ: タブなら同じ行が続き、改行か終端ならレコードを閉じる
        match bytes.get(i) {
            Some(b'\t') => {
                i += 1;
                if i == bytes.len() {
                    row.push(String::new());
                }
                continue;
            }
            Some(b'\r') if bytes.get(i + 1) == Some(&b'\n') => i += 2,
            Some(_) => i += 1,
            None => {}
        }
        records.push(std::mem::take(&mut row));
    }
    if !row.is_empty() {
        records.push(row);
    }
    records
}

/// `start` から始まる `"` で囲んだセルを読む
///
/// # Arguments
/// * `text` - TSV テキスト全体
/// * `start` - セルの先頭のバイト位置
///
/// # Returns
/// * `Option<(String, usize)>` - (引用符を外した値, 閉じ引用符の次のバイト位置)
///   囲みとみなせない場合 (先頭が `"` でない・閉じていない・閉じ引用符の直後がタブ・改行・終端でない) は `None`
fn read_quoted_field(text: &str, start: usize) -> Option<(String, usize)> {
    let bytes = text.as_bytes();
    if bytes.get(start) != Some(&b'"') {
        return None;
    }
    let mut value = String::new();
    let mut seg_start = start + 1;
    let mut j = seg_start;
    while j < bytes.len() {
        if bytes[j] != b'"' {
            j += 1;
            continue;
        }
        value.push_str(&text[seg_start..j]);
        match bytes.get(j + 1) {
            // `""` はエスケープした引用符
            Some(b'"') => {
                value.push('"');
                j += 2;
                seg_start = j;
            }
            None | Some(b'\t' | b'\n' | b'\r') => return Some((value, j + 1)),
            Some(_) => return None,
        }
    }
    None
}

// ======================================================================
// Markdown → Excel 変換
// ======================================================================
/// Markdownの表形式テキストをExcel(TSV)形式へ変換する
///
/// 見出し行の直後に区切り行 (`|---|`) が続く塊だけを表とみなし、タブ区切り(TSV)に変換する (GFM と同じ)
/// 表は `|` を含まない行で終わる。表以外の行はそのまま残す
/// セル内の `<br>` (`<br/>`・`<br />` を含む) は改行に戻し、エスケープされたパイプ (`\|`) は復元する
/// インラインコード内の `|` も列の区切りとする (GFM と同じ)。コードフェンス内の行は表として読まない
///
/// # Arguments
/// * `text` - 変換対象のMarkdownテーブル文字列
///
/// # Returns
/// * `Cow<'_, str>` - 変換後のTSV文字列。表が無い場合 (`|` を含むだけの文など) は元の文字列を返す
pub fn markdown_table_to_excel(text: &str) -> Cow<'_, str> {
    let lines: Vec<(&str, &str)> = text.split_inclusive('\n').map(split_line_ending).collect();
    let mut output = String::with_capacity(text.len());
    let mut found_table = false;
    let mut i = 0;
    // 開いているコードフェンス (フェンス文字, 長さ)。中の行は表とみなさない
    let mut fence: Option<(char, usize)> = None;

    while let Some(&(line, ending)) = lines.get(i) {
        if let Some(open) = fence {
            if is_closing_fence(line, open) {
                fence = None;
            }
            output.push_str(line);
            output.push_str(ending);
            i += 1;
            continue;
        }
        if let Some(open) = opening_fence(line) {
            fence = Some(open);
            output.push_str(line);
            output.push_str(ending);
            i += 1;
            continue;
        }

        let Some(header) = table_header(line, lines.get(i + 1).map(|&(next, _)| next)) else {
            output.push_str(line);
            output.push_str(ending);
            i += 1;
            continue;
        };

        // 見出し行と区切り行の後は `|` を含む行をデータ行として読む
        let mut rows = vec![header];
        let mut last_ending = lines.get(i + 1).map_or("", |&(_, e)| e);
        i += 2;
        while let Some(&(row, row_ending)) = lines
            .get(i)
            .filter(|(row, _)| row.contains('|') && opening_fence(row).is_none())
        {
            rows.push(split_table_row(row));
            last_ending = row_ending;
            i += 1;
        }

        // 行の区切りは見出し行の改行コード、表の直後の改行は最終行のものをそのまま残す
        let Some(tsv) = table_rows_to_tsv(&rows, ending) else {
            return Cow::Borrowed(text);
        };
        output.push_str(&tsv);
        output.push_str(last_ending);
        found_table = true;
    }

    if found_table {
        Cow::Owned(output)
    } else {
        Cow::Borrowed(text)
    }
}

/// コードフェンスの開始行なら (フェンス文字, 長さ) を返す
///
/// 先頭に 3 つまでの空白を許し、`` ` `` または `~` が 3 つ以上続く行を開始とみなす。
/// `` ` `` のフェンスは info string に `` ` `` を含めない (GFM と同じ)
fn opening_fence(line: &str) -> Option<(char, usize)> {
    let (ch, len, rest) = fence_run(line)?;
    (ch != '`' || !rest.contains('`')).then_some((ch, len))
}

/// `open` で開いたコードフェンスを閉じる行か判定する
///
/// 同じフェンス文字が開始以上の長さで続き、後ろが空白だけの行を終了とみなす
fn is_closing_fence(line: &str, open: (char, usize)) -> bool {
    fence_run(line)
        .is_some_and(|(ch, len, rest)| ch == open.0 && len >= open.1 && rest.trim().is_empty())
}

/// 行頭 (3 つまでの空白の後) のフェンス文字の連なりを (文字, 長さ, 残り) に分ける
fn fence_run(line: &str) -> Option<(char, usize, &str)> {
    let indent = line.bytes().take_while(|&b| b == b' ').count();
    if indent > 3 {
        return None;
    }
    let body = &line[indent..];
    let ch = body.chars().next().filter(|&c| c == '`' || c == '~')?;
    let len = body.chars().take_while(|&c| c == ch).count();
    (len >= 3).then(|| (ch, len, &body[len..]))
}

/// 1 行を本文と末尾の改行 (`\n` / `\r\n` / なし) に分ける
fn split_line_ending(line: &str) -> (&str, &str) {
    let Some(content) = line.strip_suffix('\n') else {
        return (line, "");
    };
    let content = content.strip_suffix('\r').unwrap_or(content);
    (content, &line[content.len()..])
}

/// 表の見出し行なら、そのセルを返す
///
/// 次の行が見出し行と同じ列数の区切り行である場合だけ表の見出しとみなす
fn table_header(line: &str, next: Option<&str>) -> Option<Vec<String>> {
    let next = next?;
    if !line.contains('|') || !next.contains('|') {
        return None;
    }
    let header = split_table_row(line);
    let separator = split_table_row(next);
    (header.len() == separator.len() && is_separator_row(&separator)).then_some(header)
}

/// 出力する表のセル数 (行数×列数) が上限以内か判定する
fn is_within_table_cell_limit(rows: usize, cols: usize) -> bool {
    rows.checked_mul(cols)
        .is_some_and(|cells| cells <= MAX_TABLE_CELLS)
}

/// 表の行 (区切り行を除く) を TSV に組み立てる
///
/// 列数は表の中で最も多い行に合わせ、足りないセルは空にする。行の区切りには `eol` を使い、末尾には付けない
/// 書き込みに失敗した場合・セル数が上限を超える場合は `None` を返す
fn table_rows_to_tsv(rows: &[Vec<String>], eol: &str) -> Option<String> {
    let max_cols = rows.iter().map(Vec::len).max().unwrap_or(0);
    if !is_within_table_cell_limit(rows.len(), max_cols) {
        tracing::debug!("表のセル数が上限を超えているためスキップ (markdown_table_to_excel)");
        return None;
    }
    let mut records = Vec::with_capacity(rows.len());

    for row in rows {
        let mut writer = csv::WriterBuilder::new()
            .delimiter(b'\t')
            .has_headers(false)
            .from_writer(Vec::new());
        let cells: Vec<String> = (0..max_cols)
            .map(|i| {
                row.get(i)
                    .map_or_else(String::new, |cell| unescape_table_cell(cell))
            })
            .collect();
        if let Err(e) = writer.write_record(&cells) {
            tracing::debug!(
                "TSV レコードの書き込みに失敗 (markdown_table_to_excel): {}",
                e
            );
            return None;
        }
        let bytes = match writer.into_inner() {
            Ok(bytes) => bytes,
            Err(e) => {
                tracing::debug!(
                    "TSV ライターのフラッシュに失敗 (markdown_table_to_excel): {}",
                    e
                );
                return None;
            }
        };
        let record = String::from_utf8(bytes).ok()?;
        records.push(record.strip_suffix('\n').unwrap_or(&record).to_string());
    }

    Some(records.join(eol))
}

/// パイプ区切りのテーブル行をセルに分割する
///
/// 行頭・行末の区切りの `|` はセルに含めない。`\|` はエスケープとして `|` に戻す。GFM と同じく、インラインコード内の `|` も区切りとみなす
fn split_table_row(line: &str) -> Vec<String> {
    let line = line.trim();
    let line = line.strip_prefix('|').unwrap_or(line);

    let chars: Vec<char> = line.chars().collect();
    let mut cells = Vec::new();
    let mut current = String::new();
    let mut i = 0;

    while let Some(&ch) = chars.get(i) {
        if ch == '\\' {
            // 連続するバックスラッシュはまとめて読み進める (1 文字ごとに数え直して二乗の時間になるのを防ぐ)
            let run = chars[i..].iter().take_while(|&&c| c == '\\').count();
            i += run;
            if chars.get(i) == Some(&'|') {
                // `|` 直前のバックスラッシュ列: 奇数個なら `|` はエスケープ済み、偶数個なら区切り
                current.extend(std::iter::repeat_n('\\', run / 2));
                if run % 2 == 1 {
                    current.push('|');
                    i += 1;
                }
            } else {
                current.extend(std::iter::repeat_n('\\', run));
            }
        } else if ch == '|' {
            cells.push(std::mem::take(&mut current));
            i += 1;
        } else {
            current.push(ch);
            i += 1;
        }
    }
    // 行末の区切りの後の空文字列はセルにしない。行末の `\|` は区切りではないため、走査前には取り除かない
    if !current.is_empty() || cells.is_empty() {
        cells.push(current);
    }

    cells
}

/// 区切り行 (`|---|`, `|:---:|` など) かどうかを判定する
///
/// 全セルが `-` を含む必要がある。空セルだけの行 (`|  |  |`) はデータ行として残す
fn is_separator_row(cells: &[String]) -> bool {
    cells.iter().all(|cell| {
        let trimmed = cell.trim();
        trimmed.contains('-')
            && trimmed
                .chars()
                .all(|ch| ch == '-' || ch == ':' || ch.is_whitespace())
    })
}

/// セル内の `<br>` を改行に戻し、文字としての `<br>` のエスケープを外す (`\|` は `split_table_row` で復元済み)
///
/// `<br/>`・`<br />`・`<BR>` のような表記揺れも改行とみなす。
/// `&lt;br>` は文字の `<br>` に、`&amp;lt;br>` は `&lt;br>` に戻す (`escape_table_cell` の逆)
fn unescape_table_cell(cell: &str) -> String {
    let cell = cell.trim();
    let mut result = String::with_capacity(cell.len());
    let mut rest = cell;

    while let Some(pos) = rest.find(['<', '&']) {
        result.push_str(&rest[..pos]);
        let tail = &rest[pos..];
        if let Some(len) = br_tag_len(tail) {
            result.push('\n');
            rest = &tail[len..];
        } else if let Some(amps) = br_entity_amps(tail) {
            if amps == 0 {
                // `&lt;` → `<`
                result.push('<');
                rest = &tail["&lt;".len()..];
            } else {
                // `&amp;` を 1 つ外す
                result.push('&');
                rest = &tail["&amp;".len()..];
            }
        } else {
            let ch_len = tail.chars().next().map_or(1, char::len_utf8);
            result.push_str(&tail[..ch_len]);
            rest = &tail[ch_len..];
        }
    }
    result.push_str(rest);

    result
}

/// `&` で始まる文字列が `&` + `amp;` の繰り返し + `lt;` + `br>` の形なら、`amp;` の繰り返し数を返す
///
/// 文字の `<br>` を `&lt;br>` とエスケープした表記と、その `&` を重ねたものを見分けるために使う
fn br_entity_amps(text: &str) -> Option<usize> {
    let mut rest = text.strip_prefix('&')?;
    let mut amps = 0;
    while let Some(next) = rest.strip_prefix("amp;") {
        rest = next;
        amps += 1;
    }
    br_name_len(rest.strip_prefix("lt;")?)?;
    Some(amps)
}

/// 先頭が `<br>` タグ (`<br/>`・`<br />` を含み、大文字小文字を区別しない) ならその長さを返す
fn br_tag_len(text: &str) -> Option<usize> {
    br_name_len(text.strip_prefix('<')?).map(|len| len + 1)
}

/// `<` の直後が `br>` (`br/>`・`br />` を含み、大文字小文字を区別しない) ならその長さを返す
fn br_name_len(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    if !bytes
        .get(..2)
        .is_some_and(|name| name.eq_ignore_ascii_case(b"br"))
    {
        return None;
    }
    let mut i = 2;
    while bytes.get(i).is_some_and(u8::is_ascii_whitespace) {
        i += 1;
    }
    if bytes.get(i) == Some(&b'/') {
        i += 1;
    }
    (bytes.get(i) == Some(&b'>')).then_some(i + 1)
}

#[cfg(test)]
mod tests;
