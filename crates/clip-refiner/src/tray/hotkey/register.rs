use anyhow::Result;
use global_hotkey::{GlobalHotKeyManager, hotkey::HotKey};

use super::resolve::ResolvedHotkeys;
use crate::config::HotkeySettings;
use crate::platform;
use crate::refiner::RefineMode;

// ======================================================================
// 登録結果
// ======================================================================
/// OS へのホットキー登録失敗
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HotkeyRegistrationFailure {
    /// 割り当て先の表示名
    pub label: String,
    /// 登録を試みたホットキー文字列
    pub binding: String,
    /// 失敗理由
    pub reason: String,
}

// ======================================================================
// OS 登録の抽象化
// ======================================================================
/// ホットキーの OS 登録・解除を担う抽象
///
/// 本体は `GlobalHotKeyManager` を使う。テストと E2E は実機のキーを占有しないよう
/// インメモリの実装へ差し替える
pub(crate) trait HotkeyRegistrar {
    /// ホットキーを登録する
    fn register(&self, hotkey: HotKey) -> Result<(), String>;

    /// ホットキーの登録を解除する
    fn unregister(&self, hotkey: HotKey) -> Result<(), String>;
}

impl HotkeyRegistrar for GlobalHotKeyManager {
    fn register(&self, hotkey: HotKey) -> Result<(), String> {
        GlobalHotKeyManager::register(self, hotkey).map_err(|e| e.to_string())
    }

    fn unregister(&self, hotkey: HotKey) -> Result<(), String> {
        GlobalHotKeyManager::unregister(self, hotkey).map_err(|e| e.to_string())
    }
}

// ======================================================================
// お気に入りホットキー割り当て
// ======================================================================
/// お気に入り変換モード用ホットキー割り当て
struct FavoriteHotkeyBinding {
    /// 登録済みホットキー
    hotkey: HotKey,
    /// `favorite_modes` 内のインデックス
    slot_index: usize,
}

// ======================================================================
// ホットキーハンドラ
// ======================================================================
/// グローバルホットキーの登録と管理を行う構造体
///
/// アプリケーションが非アクティブな状態でも、特定のキー入力を監視して
/// モード選択UIの表示や設定の切り替えなどを実行する
pub struct HotkeyHandler {
    manager: Box<dyn HotkeyRegistrar>,
    pub(super) quick_selector_hotkey: Option<HotKey>,
    pub(super) notification_hotkey: Option<HotKey>,
    pub(super) auto_refine_hotkey: Option<HotKey>,
    pub(super) quit_hotkey: Option<HotKey>,
    pub(super) undo_hotkey: Option<HotKey>,
    pub(super) clip_selector_hotkey: Option<HotKey>,
    pub(super) continuous_record_hotkey: Option<HotKey>,
    pub(super) continuous_record_undo_hotkey: Option<HotKey>,
    pub(super) continuous_record_paste_hotkey: Option<HotKey>,
    pub(super) ocr_hotkey: Option<HotKey>,
    /// OS への登録に成功した固定ホットキー
    active_hotkeys: Vec<HotKey>,
    favorite_hotkeys: Vec<FavoriteHotkeyBinding>,
}

impl HotkeyHandler {
    /// ホットキーハンドラを初期化し、各種ショートカットをシステムに登録する
    ///
    /// 個別の登録に失敗したホットキーはスキップし、失敗一覧を返す
    /// E2E モードでは常駐中の本体とキーを奪い合わないよう、OS に登録しない
    ///
    /// # Arguments
    /// * `hotkeys` - 設定ファイルから読み込んだホットキー割り当て
    /// * `favorite_modes` - お気に入り登録済み変換モード
    ///
    /// # Returns
    /// * `Result<(Self, Vec<HotkeyRegistrationFailure>)>` - 初期化結果と登録失敗一覧
    pub fn new(
        hotkeys: &HotkeySettings,
        favorite_modes: &[RefineMode],
    ) -> Result<(Self, Vec<HotkeyRegistrationFailure>)> {
        let manager: Box<dyn HotkeyRegistrar> = if crate::tray::e2e::is_active() {
            Box::new(super::FakeRegistrar::new())
        } else {
            Box::new(GlobalHotKeyManager::new().map_err(|e| anyhow::anyhow!(e))?)
        };
        Ok(Self::with_registrar(manager, hotkeys, favorite_modes))
    }

    /// 登録先を指定してホットキーハンドラを初期化する
    ///
    /// # Arguments
    /// * `manager` - ホットキーの登録先
    /// * `hotkeys` - ホットキー割り当て
    /// * `favorite_modes` - お気に入り登録済み変換モード
    ///
    /// # Returns
    /// * `(Self, Vec<HotkeyRegistrationFailure>)` - 初期化結果と登録失敗一覧
    pub(crate) fn with_registrar(
        manager: Box<dyn HotkeyRegistrar>,
        hotkeys: &HotkeySettings,
        favorite_modes: &[RefineMode],
    ) -> (Self, Vec<HotkeyRegistrationFailure>) {
        let resolved = ResolvedHotkeys::from_settings(hotkeys);
        let (mut failures, active_hotkeys) =
            register_resolved_hotkeys(manager.as_ref(), hotkeys, &resolved);

        let mut handler = Self {
            manager,
            quick_selector_hotkey: resolved.quick_selector,
            notification_hotkey: resolved.notification,
            auto_refine_hotkey: resolved.auto_refine,
            quit_hotkey: resolved.quit,
            undo_hotkey: resolved.undo,
            clip_selector_hotkey: resolved.clip_selector,
            continuous_record_hotkey: resolved.continuous_record,
            continuous_record_undo_hotkey: resolved.continuous_record_undo,
            continuous_record_paste_hotkey: resolved.continuous_record_paste,
            ocr_hotkey: resolved.ocr,
            active_hotkeys,
            favorite_hotkeys: Vec::new(),
        };
        failures.extend(handler.register_favorite_hotkeys(hotkeys, favorite_modes.len()));
        (handler, failures)
    }

    /// ホットキー割り当てを再登録する
    ///
    /// 設定ファイルの再読み込み後など、再起動なしでショートカットを反映する
    ///
    /// OS へ登録済みのホットキーだけを解除し、解除に失敗しても残りの再登録を続ける
    ///
    /// # Arguments
    /// * `hotkeys` - 新しいホットキー割り当て
    /// * `favorite_modes` - お気に入り登録済み変換モード
    ///
    /// # Returns
    /// * `Vec<HotkeyRegistrationFailure>` - 再登録失敗一覧
    pub fn reload(
        &mut self,
        hotkeys: &HotkeySettings,
        favorite_modes: &[RefineMode],
    ) -> Vec<HotkeyRegistrationFailure> {
        for hotkey in std::mem::take(&mut self.active_hotkeys) {
            self.unregister_hotkey(hotkey);
        }
        self.unregister_favorite_hotkeys();

        let resolved = ResolvedHotkeys::from_settings(hotkeys);
        let (mut failures, active_hotkeys) =
            register_resolved_hotkeys(self.manager.as_ref(), hotkeys, &resolved);
        self.active_hotkeys = active_hotkeys;

        self.quick_selector_hotkey = resolved.quick_selector;
        self.notification_hotkey = resolved.notification;
        self.auto_refine_hotkey = resolved.auto_refine;
        self.quit_hotkey = resolved.quit;
        self.undo_hotkey = resolved.undo;
        self.clip_selector_hotkey = resolved.clip_selector;
        self.continuous_record_hotkey = resolved.continuous_record;
        self.continuous_record_undo_hotkey = resolved.continuous_record_undo;
        self.continuous_record_paste_hotkey = resolved.continuous_record_paste;
        self.ocr_hotkey = resolved.ocr;

        failures.extend(self.register_favorite_hotkeys(hotkeys, favorite_modes.len()));
        failures
    }

    /// お気に入り変換モード用ホットキーのみ再登録する
    ///
    /// # Arguments
    /// * `hotkeys` - ホットキー割り当て
    /// * `favorite_count` - 再登録するお気に入りスロット数
    ///
    /// # Returns
    /// * `Vec<HotkeyRegistrationFailure>` - 再登録失敗一覧
    pub fn reload_favorite_slots(
        &mut self,
        hotkeys: &HotkeySettings,
        favorite_count: usize,
    ) -> Vec<HotkeyRegistrationFailure> {
        self.unregister_favorite_hotkeys();
        self.register_favorite_hotkeys(hotkeys, favorite_count)
    }

    /// 固定ホットキーの割り当て一覧を返す
    ///
    /// OS への登録に失敗したものも含み、無効化した割り当てとお気に入りスロットは含まない
    pub(super) fn registered_hotkeys(&self) -> Vec<HotKey> {
        let hotkeys = [
            self.quick_selector_hotkey,
            self.notification_hotkey,
            self.auto_refine_hotkey,
            self.quit_hotkey,
            self.undo_hotkey,
            self.clip_selector_hotkey,
            self.continuous_record_hotkey,
            self.continuous_record_undo_hotkey,
            self.continuous_record_paste_hotkey,
            self.ocr_hotkey,
        ];
        hotkeys.into_iter().flatten().collect()
    }

    /// お気に入り変換モード用ホットキーを OS へ登録する
    fn register_favorite_hotkeys(
        &mut self,
        hotkeys: &HotkeySettings,
        favorite_count: usize,
    ) -> Vec<HotkeyRegistrationFailure> {
        let resolved = super::settings::resolve_favorite_slot_hotkeys(
            hotkeys,
            favorite_count,
            &self.registered_hotkeys(),
        );
        let mut failures = Vec::new();
        for (slot_index, hotkey) in resolved {
            let binding = hotkeys
                .favorite_slot_binding(slot_index)
                .unwrap_or_default();
            if let Some(failure) = try_register_hotkey(
                self.manager.as_ref(),
                favorite_slot_label(slot_index),
                &binding,
                hotkey,
            ) {
                failures.push(failure);
                continue;
            }
            self.favorite_hotkeys
                .push(FavoriteHotkeyBinding { hotkey, slot_index });
        }
        failures
    }

    /// お気に入り変換モード用ホットキーの登録を解除する
    fn unregister_favorite_hotkeys(&mut self) {
        for binding in std::mem::take(&mut self.favorite_hotkeys) {
            self.unregister_hotkey(binding.hotkey);
        }
    }

    /// 単一ホットキーの OS 登録を解除する
    ///
    /// 失敗しても残りの解除と再登録を妨げないよう、ログに残すだけで続行する
    fn unregister_hotkey(&self, hotkey: HotKey) {
        if let Err(error) = self.manager.unregister(hotkey) {
            crate::log_warn!("ホットキーの登録解除に失敗: {error}");
        }
    }

    /// ホットキー ID に対応するお気に入りスロットインデックスを返す
    pub(super) fn favorite_slot_for_hotkey(&self, hotkey_id: u32) -> Option<usize> {
        self.favorite_hotkeys
            .iter()
            .find(|binding| binding.hotkey.id() == hotkey_id)
            .map(|binding| binding.slot_index)
    }
}

// ======================================================================
// 登録ヘルパー
// ======================================================================
/// 固定ホットキー割り当てを OS へ登録する
///
/// 登録失敗一覧と、実際に登録できたホットキーを返す
fn register_resolved_hotkeys(
    manager: &dyn HotkeyRegistrar,
    hotkeys: &HotkeySettings,
    resolved: &ResolvedHotkeys,
) -> (Vec<HotkeyRegistrationFailure>, Vec<HotKey>) {
    let mut failures = Vec::new();
    let mut registered = Vec::new();
    let entries: [(&str, &str, Option<HotKey>); 10] = [
        (
            "quick_selector",
            hotkeys.quick_selector.as_str(),
            resolved.quick_selector,
        ),
        (
            "notification",
            hotkeys.notification.as_str(),
            resolved.notification,
        ),
        (
            "auto_refine",
            hotkeys.auto_refine.as_str(),
            resolved.auto_refine,
        ),
        ("quit", hotkeys.quit.as_str(), resolved.quit),
        ("undo", hotkeys.undo.as_str(), resolved.undo),
        (
            "clip_selector",
            hotkeys.clip_selector.as_str(),
            resolved.clip_selector,
        ),
        (
            "continuous_record",
            hotkeys.continuous_record.as_str(),
            resolved.continuous_record,
        ),
        (
            "continuous_record_undo",
            hotkeys.continuous_record_undo.as_str(),
            resolved.continuous_record_undo,
        ),
        (
            "continuous_record_paste",
            hotkeys.continuous_record_paste.as_str(),
            resolved.continuous_record_paste,
        ),
        ("ocr", hotkeys.ocr.as_str(), resolved.ocr),
    ];

    for (label, binding, hotkey) in entries {
        let Some(hotkey) = hotkey else {
            continue;
        };
        match try_register_hotkey(manager, hotkey_action_label(label), binding, hotkey) {
            Some(failure) => failures.push(failure),
            None => registered.push(hotkey),
        }
    }

    (failures, registered)
}

/// 単一ホットキーの OS 登録を試みる
fn try_register_hotkey(
    manager: &dyn HotkeyRegistrar,
    label: String,
    binding: &str,
    hotkey: HotKey,
) -> Option<HotkeyRegistrationFailure> {
    manager.register(hotkey).err().map(|reason| {
        crate::log_warn!("ホットキー '{label}' ({binding}) の登録に失敗: {reason}");
        HotkeyRegistrationFailure {
            label,
            binding: binding.to_string(),
            reason,
        }
    })
}

/// 固定ホットキー割り当ての表示名を返す
fn hotkey_action_label(key: &str) -> String {
    match key {
        "quick_selector" => "クイックセレクター".to_string(),
        "notification" => "成功通知の切替".to_string(),
        "auto_refine" => "自動変換の切替".to_string(),
        "quit" => "終了".to_string(),
        "undo" => "加工の取り消し".to_string(),
        "clip_selector" => "登録クリップセレクター".to_string(),
        "ocr" => "画面 OCR".to_string(),
        "continuous_record" => "連続記録モードの切替".to_string(),
        "continuous_record_undo" => "連続記録モードの記録取り消し".to_string(),
        "continuous_record_paste" => "連続記録モードの記録貼り付け".to_string(),
        other => other.to_string(),
    }
}

/// お気に入りスロットの表示名を返す
fn favorite_slot_label(slot_index: usize) -> String {
    format!("お気に入り {}", slot_index + 1)
}

/// 登録失敗一覧を通知本文へ整形する
pub(crate) fn format_registration_failures(failures: &[HotkeyRegistrationFailure]) -> String {
    if failures.is_empty() {
        return String::new();
    }
    if failures.len() == 1 {
        let failure = &failures[0];
        return format!(
            "{} ({}) を登録できません: {}",
            failure.label, failure.binding, failure.reason
        );
    }

    let lines: Vec<String> = failures
        .iter()
        .map(|failure| {
            format!(
                "・{} ({}): {}",
                failure.label, failure.binding, failure.reason
            )
        })
        .collect();
    format!(
        "{} 件のホットキーを登録できません:\n{}",
        failures.len(),
        lines.join("\n")
    )
}

/// 登録失敗をデスクトップ通知で表示する
pub(crate) fn notify_registration_failures(failures: &[HotkeyRegistrationFailure]) {
    if failures.is_empty() {
        return;
    }
    let body = truncate_notification_body(&format_registration_failures(failures), 240);
    platform::show_notification("ホットキー", &body);
}

/// 通知本文の最大文字数に合わせて切り詰める
fn truncate_notification_body(body: &str, max_chars: usize) -> String {
    if body.chars().count() <= max_chars {
        return body.to_string();
    }

    let keep = max_chars.saturating_sub(3);
    format!("{}...", body.chars().take(keep).collect::<String>())
}

#[cfg(any(test, feature = "test-helpers"))]
impl HotkeyHandler {
    /// テスト用: OS に触れないインメモリ登録先でハンドラを初期化する
    ///
    /// # Arguments
    /// * `hotkeys` - ホットキー割り当て
    ///
    /// # Returns
    /// * `(Self, Vec<HotkeyRegistrationFailure>)` - ハンドラと登録失敗一覧
    pub(crate) fn new_in_memory(
        hotkeys: &HotkeySettings,
    ) -> (Self, Vec<HotkeyRegistrationFailure>) {
        Self::with_registrar(Box::new(super::FakeRegistrar::new()), hotkeys, &[])
    }
}

#[cfg(test)]
impl HotkeyHandler {
    /// テスト用: 終了ホットキーの ID を返す
    pub(crate) fn quit_hotkey_id(&self) -> u32 {
        self.quit_hotkey.map_or(0, |hotkey| hotkey.id())
    }

    /// テスト用: 自動変換切替ホットキーの ID を返す
    pub(crate) fn auto_refine_hotkey_id(&self) -> u32 {
        self.auto_refine_hotkey.map_or(0, |hotkey| hotkey.id())
    }

    /// テスト用: 通知切替ホットキーの ID を返す
    pub(crate) fn notification_hotkey_id(&self) -> u32 {
        self.notification_hotkey.map_or(0, |hotkey| hotkey.id())
    }

    /// テスト用: 連続記録切替ホットキーの ID を返す
    pub(crate) fn continuous_record_hotkey_id(&self) -> u32 {
        self.continuous_record_hotkey
            .map_or(0, |hotkey| hotkey.id())
    }

    /// テスト用: 連続記録取り消しホットキーの ID を返す
    pub(crate) fn continuous_record_undo_hotkey_id(&self) -> u32 {
        self.continuous_record_undo_hotkey
            .map_or(0, |hotkey| hotkey.id())
    }

    /// テスト用: 連続記録貼り付けホットキーの ID を返す
    pub(crate) fn continuous_record_paste_hotkey_id(&self) -> u32 {
        self.continuous_record_paste_hotkey
            .map_or(0, |hotkey| hotkey.id())
    }

    /// テスト用: 取り消しホットキーの ID を返す
    pub(crate) fn undo_hotkey_id(&self) -> u32 {
        self.undo_hotkey.map_or(0, |hotkey| hotkey.id())
    }

    /// テスト用: お気に入りスロットのホットキー ID を返す
    pub(crate) fn favorite_hotkey_id_at(&self, slot_index: usize) -> Option<u32> {
        self.favorite_hotkeys
            .iter()
            .find(|binding| binding.slot_index == slot_index)
            .map(|binding| binding.hotkey.id())
    }

    /// テスト用: OCR ホットキーの ID を返す
    pub(crate) fn ocr_hotkey_id(&self) -> u32 {
        self.ocr_hotkey.map_or(0, |hotkey| hotkey.id())
    }

    /// テスト用: クイックセレクターホットキーの ID を返す
    pub(crate) fn quick_selector_hotkey_id(&self) -> u32 {
        self.quick_selector_hotkey.map_or(0, |hotkey| hotkey.id())
    }

    /// テスト用: 登録クリップセレクターホットキーの ID を返す
    pub(crate) fn clip_selector_hotkey_id(&self) -> u32 {
        self.clip_selector_hotkey.map_or(0, |hotkey| hotkey.id())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 登録失敗メッセージが単一失敗を整形すること
    #[test]
    fn format_registration_failures_single() {
        let message = format_registration_failures(&[HotkeyRegistrationFailure {
            label: "終了".to_string(),
            binding: "Alt+Shift+Q".to_string(),
            reason: "already registered".to_string(),
        }]);
        assert!(message.contains("終了"));
        assert!(message.contains("Alt+Shift+Q"));
        assert!(message.contains("already registered"));
    }

    /// 登録失敗メッセージが複数失敗を整形すること
    #[test]
    fn format_registration_failures_multiple() {
        let message = format_registration_failures(&[
            HotkeyRegistrationFailure {
                label: "終了".to_string(),
                binding: "Alt+Shift+Q".to_string(),
                reason: "a".to_string(),
            },
            HotkeyRegistrationFailure {
                label: "自動変換の切替".to_string(),
                binding: "Alt+Shift+P".to_string(),
                reason: "b".to_string(),
            },
        ]);
        assert!(message.contains("2 件"));
        assert!(message.contains("・終了"));
        assert!(message.contains("・自動変換の切替"));
    }
}
