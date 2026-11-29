use serde::{Deserialize, Serialize};

use crate::consts;

// ======================================================================
// 通知設定
// ======================================================================
/// 通知の内容に関する設定
///
/// どのタイミングでどのような通知を表示するかを制御する。エラー通知は `enabled` に関わらず常に表示する
#[allow(
    clippy::struct_excessive_bools,
    reason = "`config.toml` の通知キーと 1 対 1 に対応する独立した切り替えのため、まとめない"
)]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NotificationSettings {
    /// デスクトップ通知の有効/無効 (エラー通知は常に表示)
    #[serde(default)]
    pub enabled: bool,
    /// 加工完了時に通知するかどうか
    #[serde(
        default = "consts::default_true",
        rename(serialize = "notifyProcess", deserialize = "notify_process"),
        alias = "notifyProcess"
    )]
    pub notify_process: bool,
    /// 自動変換の切替時に通知するかどうか
    #[serde(
        default = "consts::default_true",
        rename(serialize = "notifyAutoRefine", deserialize = "notify_auto_refine"),
        alias = "notifyAutoRefine"
    )]
    pub notify_auto_refine: bool,
    /// 履歴復元時に通知するかどうか
    #[serde(
        default = "consts::default_true",
        rename(
            serialize = "notifyHistoryRestore",
            deserialize = "notify_history_restore"
        ),
        alias = "notifyHistoryRestore"
    )]
    pub notify_history_restore: bool,
    /// OCR 完了時に通知するかどうか
    #[serde(
        default = "consts::default_true",
        rename(serialize = "notifyOcr", deserialize = "notify_ocr"),
        alias = "notifyOcr"
    )]
    pub notify_ocr: bool,
    /// 登録クリップ操作時に通知するかどうか
    #[serde(
        default = "consts::default_true",
        rename(
            serialize = "notifyRegisteredClip",
            deserialize = "notify_registered_clip"
        ),
        alias = "notifyRegisteredClip"
    )]
    pub notify_registered_clip: bool,
    /// お気に入り操作時に通知するかどうか
    #[serde(
        default = "consts::default_true",
        rename(serialize = "notifyFavorites", deserialize = "notify_favorites"),
        alias = "notifyFavorites"
    )]
    pub notify_favorites: bool,
    /// 連続記録操作時に通知するかどうか
    #[serde(
        default = "consts::default_true",
        rename(
            serialize = "notifyContinuousRecord",
            deserialize = "notify_continuous_record"
        ),
        alias = "notifyContinuousRecord"
    )]
    pub notify_continuous_record: bool,
    /// 通知にクリップボードの内容を含めるかどうか
    #[serde(
        default,
        rename(serialize = "notifyResult", deserialize = "notify_result"),
        alias = "notifyResult"
    )]
    pub notify_result: bool,
}

impl Default for NotificationSettings {
    /// デフォルトの通知設定を生成する
    ///
    /// # Returns
    /// * `Self` - 通知オフ・内容表示オフ・その他サブ設定はオンのデフォルト設定
    fn default() -> Self {
        Self {
            enabled: false,
            notify_process: true,
            notify_auto_refine: true,
            notify_history_restore: true,
            notify_ocr: true,
            notify_registered_clip: true,
            notify_favorites: true,
            notify_continuous_record: true,
            notify_result: false,
        }
    }
}
