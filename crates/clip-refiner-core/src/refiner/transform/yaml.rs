mod nesting;

use std::borrow::Cow;
use std::fmt;

use indexmap::IndexMap;
use indexmap::map::Entry;
use serde::de::{
    DeserializeSeed, Deserializer, EnumAccess, Error as _, IgnoredAny, MapAccess, SeqAccess,
    VariantAccess, Visitor,
};
use serde_json::Number;

use super::exact_number::loses_digits_as_f64;
use super::utils::strip_bom;
use crate::consts::MAX_YAML_NESTING_DEPTH;
use crate::refiner::{OrderedValue, ParseFailure};
use crate::security::is_within_parser_limit;
use nesting::exceeds_nesting_depth;

// ======================================================================
// 定数
// ======================================================================
/// `f64` に丸めると桁が変わりうる数値の最小の桁数
///
/// 15 桁以下の 10 進数は `f64` で往復できる
const MIN_LOSSY_DIGITS: usize = 16;

/// 整数の `-0` の表記
///
/// 整数として読むと符号が落ちるため、元の表記から読み直す
const NEGATIVE_ZERO: &str = "-0";

/// YAML 1.1 のマージキー
const MERGE_KEY: &str = "<<";

/// `.inf` / `.nan` や `1e400` のような `f64` に収まらない数値を読み取ったときのエラーメッセージ
///
/// `serde_norway` のエラーは種類を判別できないため、メッセージで `NonFiniteNumber` と見分ける
const NON_FINITE_MESSAGE: &str = "JSON で表現できない数値 (.inf / .nan / 範囲外)";

// ======================================================================
// YAML → JSON 変換
// ======================================================================
/// YAML文字列をJSON文字列へ変換する(キー順序不同)
///
/// 入力されたYAMLを解析し、対応するJSON形式の文字列に変換する
/// キーの順序は保証されない
/// `---` で区切った複数のドキュメントは配列にする。マージキー (`<<`) は展開し、タグは捨てて値だけを出力する
/// マッピングも配列も含まない入力 (ただの文章や数値など) は、引用符を付けるだけになるため変換しない
///
/// # Arguments
/// * `text` - 変換対象のYAML文字列
///
/// # Returns
/// * `Result<Cow<'_, str>, ParseFailure>` - 変換後のJSON文字列。マッピングも配列も含まない場合や入力がパーサの上限を超える場合は元の文字列を返す
///   パース・変換に失敗した場合 (`.inf` / `.nan` やキーの重複を含む場合など) はその理由を返す
pub fn yaml_to_json(text: &str) -> Result<Cow<'_, str>, ParseFailure> {
    convert_to_json(text, "yaml_to_json")
}

/// YAML文字列をJSON文字列へ変換する(キー順序保持)
///
/// 入力されたYAMLを解析し、対応するJSON形式の文字列に変換する
/// 可能な限り、元のYAMLにおけるマップのキー順序を維持して変換を試みる
/// `---` で区切った複数のドキュメントは配列にする。マージキー (`<<`) は展開し、タグは捨てて値だけを出力する
/// マッピングも配列も含まない入力 (ただの文章や数値など) は、引用符を付けるだけになるため変換しない
///
/// # Arguments
/// * `text` - 変換対象のYAML文字列
///
/// # Returns
/// * `Result<Cow<'_, str>, ParseFailure>` - 変換後のJSON文字列。マッピングも配列も含まない場合や入力がパーサの上限を超える場合は元の文字列を返す
///   パース・変換に失敗した場合 (`.inf` / `.nan` やキーの重複を含む場合など) はその理由を返す
pub fn yaml_to_json_preserve_order(text: &str) -> Result<Cow<'_, str>, ParseFailure> {
    convert_to_json(text, "yaml_to_json_preserve_order")
}

/// YAML を JSON へ変換する共通処理
///
/// # Arguments
/// * `text` - 変換対象のYAML文字列
/// * `name` - ログに出す変換名
///
/// # Returns
/// * `Result<Cow<'a, str>, ParseFailure>` - 変換後のJSON文字列。マッピングも配列も含まない場合や
///   入力がパーサの上限を超える場合は元の文字列。失敗した場合はその理由
fn convert_to_json<'a>(text: &'a str, name: &str) -> Result<Cow<'a, str>, ParseFailure> {
    if !is_within_parser_limit(text) {
        tracing::debug!("YAML 入力が上限を超えているためスキップ ({name})");
        return Ok(Cow::Borrowed(text));
    }

    let value = match read_yaml(strip_bom(text)) {
        Ok(Some(v)) => v,
        Ok(None) => {
            tracing::debug!("YAML がマッピングも配列も含まないためスキップ ({name})");
            return Ok(Cow::Borrowed(text));
        }
        Err(failure) => {
            tracing::debug!("YAML パースに失敗 ({name}): {failure:?}");
            return Err(failure);
        }
    };

    match serde_json::to_string_pretty(&value) {
        Ok(json) => Ok(Cow::Owned(json)),
        Err(e) => {
            tracing::debug!("JSON 変換に失敗 ({name}): {e}");
            Err(ParseFailure::UnrepresentableValue)
        }
    }
}

// ======================================================================
// YAML の読み取り
// ======================================================================
/// YAML を JSON で表現できる値へ読み取る
///
/// 複数のドキュメントは配列にまとめる
/// `f64` に丸めると桁が変わる数値は元の桁を保つ
///
/// ただの文章は 1 つの文字列として読めてしまい、変換しても引用符が付くだけになる
/// そのため、どのドキュメントもマッピング・配列でない場合 (ドキュメントが無い場合を含む) は値を返さない
///
/// # Arguments
/// * `text` - YAML 文字列
///
/// # Returns
/// * `Result<Option<OrderedValue>, ParseFailure>` - 読み取った値。マッピングも配列も含まない場合は `None`
///   YAML として不正な場合は `InvalidYaml`、入れ子が上限を超える場合は `YamlNestingTooDeep`、JSON で表現できない値 (`.inf` / `.nan`) を含む場合は `NonFiniteNumber`、
///   重複キーを含む場合は `DuplicateKey`
fn read_yaml(text: &str) -> Result<Option<OrderedValue>, ParseFailure> {
    if exceeds_nesting_depth(text, MAX_YAML_NESTING_DEPTH) {
        return Err(ParseFailure::YamlNestingTooDeep);
    }

    let mut documents = Vec::new();
    for document in serde_norway::Deserializer::from_str(text) {
        let node = YamlNodeSeed(text).deserialize(document).map_err(|e| {
            if e.to_string().contains(NON_FINITE_MESSAGE) {
                ParseFailure::NonFiniteNumber
            } else {
                ParseFailure::InvalidYaml
            }
        })?;
        documents.push(node);
    }
    if !documents
        .iter()
        .any(|node| matches!(node, YamlNode::Array(_) | YamlNode::Map(_)))
    {
        return Ok(None);
    }
    if has_long_digit_run(text) || text.contains(NEGATIVE_ZERO) {
        // 読み直せない形の場合は、`f64` に丸めた値のまま変換する
        let _ = keep_digits(text, &mut documents);
    }

    let mut values = documents
        .into_iter()
        .map(YamlNode::into_value)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Some(if values.len() == 1 {
        values.remove(0)
    } else {
        OrderedValue::Array(values)
    }))
}

/// YAML の 1 ドキュメントを、重複キーとマージキーを解決する前の形で読み取った値
///
/// `OrderedValue` の派生実装 (`untagged`) は値をいったん serde 内部の型へ溜めるため、
/// `u64` / `i64` を超える整数を扱えず、数値や真偽値のキー (`1: x`) も読めない
/// 整数は `u128` / `i128` の範囲まで桁を保ち、キーは文字列として読む
/// タグ (`!Ref` など) は捨てて、付けられた値だけを読む
enum YamlNode {
    Null,
    Bool(bool),
    Number(Number),
    String(String),
    Array(Vec<YamlNode>),
    /// キーが重複しうるマッピング。出現順に持つ
    Map(Vec<(String, YamlNode)>),
}

/// `YamlNode` を読み取るシード
///
/// 引用符なしの数値が `f64` に収まらない (`1e400` など) ことを、元の YAML の位置から見分けるために原文を持つ
#[derive(Clone, Copy)]
struct YamlNodeSeed<'s>(&'s str);

impl<'de> DeserializeSeed<'de> for YamlNodeSeed<'_> {
    type Value = YamlNode;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<YamlNode, D::Error> {
        deserializer.deserialize_any(YamlNodeVisitor(self.0))
    }
}

/// `YamlNode` の読み取り処理
struct YamlNodeVisitor<'s>(&'s str);

impl<'de> Visitor<'de> for YamlNodeVisitor<'_> {
    type Value = YamlNode;

    fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        formatter.write_str("JSON で表現できる YAML の値")
    }

    fn visit_bool<E>(self, v: bool) -> Result<Self::Value, E> {
        Ok(YamlNode::Bool(v))
    }

    fn visit_i64<E>(self, v: i64) -> Result<Self::Value, E> {
        Ok(YamlNode::Number(v.into()))
    }

    fn visit_u64<E>(self, v: u64) -> Result<Self::Value, E> {
        Ok(YamlNode::Number(v.into()))
    }

    fn visit_i128<E: serde::de::Error>(self, v: i128) -> Result<Self::Value, E> {
        integer_to_number(&v.to_string())
    }

    fn visit_u128<E: serde::de::Error>(self, v: u128) -> Result<Self::Value, E> {
        integer_to_number(&v.to_string())
    }

    fn visit_f64<E: serde::de::Error>(self, v: f64) -> Result<Self::Value, E> {
        // `.inf` / `.nan` は JSON で表現できず、null にすると値が変わるため変換しない
        Number::from_f64(v)
            .map(YamlNode::Number)
            .ok_or_else(|| E::custom(NON_FINITE_MESSAGE))
    }

    fn visit_str<E>(self, v: &str) -> Result<Self::Value, E> {
        Ok(YamlNode::String(v.to_string()))
    }

    fn visit_borrowed_str<E: serde::de::Error>(self, v: &'de str) -> Result<Self::Value, E> {
        // `serde_norway` は `f64` に収まらない数値を文字列として渡すため、
        // 型が黙って変わらないよう `.inf` と同じく変換しない
        if is_overflowing_plain_float(self.0, v) {
            return Err(E::custom(NON_FINITE_MESSAGE));
        }
        Ok(YamlNode::String(v.to_string()))
    }

    fn visit_string<E>(self, v: String) -> Result<Self::Value, E> {
        Ok(YamlNode::String(v))
    }

    fn visit_unit<E>(self) -> Result<Self::Value, E> {
        Ok(YamlNode::Null)
    }

    fn visit_none<E>(self) -> Result<Self::Value, E> {
        Ok(YamlNode::Null)
    }

    fn visit_some<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        YamlNodeSeed(self.0).deserialize(deserializer)
    }

    fn visit_enum<A: EnumAccess<'de>>(self, data: A) -> Result<Self::Value, A::Error> {
        // タグ付きの値 (`!Ref b`)。タグは読み捨てる
        let (IgnoredAny, variant) = data.variant()?;
        variant.newtype_variant_seed(YamlNodeSeed(self.0))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        let mut items = Vec::new();
        while let Some(item) = seq.next_element_seed(YamlNodeSeed(self.0))? {
            items.push(item);
        }
        Ok(YamlNode::Array(items))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut entries = Vec::new();
        while let Some(key) = map.next_key::<String>()? {
            entries.push((key, map.next_value_seed(YamlNodeSeed(self.0))?));
        }
        Ok(YamlNode::Map(entries))
    }
}

/// 引用符なしで書かれた、`f64` に収まらない数値 (`1e400` など) か判定する
///
/// # Arguments
/// * `source` - 読み取り中の YAML 原文
/// * `value` - 文字列として渡された値。`source` から借用したものだけが対象
///
/// # Returns
/// * `bool` - 該当する場合は `true`。引用符付き・ブロックスカラー・`!!str` タグ付きの文字列は `false`
fn is_overflowing_plain_float(source: &str, value: &str) -> bool {
    let unsigned = value.strip_prefix(['+', '-']).unwrap_or(value);
    // `inf` / `nan` などの語は数値として扱わない
    if !unsigned.starts_with(|c: char| c.is_ascii_digit() || c == '.')
        || !value.parse::<f64>().is_ok_and(f64::is_infinite)
    {
        return false;
    }
    let Some(start) = (value.as_ptr() as usize).checked_sub(source.as_ptr() as usize) else {
        return false;
    };
    if start + value.len() > source.len() {
        return false;
    }
    let before = source.as_bytes()[..start].trim_ascii_end();
    if matches!(before.last(), Some(b'\'' | b'"')) && before.len() == start {
        return false;
    }
    let tag_start = before
        .iter()
        .rposition(u8::is_ascii_whitespace)
        .map_or(0, |i| i + 1);
    &before[tag_start..] != b"!!str"
}

impl YamlNode {
    /// 重複キーとマージキーを解決して `OrderedValue` にする
    ///
    /// マージキー (`<<`) の値がマッピング (またはマッピングだけの配列) の場合は、
    /// 明示したキーを優先して、足りないキーだけをオブジェクトの末尾に加える
    /// 配列では先頭に近いマッピングを優先する
    ///
    /// # Returns
    /// * `Result<OrderedValue, ParseFailure>` - 変換した値。同じオブジェクトにキーが重複している場合は `DuplicateKey`
    fn into_value(self) -> Result<OrderedValue, ParseFailure> {
        match self {
            Self::Null => Ok(OrderedValue::Null),
            Self::Bool(b) => Ok(OrderedValue::Bool(b)),
            Self::Number(n) => Ok(OrderedValue::Number(n)),
            Self::String(s) => Ok(OrderedValue::String(s)),
            Self::Array(items) => items
                .into_iter()
                .map(Self::into_value)
                .collect::<Result<_, _>>()
                .map(OrderedValue::Array),
            Self::Map(entries) => {
                let mut object = IndexMap::new();
                let mut merge = None;
                for (key, node) in entries {
                    let value = node.into_value()?;
                    if key == MERGE_KEY && is_merge_source(&value) {
                        if merge.replace(value).is_some() {
                            return Err(ParseFailure::DuplicateKey);
                        }
                        continue;
                    }
                    match object.entry(key) {
                        Entry::Occupied(_) => return Err(ParseFailure::DuplicateKey),
                        Entry::Vacant(entry) => {
                            entry.insert(value);
                        }
                    }
                }
                match merge {
                    Some(OrderedValue::Object(source)) => merge_missing(&mut object, source),
                    Some(OrderedValue::Array(sources)) => {
                        for source in sources {
                            if let OrderedValue::Object(source) = source {
                                merge_missing(&mut object, source);
                            }
                        }
                    }
                    _ => {}
                }
                Ok(OrderedValue::Object(object))
            }
        }
    }
}

/// マージキー (`<<`) の値としてマッピングを取り込める形か判定する
///
/// マッピング、またはマッピングだけを持つ空でない配列が対象。それ以外は通常のキーとして扱う
fn is_merge_source(value: &OrderedValue) -> bool {
    match value {
        OrderedValue::Object(_) => true,
        OrderedValue::Array(items) => {
            !items.is_empty()
                && items
                    .iter()
                    .all(|item| matches!(item, OrderedValue::Object(_)))
        }
        _ => false,
    }
}

/// `source` のうち `object` に無いキーだけを `object` の末尾に加える
fn merge_missing(
    object: &mut IndexMap<String, OrderedValue>,
    source: IndexMap<String, OrderedValue>,
) {
    for (key, value) in source {
        object.entry(key).or_insert(value);
    }
}

/// 10 進の整数表記を桁を保った JSON の数値にする
///
/// # Arguments
/// * `digits` - 整数の 10 進表記
///
/// # Returns
/// * `Result<YamlNode, E>` - 数値。表記が JSON の数値として不正な場合はエラー
fn integer_to_number<E: serde::de::Error>(digits: &str) -> Result<YamlNode, E> {
    digits
        .parse::<Number>()
        .map(YamlNode::Number)
        .map_err(E::custom)
}

// ======================================================================
// 数値の桁の保持
// ======================================================================
/// `f64` に丸めると桁が変わる数値を、元の表記のまま読み取り直す
///
/// `serde_norway` は数値を `u128` / `i128` / `f64` でしか渡さないため、
/// いったん `YamlNode` で読んだあと、数値だけ文字列として読み直して元の表記を取り出す
///
/// # Arguments
/// * `text` - YAML 文字列
/// * `documents` - 読み取り済みの各ドキュメント。数値を元の表記で置き換える
///
/// # Returns
/// * `Result<(), serde_norway::Error>` - 読み直せない形の場合はエラー
fn keep_digits(text: &str, documents: &mut [YamlNode]) -> Result<(), serde_norway::Error> {
    for (node, document) in documents
        .iter_mut()
        .zip(serde_norway::Deserializer::from_str(text))
    {
        DigitsSeed(node).deserialize(document)?;
    }
    Ok(())
}

/// `MIN_LOSSY_DIGITS` 桁以上の数字の並び (小数点を挟んでよい) を含むか判定する
///
/// # Arguments
/// * `text` - 判定する文字列
///
/// # Returns
/// * `bool` - 含む場合は `true`
fn has_long_digit_run(text: &str) -> bool {
    let mut digits = 0;
    for b in text.bytes() {
        match b {
            b'0'..=b'9' => {
                digits += 1;
                if digits >= MIN_LOSSY_DIGITS {
                    return true;
                }
            }
            b'.' => {}
            _ => digits = 0,
        }
    }
    false
}

/// 読み取り済みの値の数値を、同じ YAML の元の表記へ置き換えるシード
///
/// 値の形 (配列・マッピング・キー) は読み取り済みの値と同じ順序で現れる前提とし、
/// 食い違う場合は読み取りを失敗させる
struct DigitsSeed<'a>(&'a mut YamlNode);

impl<'de> DeserializeSeed<'de> for DigitsSeed<'_> {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        match self.0 {
            YamlNode::Number(n) => deserializer.deserialize_str(DigitsNumberVisitor(n)),
            YamlNode::Array(items) => deserializer.deserialize_seq(DigitsSeqVisitor(items)),
            YamlNode::Map(entries) => deserializer.deserialize_map(DigitsMapVisitor(entries)),
            _ => deserializer.deserialize_ignored_any(IgnoredAny).map(|_| ()),
        }
    }
}

/// 数値のスカラーを元の表記で置き換える
struct DigitsNumberVisitor<'a>(&'a mut Number);

impl Visitor<'_> for DigitsNumberVisitor<'_> {
    type Value = ();

    fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        formatter.write_str("数値のスカラー")
    }

    fn visit_str<E>(self, v: &str) -> Result<(), E> {
        // JSON の数値として書けない表記 (`0x1F`・`+1`・`.5` など) は丸めた値のまま残す
        // 整数として読まれた `-0` は符号が落ちているため、元の表記に戻す
        if let (Some(rounded), Ok(exact)) = (self.0.as_f64(), v.parse::<Number>())
            && (loses_digits_as_f64(v, rounded) || v == NEGATIVE_ZERO)
        {
            *self.0 = exact;
        }
        Ok(())
    }
}

/// 配列の要素を順に置き換える
struct DigitsSeqVisitor<'a>(&'a mut [YamlNode]);

impl<'de> Visitor<'de> for DigitsSeqVisitor<'_> {
    type Value = ();

    fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        formatter.write_str("配列")
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        for item in self.0.iter_mut() {
            seq.next_element_seed(DigitsSeed(item))?
                .ok_or_else(|| A::Error::custom("配列の要素数が一致しない"))?;
        }
        match seq.next_element::<IgnoredAny>()? {
            None => Ok(()),
            Some(_) => Err(A::Error::custom("配列の要素数が一致しない")),
        }
    }
}

/// マッピングの値を順に置き換える
struct DigitsMapVisitor<'a>(&'a mut [(String, YamlNode)]);

impl<'de> Visitor<'de> for DigitsMapVisitor<'_> {
    type Value = ();

    fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        formatter.write_str("マッピング")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        for (expected, value) in self.0.iter_mut() {
            match map.next_key::<String>()? {
                Some(key) if key == *expected => {}
                _ => return Err(A::Error::custom("マッピングのキーが一致しない")),
            }
            map.next_value_seed(DigitsSeed(value))?;
        }
        match map.next_key::<IgnoredAny>()? {
            None => Ok(()),
            Some(_) => Err(A::Error::custom("マッピングのキー数が一致しない")),
        }
    }
}

#[cfg(test)]
mod tests;
