use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::fmt;
use std::ops::Range;

use serde::de::{DeserializeOwned, Deserializer, Error as _, MapAccess, SeqAccess, Visitor};
use serde::ser::{Error as _, Serialize, Serializer};
use serde_json::error::Category;
use serde_json::{Number, Value};

use super::exact_number::loses_digits_as_f64;
use super::utils::strip_bom;
use crate::refiner::{OrderedValue, ParseFailure};
use crate::security::is_within_parser_limit;

// ======================================================================
// JSON 整形
// ======================================================================
/// JSON文字列を整形(Pretty Print)する(キー順序ソート)
///
/// 入力されたJSON文字列を解析し、インデントを追加して読みやすい形式に整形する
/// オブジェクトのキーは辞書順に並べ替える
///
/// # Arguments
/// * `text` - 整形対象のJSON文字列
///
/// # Returns
/// * `Result<Cow<'_, str>, ParseFailure>` - 整形済みのJSON文字列。すでに整形済みの場合や入力がパーサの上限を超える場合は元の文字列を返す
///   パースに失敗した場合 (キーが重複している場合を含む) はその理由を返す
pub fn format_json(text: &str) -> Result<Cow<'_, str>, ParseFailure> {
    pretty_print::<Value>(text, "format_json")
}

/// JSON文字列を整形(Pretty Print)する(キー順序保持)
///
/// 入力されたJSON文字列を解析し、インデントを追加して読みやすい形式に整形する
/// 元のJSONに含まれるオブジェクトのキーの順序を可能な限り維持する
///
/// # Arguments
/// * `text` - 整形対象のJSON文字列
///
/// # Returns
/// * `Result<Cow<'_, str>, ParseFailure>` - 整形済みのJSON文字列。すでに整形済みの場合や入力がパーサの上限を超える場合は元の文字列を返す
///   パースに失敗した場合 (キーが重複している場合を含む) はその理由を返す
pub fn format_json_preserve_order(text: &str) -> Result<Cow<'_, str>, ParseFailure> {
    pretty_print::<OrderedValue>(text, "format_json_preserve_order")
}

/// JSON を読み取って整形し直す
///
/// 数値の表記は元のまま保つ。`serde_json` は指数部を `1E2` → `1e+2` のように正規化するため、
/// 正規化で変わる数値は読み取りの間だけ別の数値へ置き換え、整形後に元の表記へ戻す
///
/// # Arguments
/// * `text` - 整形対象の JSON 文字列
/// * `label` - ログに出す呼び出し元の関数名
///
/// # Returns
/// * `Result<Cow<'_, str>, ParseFailure>` - 整形済みの JSON 文字列。すでに整形済みの場合や入力がパーサの上限を超える場合は元の文字列
fn pretty_print<'a, T: DeserializeOwned + Serialize>(
    text: &'a str,
    label: &str,
) -> Result<Cow<'a, str>, ParseFailure> {
    if !is_within_parser_limit(text) {
        tracing::debug!("JSON 入力が上限を超えているためスキップ ({label})");
        return Ok(Cow::Borrowed(text));
    }

    let mask = ExponentMask::new(text);
    let source = mask.as_ref().map_or(text, |m| m.masked.as_str());
    let v: T = parse_json(source).inspect_err(|f| {
        tracing::debug!("JSON パースに失敗 ({label}): {f:?}");
    })?;

    match serde_json::to_string_pretty(&v) {
        Ok(pretty) => {
            let pretty = match &mask {
                Some(m) => m.restore(&pretty),
                None => pretty,
            };
            if pretty == text {
                Ok(Cow::Borrowed(text))
            } else {
                Ok(Cow::Owned(pretty))
            }
        }
        Err(e) => {
            tracing::debug!("JSON シリアライズに失敗 ({label}): {e}");
            Err(ParseFailure::UnrepresentableValue)
        }
    }
}

// ======================================================================
// 数値の指数表記の保持
// ======================================================================
/// 文字列リテラルの外にある数値トークンの範囲を、出現順に返す
///
/// # Arguments
/// * `text` - JSON 文字列
///
/// # Returns
/// * `Vec<Range<usize>>` - 数値トークンのバイト範囲
fn number_spans(text: &str) -> Vec<Range<usize>> {
    let bytes = text.as_bytes();
    let mut spans = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => {
                i += 1;
                while i < bytes.len() && bytes[i] != b'"' {
                    // 直後の 1 文字 (`\"` など) を読み飛ばす
                    i += if bytes[i] == b'\\' { 2 } else { 1 };
                }
                i += 1;
            }
            b'-' | b'0'..=b'9' => {
                let start = i;
                while i < bytes.len()
                    && matches!(bytes[i], b'0'..=b'9' | b'+' | b'-' | b'.' | b'e' | b'E')
                {
                    i += 1;
                }
                spans.push(start..i);
            }
            _ => i += 1,
        }
    }
    spans
}

/// `serde_json` が指数部を書き換える数値か
///
/// `E` は `e` に、符号のない指数は `+` 付きに変わる
/// JSON の数値として不正な表記 (`01E5` など) は、置き換えると正しい数値に化けるため対象外とする
fn exponent_is_rewritten(token: &str) -> bool {
    let Some(i) = token.find(['e', 'E']) else {
        return false;
    };
    let rewritten = token.as_bytes()[i] == b'E' || !token[i + 1..].starts_with(['+', '-']);
    rewritten && token.parse::<Number>().is_ok()
}

/// 指数部が書き換わる数値を、読み取りの間だけ別の数値へ置き換える状態
struct ExponentMask {
    /// 置き換え後の JSON
    masked: String,
    /// 置き換えた数値の元の表記 (置き換え番号の順)
    originals: Vec<String>,
    /// 置き換え後の数値の仮数部
    marker: String,
}

impl ExponentMask {
    /// 指数部が書き換わる数値があれば、置き換えた状態を作る
    ///
    /// 置き換え後の数値は `<仮数部>e+<置き換え番号>` の形にする。仮数部には入力の数値が使っていない値を選び、
    /// 元から入力にある数値と区別できるようにする
    ///
    /// # Arguments
    /// * `text` - JSON 文字列
    ///
    /// # Returns
    /// * `Option<Self>` - 置き換える数値がなければ `None`
    fn new(text: &str) -> Option<Self> {
        let spans = number_spans(text);
        if !spans
            .iter()
            .any(|s| exponent_is_rewritten(&text[s.clone()]))
        {
            return None;
        }
        let marker = unused_mantissa(text, &spans);
        let mut masked = String::with_capacity(text.len());
        let mut originals = Vec::new();
        let mut last = 0;
        for span in spans {
            let token = &text[span.clone()];
            if !exponent_is_rewritten(token) {
                continue;
            }
            masked.push_str(&text[last..span.start]);
            masked.push_str(&marker);
            masked.push_str("e+");
            masked.push_str(&originals.len().to_string());
            originals.push(token.to_owned());
            last = span.end;
        }
        masked.push_str(&text[last..]);
        Some(Self {
            masked,
            originals,
            marker,
        })
    }

    /// 置き換えた数値を元の表記へ戻す
    ///
    /// # Arguments
    /// * `pretty` - 整形後の JSON
    ///
    /// # Returns
    /// * `String` - 元の数値表記へ戻した JSON
    fn restore(&self, pretty: &str) -> String {
        let mut out = String::with_capacity(pretty.len());
        let mut last = 0;
        for span in number_spans(pretty) {
            let token = &pretty[span.clone()];
            let original = token
                .strip_prefix(self.marker.as_str())
                .and_then(|rest| rest.strip_prefix("e+"))
                .and_then(|index| index.parse::<usize>().ok())
                .and_then(|index| self.originals.get(index));
            if let Some(original) = original {
                out.push_str(&pretty[last..span.start]);
                out.push_str(original);
                last = span.end;
            }
        }
        out.push_str(&pretty[last..]);
        out
    }
}

/// 入力の `<仮数部>e+<指数部>` の形の数値が使っていない、最も小さい正の整数を返す
///
/// 使われている仮数部の個数は入力の長さで抑えられるため、戻り値は数桁に収まる
///
/// # Arguments
/// * `text` - JSON 文字列
/// * `spans` - `text` の数値トークンの範囲
///
/// # Returns
/// * `String` - 置き換え後の数値の仮数部
fn unused_mantissa(text: &str, spans: &[Range<usize>]) -> String {
    let used: HashSet<&str> = spans
        .iter()
        .filter_map(|s| text[s.clone()].split_once("e+"))
        .map(|(mantissa, _)| mantissa)
        .collect();
    let mut n = 1_usize;
    loop {
        let candidate = n.to_string();
        if !used.contains(candidate.as_str()) {
            return candidate;
        }
        n += 1;
    }
}

// ======================================================================
// JSON → YAML 変換
// ======================================================================
/// JSON文字列をYAML文字列へ変換する(キー順序ソート)
///
/// 入力されたJSONを解析し、対応するYAML形式の文字列に変換する
/// オブジェクトのキーは辞書順に並べ替える
/// オブジェクトでも配列でもない入力 (文字列や数値だけの JSON) は、引用符を外したり改行を足したりするだけになるため変換しない
///
/// # Arguments
/// * `text` - 変換対象のJSON文字列
///
/// # Returns
/// * `Result<Cow<'_, str>, ParseFailure>` - 変換後のYAML文字列。オブジェクトでも配列でもない場合や入力がパーサの上限を超える場合は元の文字列を返す
///   パース・変換に失敗した場合 (キーが重複している場合や YAML で表現できない数値を含む場合など) はその理由を返す
pub fn json_to_yaml(text: &str) -> Result<Cow<'_, str>, ParseFailure> {
    if !is_within_parser_limit(text) {
        tracing::debug!("JSON 入力が上限を超えているためスキップ (json_to_yaml)");
        return Ok(Cow::Borrowed(text));
    }

    let v: Value = parse_json(text).inspect_err(|f| {
        tracing::debug!("JSON パースに失敗 (json_to_yaml): {f:?}");
    })?;
    if !(v.is_object() || v.is_array()) {
        tracing::debug!("JSON がオブジェクトでも配列でもないためスキップ (json_to_yaml)");
        return Ok(Cow::Borrowed(text));
    }

    match to_yaml_string(|guard| serde_norway::to_string(&YamlValue { value: &v, guard })) {
        Ok(yaml_text) => Ok(Cow::Owned(yaml_text)),
        Err(e) => {
            tracing::debug!("YAML 変換に失敗 (json_to_yaml): {}", e);
            Err(ParseFailure::UnrepresentableValue)
        }
    }
}

/// JSON文字列をYAML文字列へ変換する(キー順序保持)
///
/// 入力されたJSONを解析し、対応するYAML形式の文字列に変換する
/// 元のJSONに含まれるオブジェクトのキーの順序を可能な限り維持する
/// オブジェクトでも配列でもない入力 (文字列や数値だけの JSON) は、引用符を外したり改行を足したりするだけになるため変換しない
///
/// # Arguments
/// * `text` - 変換対象のJSON文字列
///
/// # Returns
/// * `Result<Cow<'_, str>, ParseFailure>` - 変換後のYAML文字列。オブジェクトでも配列でもない場合や入力がパーサの上限を超える場合は元の文字列を返す
///   パース・変換に失敗した場合 (キーが重複している場合や YAML で表現できない数値を含む場合など) はその理由を返す
pub fn json_to_yaml_preserve_order(text: &str) -> Result<Cow<'_, str>, ParseFailure> {
    if !is_within_parser_limit(text) {
        tracing::debug!("JSON 入力が上限を超えているためスキップ (json_to_yaml_preserve_order)");
        return Ok(Cow::Borrowed(text));
    }

    let v: OrderedValue = parse_json(text).inspect_err(|f| {
        tracing::debug!("JSON パースに失敗 (json_to_yaml_preserve_order): {f:?}");
    })?;
    if !matches!(v, OrderedValue::Object(_) | OrderedValue::Array(_)) {
        tracing::debug!(
            "JSON がオブジェクトでも配列でもないためスキップ (json_to_yaml_preserve_order)"
        );
        return Ok(Cow::Borrowed(text));
    }

    match to_yaml_string(|guard| serde_norway::to_string(&YamlOrderedValue { value: &v, guard })) {
        Ok(yaml_text) => Ok(Cow::Owned(yaml_text)),
        Err(e) => {
            tracing::debug!("YAML 変換に失敗 (json_to_yaml_preserve_order): {}", e);
            Err(ParseFailure::UnrepresentableValue)
        }
    }
}

// ======================================================================
// JSON の読み取り
// ======================================================================
/// JSON 文字列を値へ読み取る
///
/// 先頭の BOM は無視する。重複したキーを持つオブジェクトは、後の値で黙って上書きされないよう失敗させる
///
/// # Arguments
/// * `text` - 読み取る JSON 文字列
///
/// # Returns
/// * `Result<T, ParseFailure>` - 読み取った値。不正な JSON なら `InvalidJson`、重複キーを含むなら `DuplicateKey`
fn parse_json<T: DeserializeOwned>(text: &str) -> Result<T, ParseFailure> {
    let text = strip_bom(text);
    // 検査用の読み取りで構文以外のエラーになるのは、重複キーを検出した場合だけ
    serde_json::from_str::<NoDuplicateKeys>(text).map_err(|e| match e.classify() {
        Category::Data => ParseFailure::DuplicateKey,
        _ => ParseFailure::InvalidJson,
    })?;
    serde_json::from_str(text).map_err(|_| ParseFailure::InvalidJson)
}

/// 値を読み捨てながら、同じオブジェクト内の重複キーを検出する検査用の型
struct NoDuplicateKeys;

impl<'de> serde::Deserialize<'de> for NoDuplicateKeys {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(NoDuplicateKeysVisitor)
    }
}

/// `NoDuplicateKeys` の読み取り処理
///
/// `arbitrary_precision` 有効時の数値は 1 キーだけのオブジェクトとして渡されるが、重複は起きない
struct NoDuplicateKeysVisitor;

impl<'de> Visitor<'de> for NoDuplicateKeysVisitor {
    type Value = NoDuplicateKeys;

    fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        formatter.write_str("JSON の値")
    }

    fn visit_bool<E>(self, _: bool) -> Result<Self::Value, E> {
        Ok(NoDuplicateKeys)
    }

    fn visit_i64<E>(self, _: i64) -> Result<Self::Value, E> {
        Ok(NoDuplicateKeys)
    }

    fn visit_u64<E>(self, _: u64) -> Result<Self::Value, E> {
        Ok(NoDuplicateKeys)
    }

    fn visit_f64<E>(self, _: f64) -> Result<Self::Value, E> {
        Ok(NoDuplicateKeys)
    }

    fn visit_str<E>(self, _: &str) -> Result<Self::Value, E> {
        Ok(NoDuplicateKeys)
    }

    fn visit_unit<E>(self) -> Result<Self::Value, E> {
        Ok(NoDuplicateKeys)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        while seq.next_element::<NoDuplicateKeys>()?.is_some() {}
        Ok(NoDuplicateKeys)
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut seen = HashSet::new();
        while let Some(key) = map.next_key::<String>()? {
            if seen.contains(&key) {
                return Err(A::Error::custom(format!("キーが重複している: {key}")));
            }
            seen.insert(key);
            map.next_value::<NoDuplicateKeys>()?;
        }
        Ok(NoDuplicateKeys)
    }
}

// ======================================================================
// YAML 出力用の値変換
// ======================================================================
/// YAML 1.1 で真偽値として解釈される文字列
///
/// `serde_norway` は YAML 1.2 の `true` / `false` しか引用符で囲わないため、
/// これらは出力時に自前で単一引用符を付ける
const YAML11_BOOL_WORDS: [&str; 16] = [
    "y", "Y", "n", "N", "yes", "Yes", "YES", "no", "No", "NO", "on", "On", "ON", "off", "Off",
    "OFF",
];

/// YAML 1.1 で特別な意味を持つ文字列
///
/// `<<` はマージキー、`=` は value タグとして解釈される
const YAML11_SPECIAL_WORDS: [&str; 2] = ["<<", "="];

/// 先頭から `min` 〜 `max` 桁の ASCII 数字を読み、残りを返す
fn skip_digits(s: &str, min: usize, max: usize) -> Option<&str> {
    let len = s.bytes().take_while(u8::is_ascii_digit).count().min(max);
    (len >= min).then(|| &s[len..])
}

/// YAML 1.1 の日付 (`2024-01-01`) として解釈される文字列か
fn is_yaml11_date(s: &str) -> bool {
    skip_digits(s, 4, 4)
        .and_then(|r| r.strip_prefix('-'))
        .and_then(|r| skip_digits(r, 1, 2))
        .and_then(|r| r.strip_prefix('-'))
        .and_then(|r| skip_digits(r, 1, 2))
        .is_some_and(str::is_empty)
}

/// YAML 1.1 の timestamp (`2024-01-01T00:00:00Z` など) として解釈される文字列か
///
/// 日付のみの文字列は含まない。区切りは `T` / `t` / 空白 1 文字、時刻の後は
/// `Z` またはオフセット (`+09:00` / `-5`) を任意で許す
fn is_yaml11_timestamp(s: &str) -> bool {
    let Some(rest) = skip_digits(s, 4, 4)
        .and_then(|r| r.strip_prefix('-'))
        .and_then(|r| skip_digits(r, 1, 2))
        .and_then(|r| r.strip_prefix('-'))
        .and_then(|r| skip_digits(r, 1, 2))
    else {
        return false;
    };
    let Some(rest) = rest.strip_prefix(['T', 't', ' ']) else {
        return false;
    };
    let Some(mut rest) = skip_digits(rest, 1, 2)
        .and_then(|r| r.strip_prefix(':'))
        .and_then(|r| skip_digits(r, 2, 2))
        .and_then(|r| r.strip_prefix(':'))
        .and_then(|r| skip_digits(r, 2, 2))
    else {
        return false;
    };
    if let Some(frac) = rest.strip_prefix('.') {
        rest = frac.trim_start_matches(|c: char| c.is_ascii_digit());
    }
    let rest = rest.strip_prefix(' ').unwrap_or(rest);
    if rest.is_empty() || rest == "Z" {
        return true;
    }
    rest.strip_prefix(['+', '-'])
        .and_then(|r| skip_digits(r, 1, 2))
        .is_some_and(|r| {
            r.is_empty()
                || r.strip_prefix(':')
                    .and_then(|r| skip_digits(r, 2, 2))
                    .is_some_and(str::is_empty)
        })
}

/// YAML 1.1 の `_` 区切り数値 (`1_000` / `0x_FF` / `0b1_0` / `1_0.5` / `1_0.5e+3`) として解釈される文字列か
///
/// 浮動小数点の指数部は符号が必須 (`e+3` / `E-3`)
fn is_yaml11_underscore_number(s: &str) -> bool {
    let body = s.strip_prefix(['+', '-']).unwrap_or(s);
    if !body.contains('_') {
        return false;
    }
    if let Some(hex) = body.strip_prefix("0x") {
        return hex.bytes().all(|b| b.is_ascii_hexdigit() || b == b'_');
    }
    if let Some(bin) = body.strip_prefix("0b") {
        return bin.bytes().all(|b| matches!(b, b'0' | b'1' | b'_'));
    }
    // 指数部は小数点を含む浮動小数点にだけ付く
    let body = match body.split_once(['e', 'E']) {
        Some((mantissa, exp)) => {
            let digits = exp.strip_prefix(['+', '-']);
            if !mantissa.contains('.') || !digits.is_some_and(is_ascii_digits) {
                return false;
            }
            mantissa
        }
        None => body,
    };
    body.starts_with(|c: char| c.is_ascii_digit())
        && body
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'_' | b'.'))
        && body.bytes().filter(|&b| b == b'.').count() <= 1
}

/// 1 文字以上の ASCII 数字だけで構成されているか
fn is_ascii_digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

/// YAML 1.1 の 60 進数 (`1:30` / `190:20:30.15`) として解釈される文字列か
fn is_yaml11_sexagesimal(s: &str) -> bool {
    let body = s.strip_prefix(['+', '-']).unwrap_or(s);
    let mut parts = body.split(':');
    let Some(head) = parts.next() else {
        return false;
    };
    let head_ok = head.starts_with(|c: char| matches!(c, '1'..='9'))
        && head.bytes().all(|b| b.is_ascii_digit() || b == b'_');
    if !head_ok {
        return false;
    }
    let tail: Vec<&str> = parts.collect();
    if tail.is_empty() {
        return false;
    }
    tail.iter().enumerate().all(|(i, part)| {
        // 小数部は最後の要素にだけ付けられる
        let digits = match part.split_once('.') {
            Some((int, frac)) if i + 1 == tail.len() => {
                if !frac.bytes().all(|b| b.is_ascii_digit() || b == b'_') {
                    return false;
                }
                int
            }
            Some(_) => return false,
            None => part,
        };
        let b = digits.as_bytes();
        match b.len() {
            1 => b[0].is_ascii_digit(),
            2 => (b'0'..=b'5').contains(&b[0]) && b[1].is_ascii_digit(),
            _ => false,
        }
    })
}

/// YAML 1.1 のパーサーが文字列以外の型として解釈する文字列か
///
/// 真偽値語・日付・timestamp・`_` 区切り数値・60 進数が対象
fn is_yaml11_non_string(s: &str) -> bool {
    YAML11_BOOL_WORDS.contains(&s)
        || YAML11_SPECIAL_WORDS.contains(&s)
        || is_yaml11_date(s)
        || is_yaml11_timestamp(s)
        || is_yaml11_underscore_number(s)
        || is_yaml11_sexagesimal(s)
}

/// 引用符を付ける文字列を、直列化の間だけ別の語へ置き換えるための状態
///
/// `serde_norway` は文字列の引用スタイルを指定できない。そのため YAML 1.1 で文字列以外の型として
/// 読まれる語 (真偽値・日付など) は入力に現れない接頭辞付きの語へ置き換えて直列化し、
/// 出力後に `'yes'` の形へ戻す
///
/// `f64` に丸めると桁が変わる数値も同様に置き換え、出力後に元の表記へ戻す
struct QuoteGuard {
    prefix: String,
    /// 置き換えた元の文字列 (重複なし)
    masked: RefCell<HashSet<String>>,
    /// 置き換えた数値の YAML 表記 (重複なし)
    masked_numbers: RefCell<HashSet<String>>,
    /// 入力の文字列が接頭辞を含んでいたか
    collided: Cell<bool>,
}

impl QuoteGuard {
    fn new(prefix: String) -> Self {
        Self {
            prefix,
            masked: RefCell::new(HashSet::new()),
            masked_numbers: RefCell::new(HashSet::new()),
            collided: Cell::new(false),
        }
    }

    /// 桁を保つ数値を、直列化する文字列へ置き換える
    ///
    /// 接頭辞のあとに `num_` を付けて、文字列の置き換えと区別する
    ///
    /// # Arguments
    /// * `yaml_number` - 出力に使う数値の YAML 表記
    ///
    /// # Returns
    /// * `String` - 直列化する文字列
    fn mask_number(&self, yaml_number: &str) -> String {
        let mut masked = self.masked_numbers.borrow_mut();
        if !masked.contains(yaml_number) {
            masked.insert(yaml_number.to_owned());
        }
        format!("{}num_{yaml_number}__", self.prefix)
    }

    /// 直列化する文字列を返す (YAML 1.1 で文字列以外に読まれる語は置き換える)
    ///
    /// # Arguments
    /// * `s` - 元の文字列
    ///
    /// # Returns
    /// * `Cow<'a, str>` - 直列化する文字列
    fn mask<'a>(&self, s: &'a str) -> Cow<'a, str> {
        if s.contains(&self.prefix) {
            self.collided.set(true);
        }
        if is_yaml11_non_string(s) {
            let mut masked = self.masked.borrow_mut();
            if !masked.contains(s) {
                masked.insert(s.to_owned());
            }
            Cow::Owned(format!("{}{s}__", self.prefix))
        } else {
            Cow::Borrowed(s)
        }
    }

    /// 置き換えた語を単一引用符付きの文字列へ、置き換えた数値を元の表記へ戻す
    ///
    /// # Arguments
    /// * `yaml` - 直列化済みの YAML
    ///
    /// # Returns
    /// * `String` - 引用符を付けた YAML
    fn restore(&self, yaml: String) -> String {
        let masked = self.masked.borrow();
        let masked_numbers = self.masked_numbers.borrow();
        if masked.is_empty() && masked_numbers.is_empty() {
            return yaml;
        }
        // 接頭辞の出現位置ごとに、末尾の `__` までの語が置き換え済みの語かを引く (1 回の走査)
        let mut out = String::with_capacity(yaml.len());
        let mut rest = yaml.as_str();
        while let Some(pos) = rest.find(&self.prefix) {
            out.push_str(&rest[..pos]);
            let after = &rest[pos + self.prefix.len()..];
            if let Some((replacement, consumed)) = match_token(after, &masked, &masked_numbers) {
                out.push_str(&replacement);
                rest = &after[consumed..];
            } else {
                out.push_str(&self.prefix);
                rest = after;
            }
        }
        out.push_str(rest);
        out
    }
}

/// 接頭辞の直後から、置き換えた語・数値に一致する先頭のトークンを探す
///
/// # Arguments
/// * `after` - 接頭辞の直後の文字列
/// * `masked` - 置き換えた語の集合
/// * `masked_numbers` - 置き換えた数値表記の集合
///
/// # Returns
/// * `Option<(String, usize)>` - 戻し後の文字列と、`after` から消費するバイト数
fn match_token(
    after: &str,
    masked: &HashSet<String>,
    masked_numbers: &HashSet<String>,
) -> Option<(String, usize)> {
    let num_part = after.strip_prefix("num_");
    let bytes = after.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'_' {
            i += 1;
            continue;
        }
        // 終端の `__` は連続する `_` の末尾 2 文字 (語自体が `_` で終わる場合を区別する)
        let start = i;
        while i < bytes.len() && bytes[i] == b'_' {
            i += 1;
        }
        if i - start < 2 {
            continue;
        }
        let idx = i - 2;
        if let Some(body) = num_part
            && idx >= 4
            && let Some(number) = body.get(..idx - 4)
            && masked_numbers.contains(number)
        {
            return Some((number.to_owned(), idx + 2));
        }
        if masked.contains(&after[..idx]) {
            return Some((format!("'{}'", &after[..idx]), idx + 2));
        }
    }
    None
}

/// YAML 文字列への直列化を、YAML 1.1 で文字列以外に読まれる語を引用符で囲って行う
///
/// 入力が置き換え用の接頭辞を含む場合は、接頭辞を伸ばして直列化をやり直す
///
/// # Arguments
/// * `serialize` - `QuoteGuard` を使って値を直列化する関数
///
/// # Returns
/// * `Result<String, serde_norway::Error>` - 直列化した YAML
fn to_yaml_string(
    serialize: impl Fn(&QuoteGuard) -> Result<String, serde_norway::Error>,
) -> Result<String, serde_norway::Error> {
    let mut prefix = String::from("__clip_refiner_yaml11_");
    loop {
        let guard = QuoteGuard::new(prefix.clone());
        let yaml = serialize(&guard)?;
        if !guard.collided.get() {
            return Ok(guard.restore(yaml));
        }
        prefix.push('_');
    }
}

/// `serde_json::Value` を YAML の数値・文字列表現で直列化するラッパー
///
/// `arbitrary_precision` 有効時の `Number` は JSON 以外の直列化先で内部構造体として
/// 出力されるため、数値だけ `serialize_yaml_number` で整数・浮動小数点へ変換する
/// 文字列とキーは `QuoteGuard` で YAML 1.1 の真偽値語・日付などに引用符を付ける
struct YamlValue<'a> {
    value: &'a Value,
    guard: &'a QuoteGuard,
}

impl Serialize for YamlValue<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let guard = self.guard;
        match self.value {
            Value::Number(n) => serialize_yaml_number(n, guard, serializer),
            Value::String(s) => serializer.serialize_str(&guard.mask(s)),
            Value::Array(items) => {
                serializer.collect_seq(items.iter().map(|value| YamlValue { value, guard }))
            }
            Value::Object(map) => serializer.collect_map(
                map.iter()
                    .map(|(k, value)| (YamlKey { key: k, guard }, YamlValue { value, guard })),
            ),
            other => other.serialize(serializer),
        }
    }
}

/// `OrderedValue` を YAML の数値・文字列表現で直列化するラッパー
///
/// 扱いは `YamlValue` と同じ
struct YamlOrderedValue<'a> {
    value: &'a OrderedValue,
    guard: &'a QuoteGuard,
}

impl Serialize for YamlOrderedValue<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let guard = self.guard;
        match self.value {
            OrderedValue::Number(n) => serialize_yaml_number(n, guard, serializer),
            OrderedValue::String(s) => serializer.serialize_str(&guard.mask(s)),
            OrderedValue::Array(items) => {
                serializer.collect_seq(items.iter().map(|value| YamlOrderedValue { value, guard }))
            }
            OrderedValue::Object(map) => {
                serializer.collect_map(map.iter().map(|(k, value)| {
                    (YamlKey { key: k, guard }, YamlOrderedValue { value, guard })
                }))
            }
            other => other.serialize(serializer),
        }
    }
}

/// オブジェクトのキーを `QuoteGuard` 経由で直列化するラッパー
struct YamlKey<'a> {
    key: &'a str,
    guard: &'a QuoteGuard,
}

impl Serialize for YamlKey<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.guard.mask(self.key))
    }
}

/// JSON の数値を YAML の整数・浮動小数点として直列化する
///
/// 整数は `u128` / `i128` の範囲まで桁を保つ。それ以外は `f64` で桁が変わらなければ `f64` として、
/// 変わる場合は `QuoteGuard` 経由で元の表記のまま出力する
/// `f64` で有限値にならない場合は変換失敗とする
///
/// # Arguments
/// * `n` - 直列化する数値
/// * `guard` - 桁を保つ数値の置き換え状態
/// * `serializer` - 直列化先
///
/// # Returns
/// * `Result<S::Ok, S::Error>` - 直列化結果
fn serialize_yaml_number<S: Serializer>(
    n: &Number,
    guard: &QuoteGuard,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    let text = n.as_str();
    // 整数として解析すると符号が落ちるため、元の表記のまま出力する
    if text == "-0" {
        return serializer.serialize_str(&guard.mask_number(text));
    }
    if let Ok(v) = text.parse::<u128>() {
        return serializer.serialize_u128(v);
    }
    if let Ok(v) = text.parse::<i128>() {
        return serializer.serialize_i128(v);
    }
    match n.as_f64() {
        Some(v) if v.is_finite() && loses_digits_as_f64(text, v) => {
            serializer.serialize_str(&guard.mask_number(&yaml_number_text(text)))
        }
        Some(v) if v.is_finite() => serializer.serialize_f64(v),
        _ => Err(S::Error::custom(format!("YAML で表現できない数値: {text}"))),
    }
}

/// JSON の数値表記を、YAML 1.1 のパーサーも浮動小数点として読める表記にする
///
/// 指数部を持つ場合は、仮数部に小数点を、指数部に符号を補う (`1e5` → `1.0e+5`)
///
/// # Arguments
/// * `text` - JSON の数値表記
///
/// # Returns
/// * `String` - YAML の数値表記
fn yaml_number_text(text: &str) -> String {
    let Some(i) = text.find(['e', 'E']) else {
        return text.to_owned();
    };
    let (mantissa, exponent) = (&text[..i], &text[i + 1..]);
    let dot = if mantissa.contains('.') { "" } else { ".0" };
    let sign = if exponent.starts_with(['+', '-']) {
        ""
    } else {
        "+"
    };
    format!("{mantissa}{dot}e{sign}{exponent}")
}

#[cfg(test)]
mod tests;
