use std::borrow::Cow;
use std::path::Path;

// ======================================================================
// ベースネーム抽出
// ======================================================================
/// パスからベースネーム(ファイル名またはディレクトリ名)を抽出する
///
/// 複数行の入力に対応しており、各行をパスとして処理する
/// 引用符で囲まれたパスも解析可能で、1 行に並ぶ場合はそれぞれから抽出する
///
/// # Arguments
/// * `text` - パスを含む文字列(複数行可)
///
/// # Returns
/// * `Cow<'_, str>` - ベースネームが抽出されたテキスト。変更がない行はそのまま維持される
pub fn extract_basename(text: &str) -> Cow<'_, str> {
    super::utils::process_lines(text, |line| {
        extract_line_basenames(line, str::to_owned).map(Cow::Owned)
    })
}

/// パスからベースネームを抽出し、ダブルクォーテーションで囲んで返す
///
/// 複数行の入力に対応しており、抽出結果を引用符("...")で囲む
///
/// # Arguments
/// * `text` - パスを含む文字列(複数行可)
///
/// # Returns
/// * `Cow<'_, str>` - ベースネームが抽出(引用符付き)されたテキスト
pub fn extract_basename_quoted(text: &str) -> Cow<'_, str> {
    super::utils::process_lines(text, |line| {
        extract_line_basenames(line, |name| format!("\"{name}\"")).map(Cow::Owned)
    })
}

// ======================================================================
// パス引用符操作
// ======================================================================
/// 行の前後にあるダブルクォーテーションを削除する
///
/// 入力がパスらしい形式であり、かつ引用符で囲まれている場合にのみ削除を行う
/// 1 行に `"C:\a" "C:\b"` のように並ぶ場合は、それぞれの囲みを削除する
/// 複数行の入力に対応している
///
/// # Arguments
/// * `text` - パスを含む文字列(複数行可)
///
/// # Returns
/// * `Cow<'_, str>` - 引用符が削除されたテキスト
pub fn remove_path_quotes(text: &str) -> Cow<'_, str> {
    super::utils::process_lines(text, |line| {
        map_quoted_list(line.trim(), |inner| {
            is_path_like_raw(inner).then(|| inner.to_owned())
        })
        .map(|body| Cow::Owned(with_surrounding_whitespace(line, &body)))
    })
}

/// 行の前後にダブルクォーテーションを付与する
///
/// 入力がパスらしい形式であり、かつ引用符で囲まれていない場合にのみ付与を行う
/// 複数行の入力に対応している
///
/// # Arguments
/// * `text` - パスを含む文字列(複数行可)
///
/// # Returns
/// * `Cow<'_, str>` - 引用符が付与されたテキスト
pub fn add_path_quotes(text: &str) -> Cow<'_, str> {
    super::utils::process_lines(text, |line| {
        let trimmed = line.trim();
        if !(trimmed.is_empty() || trimmed.starts_with('"') && trimmed.ends_with('"'))
            && is_path_like_raw(trimmed)
        {
            let quoted = format!("\"{trimmed}\"");
            return Some(Cow::Owned(with_surrounding_whitespace(line, &quoted)));
        }
        None
    })
}

// ======================================================================
// パス区切り文字変換
// ======================================================================
/// パス内のバックスラッシュをスラッシュに変換する
///
/// Windows形式のパス区切り文字をUnix/Web形式に変換する
/// 複数行の入力に対応している
///
/// # Arguments
/// * `text` - パスを含む文字列(複数行可)
///
/// # Returns
/// * `Cow<'_, str>` - スラッシュ区切りに変換されたテキスト
pub fn convert_to_forward_slash(text: &str) -> Cow<'_, str> {
    convert_separators(text, '\\', "/")
}

/// パス内のスラッシュをバックスラッシュに変換する
///
/// Unix 形式のパス区切り文字を Windows 形式に変換する
/// 複数行の入力に対応している
///
/// # Arguments
/// * `text` - パスを含む文字列(複数行可)
///
/// # Returns
/// * `Cow<'_, str>` - バックスラッシュ区切りに変換されたテキスト
pub fn convert_to_backslash(text: &str) -> Cow<'_, str> {
    convert_separators(text, '/', "\\")
}

/// パスらしい行の区切り文字を置き換える
///
/// 行頭のインデントと行末の空白は変換せず維持する
///
/// # Arguments
/// * `text` - パスを含む文字列(複数行可)
/// * `from` - 置き換える区切り文字
/// * `to` - 置き換え後の区切り文字
///
/// # Returns
/// * `Cow<'_, str>` - 区切り文字が置き換えられたテキスト。変更がない場合は元のテキスト
fn convert_separators<'a>(text: &'a str, from: char, to: &str) -> Cow<'a, str> {
    super::utils::process_lines(text, |line| {
        let body = line.trim();
        // 引用符で囲まれている場合は囲みを除いた内容で判定し、囲みは維持する
        let (quote, inner) = match body.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
            Some(inner) => ("\"", inner),
            None => ("", body),
        };
        if inner.is_empty() || !is_path_like_raw(inner) {
            return None;
        }
        let converted = inner.replace(from, to);
        if converted == inner {
            return None;
        }
        let converted = format!("{quote}{converted}{quote}");
        Some(Cow::Owned(with_surrounding_whitespace(line, &converted)))
    })
}

/// 行頭のインデントと行末の空白を維持したまま、本文だけを差し替える
///
/// # Arguments
/// * `line` - 元の1行
/// * `body` - `line` の前後の空白を除いた部分と置き換える文字列
///
/// # Returns
/// * `String` - 元の前後の空白で `body` を挟んだ文字列
fn with_surrounding_whitespace(line: &str, body: &str) -> String {
    let start = line.len() - line.trim_start().len();
    let end = line.trim_end().len();
    format!("{}{body}{}", &line[..start], &line[end..])
}

// ======================================================================
// パス判定ユーティリティ
// ======================================================================
/// 入力がパスらしい形式か判定する(簡易版)
///
/// 先頭が次のいずれかの場合のみパスとみなす。区切り文字を含むだけの文字列は
/// パスとみなさない(URL・`and/or`・`TCP/IP` などの通常の文章を壊さないため)
/// * Windowsドライブレター(例: `C:\`, `D:/`)
/// * `/` または `\` (ルート・UNC `\\server\share` を含む)
/// * `./` `../` `.\` `..\` (相対パス)
///
/// ただし次の場合はコードのコメントとみなし、パスとみなさない
/// * `/*` で始まる
/// * `//` `\\` で始まり、サーバー名 (次の区切り文字まで) が空か空白を含む
///   (`// comment` `/// doc` など)
///
/// # Arguments
/// * `text` - 判定対象の文字列
///
/// # Returns
/// * `bool` - パスらしい場合は `true`、そうでない場合は `false`
fn is_path_like_raw(text: &str) -> bool {
    let b = text.as_bytes();
    let is_sep = |c: u8| c == b'/' || c == b'\\';

    // ルート・UNC (コメントは除く)
    if b.first().is_some_and(|&c| is_sep(c)) {
        return !is_code_comment(text);
    }
    // Windowsドライブレター: 先頭が ASCII アルファベット1文字 + ':' + パス区切り文字
    // 例: C:\ や D:/ はパスだが、12:00:00 や key: value などは除外する
    if b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && is_sep(b[2]) {
        return true;
    }
    // 相対パス: ./ ../ (区切りは / と \ のどちらも可)
    let rest = text.strip_prefix("..").or_else(|| text.strip_prefix('.'));
    rest.and_then(|r| r.as_bytes().first())
        .is_some_and(|&c| is_sep(c))
}

/// 区切り文字で始まる文字列がコードのコメントか判定する
///
/// # Arguments
/// * `text` - 判定対象の文字列
///
/// # Returns
/// * `bool` - `/*` で始まる場合と、`//` `\\` に続くサーバー名が空か空白を含む場合は `true`
fn is_code_comment(text: &str) -> bool {
    if text.starts_with("/*") {
        return true;
    }
    text.strip_prefix("//")
        .or_else(|| text.strip_prefix("\\\\"))
        .is_some_and(|rest| {
            let server = rest.split(['/', '\\']).next().unwrap_or(rest);
            server.is_empty() || server.contains(char::is_whitespace)
        })
}

/// 空白で区切られた引用符付き文字列の並びを、要素ごとに置き換える
///
/// 置き換えない要素は囲みごと維持し、要素間の空白も維持する
///
/// # Arguments
/// * `body` - 前後の空白を除いた 1 行
/// * `replace` - 囲みを除いた内容を受け取り、置き換える場合は置き換え後の文字列を返す関数
///
/// # Returns
/// * `Option<String>` - 1 要素でも置き換えた場合は置き換え後の文字列。引用符付き文字列の並びでない場合や、置き換えがない場合は `None`
fn map_quoted_list(body: &str, replace: impl Fn(&str) -> Option<String>) -> Option<String> {
    let mut output = String::with_capacity(body.len());
    let mut replaced = false;
    let mut rest = body;
    loop {
        let (inner, after) = rest.strip_prefix('"')?.split_once('"')?;
        if let Some(value) = replace(inner) {
            output.push_str(&value);
            replaced = true;
        } else {
            output.push_str(&rest[..inner.len() + 2]);
        }
        if after.is_empty() {
            return replaced.then_some(output);
        }
        rest = after.trim_start();
        let separator = &after[..after.len() - rest.len()];
        if separator.is_empty() {
            return None;
        }
        output.push_str(separator);
    }
}

/// 1 行からベースネームを抽出する
///
/// # Arguments
/// * `line` - 処理対象の1行
/// * `format` - 抽出したベースネームを出力の形にする関数
///
/// # Returns
/// * `Option<String>` - 抽出できた場合は置き換え後の行、パスがない場合は `None`
fn extract_line_basenames(line: &str, format: impl Fn(&str) -> String) -> Option<String> {
    let basename = |path: &str| {
        if !is_path_like_raw(path) {
            return None;
        }
        Path::new(path)
            .file_name()
            .map(|name| format(&name.to_string_lossy()))
    };
    let trimmed = line.trim();
    if trimmed.starts_with('"') {
        map_quoted_list(trimmed, basename)
    } else {
        basename(trimmed)
    }
}

// ======================================================================
// テスト
// ======================================================================
#[cfg(test)]
mod tests {
    use super::*;

    /// 複数行からのベースネーム抽出できるようにすること
    #[test]
    fn test_extract_basename_multiline() {
        let input = "\"C:\\Program Files (x86)\"\n\"C:\\ProgramData\"\n\"C:\\Program Files\"";
        let expected = "Program Files (x86)\nProgramData\nProgram Files";
        assert_eq!(extract_basename(input), expected);
    }

    /// パスと非パスが混在する場合のベースネーム抽出できるようにすること
    #[test]
    fn test_extract_basename_mixed() {
        let input = "C:\\foo\\bar.txt\nNot a path\n/tmp/test.log";
        let expected = "bar.txt\nNot a path\ntest.log";
        assert_eq!(extract_basename(input), expected);
    }

    /// パスの引用符削除できるようにすること
    #[test]
    fn test_remove_path_quotes() {
        let input = "\"C:\\foo\\bar.txt\"\n\"Not a path\"\nD:\\data";
        let expected = "C:\\foo\\bar.txt\n\"Not a path\"\nD:\\data";
        assert_eq!(remove_path_quotes(input), expected);
    }

    /// 1 行に並ぶ引用符付きパスは、それぞれの引用符を削除すること
    #[test]
    fn test_remove_path_quotes_multiple_in_line() {
        assert_eq!(
            remove_path_quotes("  \"C:\\a\" \"C:\\b c\"\t\"/tmp/x\" \r\n"),
            "  C:\\a C:\\b c\t/tmp/x \r\n"
        );
        // パスでない要素は囲みを残す
        assert_eq!(remove_path_quotes("\"C:\\a\" \"memo\""), "C:\\a \"memo\"");
        // 引用符付き文字列の並びでない行は変更しない
        for input in [
            "\"C:\\a\" and \"C:\\b\"",
            "\"C:\\a\"\"C:\\b\"",
            "\"C:\\a\" \"C:\\b",
        ] {
            assert!(
                matches!(remove_path_quotes(input), Cow::Borrowed(_)),
                "{input}"
            );
        }
    }

    /// 1 行に並ぶ引用符付きパスは、それぞれのベースネームを抽出すること
    #[test]
    fn test_extract_basename_multiple_in_line() {
        let input = "\"C:\\x\\a.txt\" \"/tmp/b\" \"memo\"";
        assert_eq!(extract_basename(input), "a.txt b \"memo\"");
        assert_eq!(extract_basename_quoted(input), "\"a.txt\" \"b\" \"memo\"");
        assert!(matches!(
            extract_basename("\"C:\\a\" and \"C:\\b\""),
            Cow::Borrowed(_)
        ));
    }

    /// パスへの引用符付与できるようにすること
    #[test]
    fn test_add_path_quotes() {
        let input = "C:\\foo\\bar.txt\n\"Already quoted\"\nE:\\work";
        let expected = "\"C:\\foo\\bar.txt\"\n\"Already quoted\"\n\"E:\\work\"";
        assert_eq!(add_path_quotes(input), expected);
    }

    /// 引用符の付与で行頭のインデントと行末の空白を維持すること
    #[test]
    fn test_add_path_quotes_preserves_whitespace() {
        let input = "  C:\\foo\t\n\t/tmp/x";
        let expected = "  \"C:\\foo\"\t\n\t\"/tmp/x\"";
        assert_eq!(add_path_quotes(input), expected);
    }

    /// 引用符の除去で行頭のインデントと行末の空白を維持すること
    #[test]
    fn test_remove_path_quotes_preserves_whitespace() {
        let input = "  \"C:\\foo\"\t\n\t\"/tmp/x\"";
        let expected = "  C:\\foo\t\n\t/tmp/x";
        assert_eq!(remove_path_quotes(input), expected);
    }

    /// CRLF と LF が混在していても行ごとに引用符を付与すること
    #[test]
    fn test_add_path_quotes_mixed_line_endings() {
        let input = "C:\\a\r\nfoo\nC:\\b";
        let expected = "\"C:\\a\"\r\nfoo\n\"C:\\b\"";
        assert_eq!(add_path_quotes(input), expected);
    }

    /// スラッシュ区切りへの変換できるようにすること
    #[test]
    fn test_convert_to_forward_slash() {
        let input = "C:\\Users\\Test\\file.txt";
        let expected = "C:/Users/Test/file.txt";
        assert_eq!(convert_to_forward_slash(input), expected);
    }

    /// 複数行のスラッシュ区切り変換できるようにすること
    #[test]
    fn test_convert_to_forward_slash_multiline() {
        let input = "C:\\foo\\bar.txt\nD:\\data\\test.log";
        let expected = "C:/foo/bar.txt\nD:/data/test.log";
        assert_eq!(convert_to_forward_slash(input), expected);
    }

    /// 既にスラッシュ区切りの場合は変更しないようにすること
    #[test]
    fn test_convert_to_forward_slash_already_slash() {
        let input = "/usr/local/bin";
        let result = convert_to_forward_slash(input);
        assert!(matches!(result, Cow::Borrowed(_)));
        assert_eq!(result, input);
    }

    /// バックスラッシュ区切りへの変換できるようにすること
    #[test]
    fn test_convert_to_backslash() {
        let input = "/usr/local/bin";
        let expected = "\\usr\\local\\bin";
        assert_eq!(convert_to_backslash(input), expected);
    }

    /// 複数行のバックスラッシュ区切り変換できるようにすること
    #[test]
    fn test_convert_to_backslash_multiline() {
        let input = "/home/user/file.txt\n/tmp/test.log";
        let expected = "\\home\\user\\file.txt\n\\tmp\\test.log";
        assert_eq!(convert_to_backslash(input), expected);
    }

    /// 既にバックスラッシュ区切りの場合は変更しないようにすること
    #[test]
    fn test_convert_to_backslash_already_backslash() {
        let input = "C:\\Windows\\System32";
        let result = convert_to_backslash(input);
        assert!(matches!(result, Cow::Borrowed(_)));
        assert_eq!(result, input);
    }

    /// 引用符付きパスも囲みを維持して区切り文字を変換すること
    #[test]
    fn test_convert_quoted_paths() {
        assert_eq!(
            convert_to_forward_slash("\"C:\\Users\\x.txt\""),
            "\"C:/Users/x.txt\""
        );
        assert_eq!(
            convert_to_backslash("  \"/usr/bin\"\t\n\"C:/a b/c\""),
            "  \"\\usr\\bin\"\t\n\"C:\\a b\\c\""
        );
        // 囲みの中身がパスでなければ変更しない
        assert!(matches!(
            convert_to_backslash("\"and/or\""),
            Cow::Borrowed(_)
        ));
        assert!(matches!(convert_to_backslash("\"\""), Cow::Borrowed(_)));
    }

    /// 異なる種類のパスが混在する場合の変換できるようにすること
    #[test]
    fn test_convert_mixed_content() {
        let input = "C:\\foo\\bar.txt\nNot a path\nD:\\data";
        let expected = "C:/foo/bar.txt\nNot a path\nD:/data";
        assert_eq!(convert_to_forward_slash(input), expected);
    }

    /// スペースを含むパスからのベースネーム抽出できるようにすること
    #[test]
    fn test_extract_basename_spaces() {
        let input = "C:\\Program Files\\My App\\app.exe";
        assert_eq!(extract_basename(input), "app.exe");
    }

    /// 相対パスからのベースネーム抽出できるようにすること
    #[test]
    fn test_extract_basename_relative() {
        let input = "./foo/bar/baz.txt";
        assert_eq!(extract_basename(input), "baz.txt");
    }

    /// URL を各パス変換で変更しないようにすること
    #[test]
    fn test_url_is_not_converted() {
        let input = "https://example.com/a/b?x=1";
        assert!(matches!(convert_to_backslash(input), Cow::Borrowed(_)));
        assert!(matches!(convert_to_forward_slash(input), Cow::Borrowed(_)));
        assert!(matches!(add_path_quotes(input), Cow::Borrowed(_)));
        assert!(matches!(extract_basename(input), Cow::Borrowed(_)));
    }

    /// 区切り文字を含む通常の文章を各パス変換で変更しないようにすること
    #[test]
    fn test_prose_with_slash_is_not_converted() {
        for input in ["TCP/IP and/or UDP", "and/or", "foo/bar.txt", "a\\b"] {
            assert!(
                matches!(convert_to_backslash(input), Cow::Borrowed(_)),
                "{input}"
            );
            assert!(
                matches!(convert_to_forward_slash(input), Cow::Borrowed(_)),
                "{input}"
            );
            assert!(
                matches!(add_path_quotes(input), Cow::Borrowed(_)),
                "{input}"
            );
        }
    }

    /// 行頭のインデントと行末の空白を維持して変換すること
    #[test]
    fn test_convert_preserves_surrounding_whitespace() {
        assert_eq!(
            convert_to_backslash("  /usr/bin\n\t/tmp/x  \r\n"),
            "  \\usr\\bin\n\t\\tmp\\x  \r\n"
        );
        assert_eq!(
            convert_to_forward_slash("    C:\\a\\b\n  \\\\server\\share"),
            "    C:/a/b\n  //server/share"
        );
        // 変更がない場合はインデントがあっても Borrowed を返す
        assert!(matches!(
            convert_to_backslash("  C:\\a\\b"),
            Cow::Borrowed(_)
        ));
    }

    /// コードのコメントは変換しないこと
    #[test]
    fn test_comment_like_line_is_not_converted() {
        for input in [
            "// comment here",
            "  // comment",
            "//",
            "\\\\ comment",
            "/* comment */",
            "  /** doc */",
            "/*comment*/",
            "/// doc",
            "///",
            "//! module doc",
            "////////",
            "//TODO: a/b",
        ] {
            assert!(
                matches!(convert_to_backslash(input), Cow::Borrowed(_)),
                "{input}"
            );
            assert!(
                matches!(convert_to_forward_slash(input), Cow::Borrowed(_)),
                "{input}"
            );
            assert!(
                matches!(add_path_quotes(input), Cow::Borrowed(_)),
                "{input}"
            );
            assert!(
                matches!(extract_basename(input), Cow::Borrowed(_)),
                "{input}"
            );
        }
        // サーバー名より後ろの空白は UNC のまま扱う
        assert_eq!(
            convert_to_forward_slash("\\\\server\\My Share"),
            "//server/My Share"
        );
        // 直後が空白でない `//server/share` は UNC として変換する
        assert_eq!(convert_to_backslash("//server/share"), "\\\\server\\share");
    }

    /// ルート・UNC・相対パスをパスとして変換すること
    #[test]
    fn test_root_unc_and_relative_paths_are_converted() {
        assert_eq!(convert_to_backslash("/usr/bin"), "\\usr\\bin");
        assert_eq!(convert_to_backslash("./a/b"), ".\\a\\b");
        assert_eq!(convert_to_backslash("../a/b"), "..\\a\\b");
        assert_eq!(
            convert_to_forward_slash("\\\\server\\share\\f"),
            "//server/share/f"
        );
        assert_eq!(convert_to_forward_slash(".\\a\\b"), "./a/b");
        assert_eq!(
            add_path_quotes("\\\\server\\share"),
            "\"\\\\server\\share\""
        );
    }
}
