//! YAML の入れ子の深さの検査
//!
//! `serde_norway` は入力を最後まで読んでから入れ子の深さを調べるため、フロー形式 (`{` / `[`) の深い入れ子では
//! 失敗するまでに入れ子の深さの二乗の時間がかかる。同じパーサで先に深さだけを数え、上限を超えた時点で打ち切る

use std::mem::MaybeUninit;

use unsafe_libyaml_norway as unsafe_yaml;

// ======================================================================
// 深さの検査
// ======================================================================
/// YAML のマッピング・配列の入れ子が `limit` を超えるか判定する
///
/// 引用符やブロックスカラーの中の `{` / `[` は入れ子に数えない
/// YAML として不正な箇所があれば、その手前までで判定する (不正な入力の扱いは呼び出し側に任せる)
///
/// # Arguments
/// * `text` - 検査対象の YAML 文字列
/// * `limit` - 許容する入れ子の最大深さ
///
/// # Returns
/// * `bool` - 上限を超える場合は `true`
pub(super) fn exceeds_nesting_depth(text: &str, limit: usize) -> bool {
    let Some(mut events) = EventReader::new(text) else {
        return false;
    };
    let mut depth = 0usize;
    while let Some(event) = events.next_type() {
        match event {
            unsafe_yaml::YAML_SEQUENCE_START_EVENT | unsafe_yaml::YAML_MAPPING_START_EVENT => {
                depth += 1;
                if depth > limit {
                    return true;
                }
            }
            unsafe_yaml::YAML_SEQUENCE_END_EVENT | unsafe_yaml::YAML_MAPPING_END_EVENT => {
                depth = depth.saturating_sub(1);
            }
            unsafe_yaml::YAML_STREAM_END_EVENT => break,
            _ => {}
        }
    }
    false
}

// ======================================================================
// パーサのラッパー
// ======================================================================
/// YAML をイベント単位で読み進めるパーサ
struct EventReader<'a> {
    /// 初期化済みのパーサ
    ///
    /// パーサは自身へのポインタを内部に持つため、`Box` から取り出した生ポインタで持ち、移動させない
    parser: *mut unsafe_yaml::yaml_parser_t,
    /// パーサが参照する入力
    _input: &'a str,
}

impl<'a> EventReader<'a> {
    /// `text` を読むパーサを作る。初期化に失敗した場合は `None` を返す
    fn new(text: &'a str) -> Option<Self> {
        let parser = Box::into_raw(Box::new(MaybeUninit::<unsafe_yaml::yaml_parser_t>::uninit()));
        // SAFETY: `parser` は `Box` で確保した有効な書き込み先。`yaml_parser_initialize` が全体を初期化する
        if unsafe { unsafe_yaml::yaml_parser_initialize(parser.cast()) }.fail {
            // SAFETY: `parser` は直前の `Box::into_raw` の戻り値で、ほかに参照は無い
            drop(unsafe { Box::from_raw(parser) });
            return None;
        }
        let reader = Self {
            parser: parser.cast(),
            _input: text,
        };
        // SAFETY: パーサは初期化済みで、エンコーディングと入力は未設定
        // `text` は `reader` が借用し続けるため、パーサの破棄まで有効
        unsafe {
            unsafe_yaml::yaml_parser_set_encoding(reader.parser, unsafe_yaml::YAML_UTF8_ENCODING);
            unsafe_yaml::yaml_parser_set_input_string(
                reader.parser,
                text.as_ptr(),
                text.len() as u64,
            );
        }
        Some(reader)
    }

    /// 次のイベントの種類を返す。YAML として不正な場合は `None` を返す
    fn next_type(&mut self) -> Option<unsafe_yaml::yaml_event_type_t> {
        let mut event = MaybeUninit::<unsafe_yaml::yaml_event_t>::uninit();
        // SAFETY: パーサは初期化済みで入力も有効。`yaml_parser_parse` は `event` 全体を初期化し、
        // 成功時に確保した領域は `yaml_event_delete` で解放する
        unsafe {
            if unsafe_yaml::yaml_parser_parse(self.parser, event.as_mut_ptr()).fail {
                return None;
            }
            let event_type = (*event.as_ptr()).type_;
            unsafe_yaml::yaml_event_delete(event.as_mut_ptr());
            Some(event_type)
        }
    }
}

impl Drop for EventReader<'_> {
    fn drop(&mut self) {
        // SAFETY: `parser` は `new` で確保・初期化したもので、解放はここで一度だけ行う
        // `MaybeUninit` として `Box` に戻すため、破棄済みの中身は読まれない
        unsafe {
            unsafe_yaml::yaml_parser_delete(self.parser);
            drop(Box::from_raw(
                self.parser
                    .cast::<MaybeUninit<unsafe_yaml::yaml_parser_t>>(),
            ));
        }
    }
}
