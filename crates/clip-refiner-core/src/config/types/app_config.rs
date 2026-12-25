use std::sync::Arc;

use serde::{Deserialize, Serialize};

use super::favorites::{FavoriteMoveDirection, FavoriteToggleResult};
use super::hotkeys::HotkeySettings;
use super::monitor::MonitorMode;
use super::notification::NotificationSettings;
use super::regex::RegexSettings;
use super::registered_clip::{
    AddRegisteredClipError, RegisteredClip, ResolvedClip, UpdateRegisteredClipError,
};
use super::selector_webview::{SelectorWebviewRetention, default_selector_webview_idle_minutes};
use crate::consts;
use crate::error::ConfigError;
use crate::refiner::RefineMode;

/// 設定ファイルに `version` が無い場合のデシリアライズ用デフォルト
fn default_config_version() -> u32 {
    consts::CONFIG_VERSION
}

/// 変換モードの既定値を返す
///
/// # Returns
/// * `RefineMode` - 常に `RefineMode::UrlDecode`
fn default_mode() -> RefineMode {
    RefineMode::UrlDecode
}

/// 監視周期の既定値を返す
///
/// # Returns
/// * `u64` - 監視周期 (ミリ秒)
fn default_interval_ms() -> u64 {
    1000
}

/// 履歴の最大保持数を返す
///
/// # Returns
/// * `usize` - 履歴の最大保持数
fn default_history_limit() -> usize {
    consts::DEFAULT_HISTORY_LIMIT
}

/// 除外形式の維持の既定値 (有効) を返す
///
/// # Returns
/// * `bool` - 常に `true`
fn default_keep_clipboard_exclusion() -> bool {
    true
}

/// 連続記録の最大保持数を返す
///
/// # Returns
/// * `usize` - 連続記録の最大保持数
fn default_continuous_record_limit() -> usize {
    consts::DEFAULT_CONTINUOUS_RECORD_LIMIT
}

// ======================================================================
// アプリケーション設定
// ======================================================================
/// アプリケーションの設定情報
///
/// TOML ファイルとして保存・読み込みされるアプリケーション全体の構成設定
///
/// `bool` 項目は `config.toml` のキーと 1 対 1 に対応する独立した切り替えのため、まとめない
#[derive(Debug, Clone, Serialize, Deserialize)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "`bool` 項目は `config.toml` のキーと 1 対 1 に対応する独立した切り替えのため、まとめない"
)]
pub struct AppConfig {
    /// 設定ファイルのスキーマバージョン
    #[serde(default = "default_config_version")]
    pub version: u32,
    /// コピー時に自動変換するかどうか (新規設定は無効)
    ///
    /// `continuous_record_enabled` とは同時に有効にならない
    #[serde(default)]
    pub auto_refine_enabled: bool,
    /// 最後に使用した(または常駐時に使用する)変換モード
    #[serde(default = "default_mode")]
    pub mode: RefineMode,
    /// 監視時に順に適用する変換モードの連鎖 (空の場合は `mode` のみを使用)
    #[serde(default)]
    pub pipeline: Vec<RefineMode>,
    /// 監視周期(ミリ秒)。ポーリング方式の場合に使用される
    #[serde(default = "default_interval_ms")]
    pub interval_ms: u64,
    /// 使用する監視方式 (`Event` 既定。`Polling` も可)
    #[serde(default)]
    pub monitor_mode: MonitorMode,
    /// セレクター `WebView` の保持方針 (`Keep` 既定)
    #[serde(default)]
    pub selector_webview_retention: SelectorWebviewRetention,
    /// `DisposeAfterIdle` 時に非表示から破棄するまでの分数
    #[serde(default = "default_selector_webview_idle_minutes")]
    pub selector_webview_idle_minutes: u64,
    /// 履歴機能が有効かどうか
    #[serde(default)]
    pub history_enabled: bool,
    /// 手動加工・登録クリップのコピーで除外形式を付けるかどうか
    ///
    /// 元がパスワードマネージャー等の除外形式付きの手動加工と、登録クリップのコピーに、
    /// Win+V 履歴・クラウド同期・監視から除外する形式を付けて書き込む
    #[serde(default = "default_keep_clipboard_exclusion")]
    pub keep_clipboard_exclusion: bool,
    /// 連続記録モード (監視時は加工せず元テキストを記録)
    ///
    /// `auto_refine_enabled` とは同時に有効にならない
    #[serde(default)]
    pub continuous_record_enabled: bool,
    /// 連続記録の最大保持件数
    #[serde(default = "default_continuous_record_limit")]
    pub continuous_record_limit: usize,
    /// クリップボード履歴の最大保持件数
    #[serde(default = "default_history_limit")]
    pub history_limit: usize,
    /// 通知の内容設定
    #[serde(default)]
    pub notification_settings: NotificationSettings,
    /// グローバルホットキー設定
    #[serde(default)]
    pub hotkeys: HotkeySettings,
    /// 正規表現加工用のプリセット一覧
    #[serde(default)]
    pub regex: RegexSettings,
    /// クリップボードへコピーする登録クリップ (`registered-clips.dat` に保存)
    ///
    /// 本文は `text_ciphertext` のみ保持し、平文は常駐させない
    #[serde(skip)]
    pub clips: Vec<RegisteredClip>,
    /// お気に入り登録した変換モード (登録順)
    #[serde(default)]
    pub favorite_modes: Vec<RefineMode>,
}

impl Default for AppConfig {
    /// デフォルトのアプリケーション設定を生成する
    ///
    /// # Returns
    /// * `Self` - 標準的な動作環境のためのデフォルト設定
    fn default() -> Self {
        Self {
            version: consts::CONFIG_VERSION,
            auto_refine_enabled: false,
            mode: default_mode(),
            pipeline: Vec::new(),
            interval_ms: default_interval_ms(),
            monitor_mode: MonitorMode::default(),
            selector_webview_retention: SelectorWebviewRetention::default(),
            selector_webview_idle_minutes: consts::DEFAULT_SELECTOR_WEBVIEW_IDLE_MINUTES,
            history_enabled: false,
            keep_clipboard_exclusion: true,
            continuous_record_enabled: false,
            continuous_record_limit: consts::DEFAULT_CONTINUOUS_RECORD_LIMIT,
            history_limit: consts::DEFAULT_HISTORY_LIMIT,
            notification_settings: NotificationSettings::default(),
            hotkeys: HotkeySettings::default(),
            regex: RegexSettings::default(),
            clips: Vec::new(),
            favorite_modes: Vec::new(),
        }
    }
}

impl AppConfig {
    /// 読み込み直後の後処理: スキーマ移行・値クランプ・ホットキー検証
    ///
    /// # Arguments
    /// * `self` - 読み込み直後の設定
    ///
    /// # Returns
    /// * `ConfigMigration` - 後処理済み設定と移行メタデータ
    pub fn prepare_loaded(self) -> super::super::migrate::ConfigMigration {
        let mut migration = super::super::migrate::migrate_config(self);
        migration.config.clamp_values();
        migration.config.normalize_clips();
        migration.config.normalize_favorite_modes();
        migration.config.normalize_pipeline();
        migration.config.normalize_exclusive_modes();
        migration.config.regex.normalize();
        migration.config.hotkeys.fix_invalid();
        migration
    }

    /// 保存前の正規化: 数値クランプ・各項目の正規化を行い、スキーマバージョンを現行へ更新
    ///
    /// # Arguments
    /// * `self` - 正規化対象の設定
    pub fn normalize(&mut self) {
        self.clamp_values();
        self.normalize_clips();
        self.normalize_favorite_modes();
        self.normalize_pipeline();
        self.normalize_exclusive_modes();
        self.regex.normalize();
        self.version = consts::CONFIG_VERSION;
    }

    /// 自動変換と連続記録が同時に有効な場合、連続記録を優先して自動変換を無効にする
    ///
    /// 連続記録中は従来から自動変換が動かないため、実際の挙動に合わせた補正になる
    pub(crate) fn normalize_exclusive_modes(&mut self) {
        if self.auto_refine_enabled && self.continuous_record_enabled {
            self.auto_refine_enabled = false;
        }
    }

    /// 数値項目を許容範囲内に収める
    pub(crate) fn clamp_values(&mut self) {
        self.history_limit = self
            .history_limit
            .clamp(consts::MIN_HISTORY_LIMIT, consts::MAX_HISTORY_LIMIT);
        self.continuous_record_limit = self.continuous_record_limit.clamp(
            consts::MIN_CONTINUOUS_RECORD_LIMIT,
            consts::MAX_CONTINUOUS_RECORD_LIMIT,
        );
        self.interval_ms = self
            .interval_ms
            .clamp(consts::MIN_INTERVAL_MS, consts::MAX_INTERVAL_MS);
        self.selector_webview_idle_minutes = self.selector_webview_idle_minutes.clamp(
            consts::MIN_SELECTOR_WEBVIEW_IDLE_MINUTES,
            consts::MAX_SELECTOR_WEBVIEW_IDLE_MINUTES,
        );
    }

    /// 登録クリップを許容範囲内に正規化する
    ///
    /// テキスト本文は暗号文の有無のみで判定し、平文へ復号しない
    pub(crate) fn normalize_clips(&mut self) {
        use super::super::registered_images::{
            format_registered_image_label, load_registered_image, registered_image_exists,
        };

        self.clips.retain(|entry| {
            if let Some(ref image_file) = entry.image_file {
                registered_image_exists(image_file)
            } else {
                !entry.text_ciphertext.is_empty()
            }
        });
        if self.clips.len() > consts::MAX_REGISTERED_CLIPS {
            self.clips.truncate(consts::MAX_REGISTERED_CLIPS);
        }
        for entry in &mut self.clips {
            if entry.label.trim().is_empty() {
                entry.label = if let Some(ref image_file) = entry.image_file {
                    load_registered_image(image_file).map_or_else(
                        |_| "登録画像".to_string(),
                        |(width, height, _)| format_registered_image_label(width, height),
                    )
                } else if entry.preview.is_empty() {
                    "登録クリップ".to_string()
                } else {
                    entry.preview.chars().take(20).collect::<String>()
                };
            }
            let char_count = entry.label.chars().count();
            if char_count > consts::MAX_REGISTERED_CLIP_LABEL_CHARS {
                entry.label = entry
                    .label
                    .chars()
                    .take(consts::MAX_REGISTERED_CLIP_LABEL_CHARS)
                    .collect();
            }
        }
    }

    /// 指定インデックスの登録クリップボード内容を返す
    ///
    /// テキスト件は都度復号し、`SecretString` として返す (平文はストアに残さない)
    ///
    /// # Arguments
    /// * `self` - 参照元の設定
    /// * `index` - 登録クリップのインデックス
    ///
    /// # Returns
    /// * `Option<ResolvedClip>` - コピー用の解決済み内容。範囲外や復号失敗の場合は `None`
    pub fn resolve_registered_clip(&self, index: usize) -> Option<ResolvedClip> {
        let entry = self.clips.get(index)?;
        if let Some(ref image_file) = entry.image_file {
            let (width, height, rgba) =
                super::super::registered_images::load_registered_image(image_file)
                    .inspect_err(|err| tracing::error!("登録画像の読み込みに失敗: {err:?}"))
                    .ok()?;
            Some(ResolvedClip::Image {
                width,
                height,
                rgba,
            })
        } else {
            let text = super::super::registered_clips::decrypt_registered_clip_text(
                &entry.text_ciphertext,
            )
            .inspect_err(|err| tracing::error!("登録クリップ本文の読み込みに失敗: {err:?}"))
            .ok()?;
            Some(ResolvedClip::Text(text))
        }
    }

    /// クリップボードの内容を登録クリップとして追加する
    ///
    /// 検証後に本文を暗号化し、平文は保持しない
    ///
    /// # Arguments
    /// * `self` - 追加先の設定
    /// * `text` - 登録するテキスト
    ///
    /// # Returns
    /// * `Result<(), AddRegisteredClipError>` - 追加に成功した場合は `Ok(())`
    ///
    /// # Errors
    /// 空文字、サイズ超過、件数上限、暗号化失敗のいずれか
    pub fn add_registered_clip(
        &mut self,
        text: impl Into<String>,
    ) -> Result<(), AddRegisteredClipError> {
        use crate::security::is_within_clipboard_limit;

        let text = text.into();
        if text.trim().is_empty() {
            return Err(AddRegisteredClipError::Empty);
        }
        if !is_within_clipboard_limit(&text) {
            return Err(AddRegisteredClipError::TooLarge);
        }
        if self.clips.len() >= consts::MAX_REGISTERED_CLIPS {
            return Err(AddRegisteredClipError::LimitReached);
        }

        let (text_ciphertext, preview) =
            super::super::registered_clips::encrypt_registered_clip_text(&text).map_err(|err| {
                tracing::error!("登録クリップの暗号化に失敗: {:?}", err);
                AddRegisteredClipError::EncryptFailed
            })?;

        self.clips.push(RegisteredClip {
            label: String::new(),
            preview,
            text_ciphertext: text_ciphertext.into(),
            image_file: None,
            template: false,
            counter: 0,
        });
        self.normalize_clips();
        Ok(())
    }

    /// クリップボードの画像を登録画像として追加する
    ///
    /// # Arguments
    /// * `self` - 追加先の設定
    /// * `width` - 画像幅 (ピクセル)
    /// * `height` - 画像高さ (ピクセル)
    /// * `rgba` - RGBA ピクセル列
    ///
    /// # Returns
    /// * `Result<(), AddRegisteredClipError>` - 追加に成功した場合は `Ok(())`
    ///
    /// # Errors
    /// 件数上限、画像サイズ超過、保存失敗のいずれか
    pub fn add_registered_image(
        &mut self,
        width: u32,
        height: u32,
        rgba: &[u8],
    ) -> Result<(), AddRegisteredClipError> {
        if self.clips.len() >= consts::MAX_REGISTERED_CLIPS {
            return Err(AddRegisteredClipError::LimitReached);
        }

        // 画素の検証と保存を分け、書き込みや鍵の失敗を形式不正と扱わない
        let classify = |err: ConfigError, otherwise: AddRegisteredClipError| {
            tracing::error!("登録画像の保存に失敗: {:?}", err);
            if err.to_string().contains("上限") {
                AddRegisteredClipError::ImageTooLarge
            } else {
                otherwise
            }
        };
        super::super::registered_images::validate_rgba_buffer(width, height, rgba)
            .map_err(|err| classify(err, AddRegisteredClipError::ImageInvalid))?;
        let image_file =
            super::super::registered_images::save_registered_image(width, height, rgba)
                .map_err(|err| classify(err, AddRegisteredClipError::ImageSaveFailed))?;

        self.clips.push(RegisteredClip {
            label: String::new(),
            preview: String::new(),
            text_ciphertext: Arc::default(),
            image_file: Some(image_file),
            template: false,
            counter: 0,
        });
        self.normalize_clips();
        Ok(())
    }

    /// 指定インデックスの登録クリップを削除する
    ///
    /// 画像登録の場合は関連ファイルも削除する
    ///
    /// # Arguments
    /// * `self` - 削除対象の設定
    /// * `index` - 削除する登録クリップのインデックス
    ///
    /// # Returns
    /// * `bool` - 削除できた場合は `true`。範囲外の場合は `false`
    pub fn remove_registered_clip(&mut self, index: usize) -> bool {
        if index >= self.clips.len() {
            return false;
        }
        if let Some(image_file) = self.clips[index].image_file.clone() {
            super::super::registered_images::delete_registered_image(&image_file);
        }
        self.clips.remove(index);
        self.normalize_clips();
        true
    }

    /// 指定インデックスのテキスト登録クリップのラベルと本文を更新する
    ///
    /// 検証後に本文を暗号化し、プレビューを作り直す。暗号化に失敗した場合は元の内容を保つ
    /// ラベルが空白のみの場合は、新しいプレビューから補完する。テンプレート指定と表示順は変えない
    ///
    /// # Arguments
    /// * `self` - 更新対象の設定
    /// * `index` - 対象の登録クリップのインデックス
    /// * `label` - 新しい表示ラベル
    /// * `text` - 新しい本文
    ///
    /// # Returns
    /// * `Result<(), UpdateRegisteredClipError>` - 更新に成功した場合は `Ok(())`
    ///
    /// # Errors
    /// 範囲外、画像登録、空文字、サイズ超過、暗号化失敗のいずれか
    pub fn update_registered_clip(
        &mut self,
        index: usize,
        label: &str,
        text: &str,
    ) -> Result<(), UpdateRegisteredClipError> {
        use crate::security::is_within_clipboard_limit;

        let Some(clip) = self.clips.get(index) else {
            return Err(UpdateRegisteredClipError::NotFound);
        };
        if clip.is_image() {
            return Err(UpdateRegisteredClipError::ImageClip);
        }
        if text.trim().is_empty() {
            return Err(UpdateRegisteredClipError::Empty);
        }
        if !is_within_clipboard_limit(text) {
            return Err(UpdateRegisteredClipError::TooLarge);
        }

        let (text_ciphertext, preview) =
            super::super::registered_clips::encrypt_registered_clip_text(text).map_err(|err| {
                tracing::error!("登録クリップの暗号化に失敗: {:?}", err);
                UpdateRegisteredClipError::EncryptFailed
            })?;

        let clip = &mut self.clips[index];
        clip.label = label.trim().to_string();
        clip.preview = preview;
        clip.text_ciphertext = text_ciphertext.into();
        self.normalize_clips();
        Ok(())
    }

    /// 指定インデックスのテキスト登録クリップのテンプレート展開を切り替える
    ///
    /// # Arguments
    /// * `self` - 更新対象の設定
    /// * `index` - 対象の登録クリップのインデックス
    /// * `enabled` - テンプレートとして展開するかどうか
    ///
    /// # Returns
    /// * `bool` - 変更した場合は `true`。範囲外・画像登録・値が同じ場合は `false`
    pub fn set_registered_clip_template(&mut self, index: usize, enabled: bool) -> bool {
        let Some(clip) = self.clips.get_mut(index) else {
            return false;
        };
        if clip.is_image() || clip.template == enabled {
            return false;
        }
        clip.template = enabled;
        true
    }

    /// 指定インデックスのテキスト登録クリップの `{counter}` の連番を設定する
    ///
    /// コピーで払い出した値の記録と、0 へのリセットの両方に使う
    ///
    /// # Arguments
    /// * `self` - 更新対象の設定
    /// * `index` - 対象の登録クリップのインデックス
    /// * `value` - 最後に払い出した連番 (0 はリセット)
    ///
    /// # Returns
    /// * `bool` - 変更した場合は `true`。範囲外・画像登録・値が同じ場合は `false`
    pub fn set_registered_clip_counter(&mut self, index: usize, value: u64) -> bool {
        let Some(clip) = self.clips.get_mut(index) else {
            return false;
        };
        if clip.is_image() || clip.counter == value {
            return false;
        }
        clip.counter = value;
        true
    }

    /// 指定インデックスの登録クリップを1つ上または下へ移動する
    ///
    /// # Arguments
    /// * `self` - 更新対象の設定
    /// * `index` - 移動する登録クリップのインデックス
    /// * `direction` - 移動方向
    ///
    /// # Returns
    /// * `bool` - 移動できた場合は `true`。範囲外または端で移動できない場合は `false`
    pub fn move_registered_clip(&mut self, index: usize, direction: FavoriteMoveDirection) -> bool {
        if index >= self.clips.len() {
            return false;
        }
        let target = match direction {
            FavoriteMoveDirection::Up if index > 0 => index - 1,
            FavoriteMoveDirection::Down if index + 1 < self.clips.len() => index + 1,
            _ => return false,
        };
        self.clips.swap(index, target);
        true
    }

    /// 監視時に適用する変換モード列を返す
    ///
    /// `pipeline` が空の場合は `mode` のみ、それ以外は `pipeline` をそのまま返す
    ///
    /// # Arguments
    /// * `self` - 参照元の設定
    ///
    /// # Returns
    /// * `Vec<RefineMode>` - 適用する変換モード列
    pub fn effective_pipeline(&self) -> Vec<RefineMode> {
        if self.pipeline.is_empty() {
            vec![self.mode]
        } else {
            self.pipeline.clone()
        }
    }

    /// 加工パイプラインが有効かどうか (`pipeline` が空でない)
    ///
    /// # Arguments
    /// * `self` - 参照元の設定
    ///
    /// # Returns
    /// * `bool` - `pipeline` が 1 件以上ある場合は `true`
    pub fn is_pipeline_active(&self) -> bool {
        !self.pipeline.is_empty()
    }

    /// 加工パイプラインを許容範囲内に正規化する
    ///
    /// 画像出力モードは末尾1つのみ残し、それ以外の位置からは除去する
    /// 段数が上限を超える場合は画像出力モードを残し、テキスト加工の超過分を切り捨てる
    pub(crate) fn normalize_pipeline(&mut self) {
        let image_mode = self
            .pipeline
            .iter()
            .rfind(|mode| mode.produces_image())
            .copied();
        self.pipeline.retain(|mode| !mode.produces_image());
        let text_limit = consts::MAX_PIPELINE_LENGTH - usize::from(image_mode.is_some());
        self.pipeline.truncate(text_limit);
        if let Some(image_mode) = image_mode {
            self.pipeline.push(image_mode);
        }
    }

    /// お気に入り変換モードを許容範囲内に正規化する
    pub(crate) fn normalize_favorite_modes(&mut self) {
        use std::collections::HashSet;

        let mut seen = HashSet::new();
        self.favorite_modes.retain(|mode| {
            if seen.contains(mode) {
                false
            } else {
                seen.insert(*mode);
                true
            }
        });
        if self.favorite_modes.len() > consts::MAX_FAVORITE_MODES {
            self.favorite_modes.truncate(consts::MAX_FAVORITE_MODES);
        }
    }

    /// 指定モードがお気に入り登録済みかどうか
    ///
    /// # Arguments
    /// * `self` - 参照元の設定
    /// * `mode` - 判定対象の変換モード
    ///
    /// # Returns
    /// * `bool` - お気に入り登録済みの場合は `true`
    pub fn is_favorite_mode(&self, mode: RefineMode) -> bool {
        self.favorite_modes.contains(&mode)
    }

    /// お気に入り変換モードの登録状態を切り替える
    ///
    /// # Arguments
    /// * `self` - 更新対象の設定
    /// * `mode` - 切り替え対象の変換モード
    ///
    /// # Returns
    /// * `FavoriteToggleResult` - 追加、削除、上限到達のいずれか
    pub fn toggle_favorite_mode(&mut self, mode: RefineMode) -> FavoriteToggleResult {
        if let Some(index) = self.favorite_modes.iter().position(|m| *m == mode) {
            self.favorite_modes.remove(index);
            FavoriteToggleResult::Removed
        } else if self.favorite_modes.len() >= consts::MAX_FAVORITE_MODES {
            FavoriteToggleResult::LimitReached
        } else {
            self.favorite_modes.push(mode);
            FavoriteToggleResult::Added
        }
    }

    /// お気に入り変換モードの表示順を1つ移動する
    ///
    /// # Arguments
    /// * `self` - 更新対象の設定
    /// * `mode` - 移動対象の変換モード
    /// * `direction` - 移動方向
    ///
    /// # Returns
    /// * `bool` - 移動できた場合は `true`
    pub fn move_favorite_mode(
        &mut self,
        mode: RefineMode,
        direction: FavoriteMoveDirection,
    ) -> bool {
        let Some(index) = self.favorite_modes.iter().position(|m| *m == mode) else {
            return false;
        };
        let target = match direction {
            FavoriteMoveDirection::Up if index > 0 => index - 1,
            FavoriteMoveDirection::Down if index + 1 < self.favorite_modes.len() => index + 1,
            _ => return false,
        };
        self.favorite_modes.swap(index, target);
        true
    }
}
