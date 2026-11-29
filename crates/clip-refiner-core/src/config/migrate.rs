use super::types::AppConfig;
use crate::consts;

// ======================================================================
// 移行結果
// ======================================================================
/// 設定読み込み後のスキーマ移行結果
#[derive(Debug, Clone)]
pub struct ConfigMigration {
    /// 移行後の設定
    pub config: AppConfig,
    /// スキーマ移行を実行し、ディスクへ書き戻してよい
    pub migrated: bool,
    /// 現行アプリより新しい `version` を検出し、番号のみ現行へ揃えた
    pub newer_version_clamped: bool,
    /// 移行手順が無い `version` を検出し、既存項目を維持した
    pub unsupported_version_kept: bool,
}

// ======================================================================
// 公開関数
// ======================================================================
/// 未対応スキーマ `version` を検出したときのユーザー向けメッセージ
///
/// # Returns
/// * `&'static str` - デスクトップ通知・CLI 向けの固定文言
#[must_use]
pub fn format_unsupported_config_version_message() -> &'static str {
    "未対応の設定スキーマ version を検出した。既存の項目は維持する。ディスク上の version は自動では書き換えない"
}

// ======================================================================
// 移行エントリ
// ======================================================================
/// 保存済み設定を現行スキーマ (`CONFIG_VERSION`) へ揃える
///
/// `version` が現行より新しい場合は既存項目を維持し、`version` 番号のみ現行へ揃える
/// 移行手順が無い番号はデフォルトへ置換せず、既存項目を維持する (ディスクへは自動保存しない)
///
/// # Arguments
/// * `config` - 移行対象の設定
///
/// # Returns
/// * `ConfigMigration` - 移行後の設定と移行メタデータ
pub fn migrate_config(config: AppConfig) -> ConfigMigration {
    migrate_config_to(config, consts::CONFIG_VERSION)
}

/// 指定スキーマ番号へ揃える
///
/// スキーマを変更したら、ここに `migrate_vN_to_vM` を順に適用する分岐を追加する
/// テストでは現行より先の番号を渡し、移行ステップ欠落時の維持方針を検証する
fn migrate_config_to(mut config: AppConfig, target_version: u32) -> ConfigMigration {
    let saved_version = config.version;
    if saved_version == target_version {
        return ConfigMigration {
            config,
            migrated: false,
            newer_version_clamped: false,
            unsupported_version_kept: false,
        };
    }

    config.version = target_version;
    if saved_version > target_version {
        tracing::warn!(
            "設定 version={saved_version} はアプリが対応する version={target_version} より新しい。既存項目を維持し version を現行へ揃える"
        );
        return ConfigMigration {
            config,
            migrated: true,
            newer_version_clamped: true,
            unsupported_version_kept: false,
        };
    }

    tracing::warn!(
        "未対応の設定 version={saved_version} (現行={target_version})。既存項目を維持する。ディスクへは自動保存しない"
    );
    ConfigMigration {
        config,
        migrated: false,
        newer_version_clamped: false,
        unsupported_version_kept: true,
    }
}

// ======================================================================
// テスト
// ======================================================================
#[cfg(test)]
mod tests {
    use super::*;
    use crate::refiner::RefineMode;

    /// 現行バージョンの設定は移行不要となるようにすること
    #[test]
    fn migrate_current_version_is_noop() {
        let result = migrate_config(AppConfig::default());
        assert!(!result.migrated);
        assert!(!result.newer_version_clamped);
        assert!(!result.unsupported_version_kept);
        assert_eq!(result.config.version, consts::CONFIG_VERSION);
    }

    /// 現行より新しい version は既存項目を維持し version 番号のみ現行へ揃えるようにすること
    #[test]
    fn migrate_newer_version_clamps_version_and_preserves_settings() {
        let config = AppConfig {
            version: consts::CONFIG_VERSION + 1,
            mode: RefineMode::Trim,
            interval_ms: 500,
            history_enabled: true,
            ..Default::default()
        };
        let result = migrate_config(config);
        assert!(result.migrated);
        assert!(result.newer_version_clamped);
        assert_eq!(result.config.version, consts::CONFIG_VERSION);
        assert_eq!(result.config.mode, RefineMode::Trim);
        assert_eq!(result.config.interval_ms, 500);
        assert!(result.config.history_enabled);
    }

    /// 移行手順が無い version はデフォルトへ置換せず既存項目を維持すること
    #[test]
    fn migrate_missing_step_keeps_settings_without_marking_migrated() {
        let config = AppConfig {
            version: 0,
            mode: RefineMode::Trim,
            interval_ms: 500,
            history_enabled: true,
            ..Default::default()
        };
        let result = migrate_config(config);
        assert!(!result.migrated);
        assert!(!result.newer_version_clamped);
        assert!(result.unsupported_version_kept);
        assert_eq!(result.config.version, consts::CONFIG_VERSION);
        assert_eq!(result.config.mode, RefineMode::Trim);
        assert_eq!(result.config.interval_ms, 500);
        assert!(result.config.history_enabled);
    }

    /// 新規の既定設定ではコピー時の自動変換を無効とすること
    #[test]
    fn default_config_disables_auto_refine() {
        assert!(!AppConfig::default().auto_refine_enabled);
    }

    /// 未対応 version の案内文言が既存維持を伝えること
    #[test]
    fn format_unsupported_config_version_message_mentions_keep() {
        let message = format_unsupported_config_version_message();
        assert!(message.contains("未対応"));
        assert!(message.contains("既存"));
        assert!(message.contains("自動では書き換えない"));
    }
}
