//! `WebView` 向け JavaScript 実行ヘルパー

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use wry::WebView;

// ======================================================================
// スクリプト生成
// ======================================================================
/// `evaluate_script` 用に JSON 文字列をシングルクォート文字列リテラルへエスケープする
pub(crate) fn escape_json_for_js_single_quoted(json: &str) -> String {
    let mut escaped = String::with_capacity(json.len());
    for ch in json.chars() {
        match ch {
            '\\' => escaped.push_str(r"\\"),
            '\'' => escaped.push_str(r"\'"),
            '\n' => escaped.push_str(r"\n"),
            '\r' => escaped.push_str(r"\r"),
            '\u{2028}' => escaped.push_str(r"\u2028"),
            '\u{2029}' => escaped.push_str(r"\u2029"),
            _ => escaped.push(ch),
        }
    }
    escaped
}

/// `JSON.parse` 経由で引数を渡す関数呼び出しスクリプトを生成する
pub(crate) fn json_parse_call_script(function_name: &str, json: &str) -> String {
    let json_arg = escape_json_for_js_single_quoted(json);
    format!("{function_name}(JSON.parse('{json_arg}'));")
}

/// 設定スナップショット読み込み用スクリプトを生成する
pub(crate) fn settings_load_script(
    snapshot_json: &str,
    force: bool,
    external_sync: bool,
) -> String {
    let json_arg = escape_json_for_js_single_quoted(snapshot_json);
    let mut opts = Vec::new();
    if force {
        opts.push("force: true");
    }
    if external_sync {
        opts.push("externalSync: true");
    }
    if opts.is_empty() {
        format!("loadSettings(JSON.parse('{json_arg}'));")
    } else {
        format!(
            "loadSettings(JSON.parse('{json_arg}'), {{{}}});",
            opts.join(", ")
        )
    }
}

// ======================================================================
// スクリプト実行
// ======================================================================
/// JavaScript を実行し、失敗時はコンテキスト名付きで警告ログを出す
pub(crate) fn evaluate_script(webview: &WebView, context: &str, script: &str) {
    if let Err(err) = webview.evaluate_script(script) {
        crate::log_warn!("{context} の JavaScript 実行に失敗: {:?}", err);
    }
}

// ======================================================================
// 読み込み待ち
// ======================================================================
/// ページの読み込み完了まで処理を保留する待ち行列
///
/// 埋め込み HTML の読み込みは非同期で、完了前に実行したスクリプトは読み込み前の空ページで
/// 動いて失われるため、完了するまで順序を保って溜める
#[derive(Default)]
pub(crate) struct PageLoadQueue {
    /// 読み込みが完了したか
    loaded: Cell<bool>,
    /// 読み込み完了後に実行する処理 (登録順)
    pending: RefCell<Vec<Box<dyn FnOnce()>>>,
}

impl PageLoadQueue {
    /// 読み込み済みならすぐに実行し、まだなら完了時まで保留する
    ///
    /// # Arguments
    /// * `action` - 実行する処理
    pub(crate) fn run_when_loaded(&self, action: impl FnOnce() + 'static) {
        if self.loaded.get() {
            action();
        } else {
            self.pending.borrow_mut().push(Box::new(action));
        }
    }

    /// 読み込みの完了を記録し、保留した処理を登録順に実行する
    pub(crate) fn mark_loaded(&self) {
        self.loaded.set(true);
        // 実行中の処理から再び登録されてもよいよう、借用を終えてから実行する
        let pending = self.pending.take();
        for action in pending {
            action();
        }
    }
}

/// ページの読み込みを待って JavaScript を実行する
///
/// 待っている間に `WebView` が破棄された場合は何もしない
pub(crate) fn evaluate_script_when_loaded(
    queue: &PageLoadQueue,
    webview: &Rc<WebView>,
    context: &'static str,
    script: &str,
) {
    let webview: Weak<WebView> = Rc::downgrade(webview);
    let script = script.to_string();
    queue.run_when_loaded(move || {
        if let Some(webview) = webview.upgrade() {
            evaluate_script(&webview, context, &script);
        }
    });
}

// ======================================================================
// テスト
// ======================================================================
#[cfg(test)]
mod tests {
    use super::*;

    /// 読み込み完了までは保留し、完了時に登録順で、完了後はすぐに実行すること
    #[test]
    fn page_load_queue_defers_until_loaded_in_order() {
        let queue = PageLoadQueue::default();
        let log = Rc::new(RefCell::new(Vec::new()));
        let push = |value: i32| {
            let log = Rc::clone(&log);
            move || log.borrow_mut().push(value)
        };

        queue.run_when_loaded(push(1));
        queue.run_when_loaded(push(2));
        assert!(log.borrow().is_empty());

        queue.mark_loaded();
        assert_eq!(*log.borrow(), [1, 2]);

        // 完了通知が重なっても、保留した処理を二重に実行しない
        queue.mark_loaded();
        queue.run_when_loaded(push(3));
        assert_eq!(*log.borrow(), [1, 2, 3]);
    }

    /// 設定スナップショット注入が `JSON.parse` 経由となるようにすること
    #[test]
    fn settings_load_script_uses_json_parse() {
        let script = settings_load_script(r#"{"mode":"Trim"}"#, false, false);
        assert!(script.contains("JSON.parse("));
        assert!(!script.contains("loadSettings({"));
    }

    /// 設定値に `'` や `\` が含まれても `JSON.parse` 引数としてエスケープされるようにすること
    #[test]
    fn settings_load_script_escapes_special_characters() {
        let json = r#"{"regex":{"pattern":"it's \\ tricky"}}"#;
        let script = settings_load_script(json, false, false);
        assert!(script.contains(r"it\'s"));
        assert!(!script.contains(r#"pattern":"it's"#));
    }

    /// 改行を含む JSON でもシングルクォート文字列リテラルが壊れないようにすること
    #[test]
    fn settings_load_script_escapes_newlines() {
        let json = "{\"regex\":{\"pattern\":\"a\nb\"}}";
        let script = settings_load_script(json, false, false);
        assert!(script.contains(r"a\nb"));
        assert!(!script.contains("parse('{\"regex\":{\"pattern\":\"a\nb"));
    }

    /// 外部同期オプションが JavaScript へ渡されるようにすること
    #[test]
    fn settings_load_script_passes_external_sync_option() {
        let script = settings_load_script(r#"{"mode":"Trim"}"#, false, true);
        assert!(script.contains("externalSync: true"));
    }
}
