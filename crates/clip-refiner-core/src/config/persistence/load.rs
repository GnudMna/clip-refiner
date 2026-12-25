//! 設定ファイルの読み込み・再読み込み

use std::fs;
use std::io;
use std::path::Path;
use std::thread;
use std::time::Duration;

use super::super::paths::get_config_file_path;
use super::super::permissions::restrict_private_file_permissions;
use super::super::registered_clips::{is_clip_store_key_available, load_registered_clips};
use super::super::types::AppConfig;
use super::super::unknown_keys::{collect_unknown_config_keys, warn_unknown_config_keys};
use super::outcome::{ConfigDiskReload, ConfigLoadFallback, ConfigLoadOutcome, ConfigReloadError};

// ======================================================================
// 定数
// ======================================================================
/// 起動時の読み込みの最大試行回数
///
/// 自動起動直後はウイルス対策ソフトのスキャンなどで占有が長引くため、再読み込みや保存より長く待つ
const STARTUP_READ_ATTEMPTS: u32 = 20;
/// 常駐中の読み込み (再読み込み・保存前の読み込み) の最大試行回数
pub(super) const RESIDENT_READ_ATTEMPTS: u32 = 4;
/// 読み取り再試行までの待ち時間
const READ_RETRY_INTERVAL: Duration = Duration::from_millis(100);

impl AppConfig {
    /// 設定ファイルを読み込む
    ///
    /// 存在しない場合はデフォルト設定を生成し、説明コメント付きの `config.toml` を保存する
    /// 読み込みや解析に失敗した場合はデフォルト設定を返し、[`ConfigLoadOutcome::fallback`] に理由を格納する
    /// 読み取りに失敗した場合は、約 2 秒まで再試行する
    /// 解析に失敗した場合 (UTF-8 として不正な場合を含む) は元ファイルを `config.toml.bak` へ退避する
    /// 認識できないキーは [`ConfigLoadOutcome::unknown_keys`] に格納し、読み込み自体は継続する
    /// 移行手順が無い `version` はデフォルトへ置換せず、既存項目を維持する
    ///
    /// # Returns
    /// * `ConfigLoadOutcome` - 読み込んだ設定と、フォールバック時の理由・未知キー・未対応 version の有無
    pub fn load() -> ConfigLoadOutcome {
        let config_path = match get_config_file_path() {
            Ok(path) => path,
            Err(e) => {
                let fallback = ConfigLoadFallback {
                    error: ConfigReloadError::Path(e.to_string()),
                    backup_created: false,
                };
                tracing::error!("{}", fallback.user_message());
                return ConfigLoadOutcome {
                    config: Self::default(),
                    fallback: Some(fallback),
                    unknown_keys: Vec::new(),
                    unsupported_version_kept: false,
                    registered_clips_key_unavailable: false,
                };
            }
        };

        if !config_path.exists() {
            let (config, registered_clips_key_unavailable) =
                Self::create_initial_config(&config_path);
            return ConfigLoadOutcome {
                config,
                fallback: None,
                unknown_keys: Vec::new(),
                unsupported_version_kept: false,
                registered_clips_key_unavailable,
            };
        }

        let content = match read_config_with_retry(&config_path, STARTUP_READ_ATTEMPTS) {
            Ok(c) => c,
            // UTF-8 として不正な内容は待っても読めないため、解析失敗と同じく扱う
            Err(e) if e.kind() == io::ErrorKind::InvalidData => {
                return Self::parse_failure_outcome(&config_path, e.to_string());
            }
            Err(e) => {
                return Self::fallback_outcome(ConfigLoadFallback {
                    error: ConfigReloadError::Read(e.to_string()),
                    backup_created: false,
                });
            }
        };

        match parse_config_toml(&content) {
            Ok(parsed) => {
                warn_unknown_config_keys(&parsed.unknown_keys);
                let finished = finish_loading(parsed.config);
                apply_version_notices(&finished);
                if finished.migrated
                    && !finished.unsupported_version_kept
                    && let Err(e) = finished.config.save()
                {
                    tracing::warn!("移行後の設定保存に失敗: {:?}", e);
                }
                ConfigLoadOutcome {
                    config: finished.config,
                    fallback: None,
                    unknown_keys: parsed.unknown_keys,
                    unsupported_version_kept: finished.unsupported_version_kept,
                    registered_clips_key_unavailable: finished.registered_clips_key_unavailable,
                }
            }
            Err(e) => Self::parse_failure_outcome(&config_path, e.to_string()),
        }
    }

    /// ディスク上の設定ファイルを再読み込みする
    ///
    /// スキーマ移行を行った場合や、読み込めない登録クリップを除いた場合は、その内容を保存する (未対応 version の場合は保存しない)
    ///
    /// # Returns
    /// * `Result<ConfigDiskReload, ConfigReloadError>` - 読み込んだ設定と移行・警告メタデータ
    ///
    /// # Errors
    /// 設定ファイルパスの取得失敗、ファイルが存在しない、読み取り失敗、TOML 解析失敗、
    /// 設定項目が 1 つも無いのいずれか
    pub fn reload_from_disk() -> Result<ConfigDiskReload, ConfigReloadError> {
        let config_path =
            get_config_file_path().map_err(|e| ConfigReloadError::Path(e.to_string()))?;

        if !config_path.exists() {
            return Err(ConfigReloadError::NotFound);
        }

        let content =
            read_config_with_retry(&config_path, RESIDENT_READ_ATTEMPTS).map_err(|e| {
                if e.kind() == io::ErrorKind::InvalidData {
                    ConfigReloadError::Parse(e.to_string())
                } else {
                    ConfigReloadError::Read(e.to_string())
                }
            })?;

        // エディタが上書きする途中の空の本文を反映すると、全項目が既定値になり履歴も消える
        if has_no_settings(&content) {
            return Err(ConfigReloadError::Parse("設定項目がありません".to_string()));
        }

        let parsed =
            parse_config_toml(&content).map_err(|e| ConfigReloadError::Parse(e.to_string()))?;
        warn_unknown_config_keys(&parsed.unknown_keys);

        let finished = finish_loading(parsed.config);
        apply_version_notices(&finished);
        if finished.migrated
            && !finished.unsupported_version_kept
            && let Err(e) = finished.config.save()
        {
            tracing::warn!("移行後の設定保存に失敗: {:?}", e);
        }

        Ok(ConfigDiskReload {
            config: finished.config,
            migrated: finished.migrated,
            newer_version_clamped: finished.newer_version_clamped,
            unsupported_version_kept: finished.unsupported_version_kept,
            unknown_keys: parsed.unknown_keys,
        })
    }

    /// 解析できない設定ファイルを退避し、デフォルトへフォールバックした結果を返す
    fn parse_failure_outcome(config_path: &Path, detail: String) -> ConfigLoadOutcome {
        let backup_created = backup_corrupted_config(config_path);
        Self::fallback_outcome(ConfigLoadFallback {
            error: ConfigReloadError::Parse(detail),
            backup_created,
        })
    }

    /// デフォルトへフォールバックした読み込み結果を返す
    fn fallback_outcome(fallback: ConfigLoadFallback) -> ConfigLoadOutcome {
        tracing::error!("{}", fallback.user_message());
        let (config, registered_clips_key_unavailable) = Self::default_with_stored_clips();
        ConfigLoadOutcome {
            config,
            fallback: Some(fallback),
            unknown_keys: Vec::new(),
            unsupported_version_kept: false,
            registered_clips_key_unavailable,
        }
    }

    /// 初回起動用のデフォルト設定を生成し、説明コメント付きで保存する
    ///
    /// 登録クリップファイルが残っている場合は、その内容を引き継いでから保存する
    /// 保存に失敗してもデフォルト設定は返す
    ///
    /// # Arguments
    /// * `config_path` - 作成する設定ファイルのパス
    ///
    /// # Returns
    /// * `(Self, bool)` - 設定と、登録クリップの鍵を使えなかったか
    fn create_initial_config(config_path: &Path) -> (Self, bool) {
        let (config, key_unavailable) = Self::default_with_stored_clips();
        match config.save() {
            Ok(()) => {
                tracing::info!("初回設定ファイルを作成しました: {}", config_path.display());
            }
            Err(e) => {
                tracing::warn!("初回設定ファイルの作成に失敗: {:?}", e);
            }
        }
        (config, key_unavailable)
    }

    /// デフォルト設定に `registered-clips.dat` の登録クリップを載せて返す
    ///
    /// `config.toml` が無い・読めない場合も、空の一覧で保存して登録クリップを失わないようにする
    ///
    /// # Returns
    /// * `(Self, bool)` - 設定と、登録クリップの鍵を使えなかったか
    fn default_with_stored_clips() -> (Self, bool) {
        let finished = finish_loading(Self::default());
        (finished.config, finished.registered_clips_key_unavailable)
    }
}

// ======================================================================
// 読み取り
// ======================================================================
/// 一時的なロック (エディタやウイルス対策ソフトなど) に備え、再試行しながら本文を読む
///
/// `NotFound` と `InvalidData` (UTF-8 として不正) は待っても変わらないため、再試行せずに返す
pub(super) fn read_config_with_retry(path: &Path, attempts: u32) -> io::Result<String> {
    let mut attempt = 1;
    loop {
        match fs::read_to_string(path) {
            Err(e)
                if attempt < attempts
                    && !matches!(
                        e.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::InvalidData
                    ) =>
            {
                tracing::warn!(
                    "設定ファイルの読み込みに失敗したため再試行する ({attempt}/{attempts}): {e:?}"
                );
                thread::sleep(READ_RETRY_INTERVAL);
                attempt += 1;
            }
            result => return result,
        }
    }
}

// ======================================================================
// 解析・移行
// ======================================================================
/// `config.toml` の解析結果
pub(super) struct ParsedConfigToml {
    config: AppConfig,
    unknown_keys: Vec<String>,
}

/// `config.toml` を解析し、未知キーを分離して返す
pub(super) fn parse_config_toml(content: &str) -> Result<ParsedConfigToml, toml::de::Error> {
    let value: toml::Value = toml::from_str(content)?;
    let unknown_keys = collect_unknown_config_keys(&value);
    let config: AppConfig = value.try_into()?;
    Ok(ParsedConfigToml {
        config,
        unknown_keys,
    })
}

/// 本文が空、または空白とコメントだけかどうかを返す
fn has_no_settings(content: &str) -> bool {
    toml::from_str::<toml::Table>(content).is_ok_and(|table| table.is_empty())
}

/// スキーマ移行と読み込み後フラグ
#[allow(
    clippy::struct_excessive_bools,
    reason = "`bool` 項目は読み込み後の独立した通知フラグを写す"
)]
struct FinishedLoad {
    config: AppConfig,
    migrated: bool,
    newer_version_clamped: bool,
    unsupported_version_kept: bool,
    registered_clips_key_unavailable: bool,
}

/// スキーマ移行と登録クリップの読み込みを行う
fn finish_loading(config: AppConfig) -> FinishedLoad {
    let migration = config.prepare_loaded();
    let mut config = migration.config;
    let schema_migrated = migration.migrated;
    let newer_version_clamped = migration.newer_version_clamped;
    let unsupported_version_kept = migration.unsupported_version_kept;

    let mut registered_clips_key_unavailable = false;
    // 変換できないエントリをスキップした場合は、保存し直してファイルを一覧に揃える
    let (file_clips, clips_skipped) = load_registered_clips().unwrap_or_else(|err| {
        tracing::warn!("登録クリップファイルの読み込みに失敗: {:?}", err);
        registered_clips_key_unavailable = !is_clip_store_key_available();
        (Vec::new(), false)
    });

    if !file_clips.is_empty() {
        config.clips = file_clips;
    }

    config.normalize_clips();

    FinishedLoad {
        config,
        migrated: schema_migrated || clips_skipped,
        newer_version_clamped,
        unsupported_version_kept,
        registered_clips_key_unavailable,
    }
}

/// 将来 version / 未対応 version のログを出す
fn apply_version_notices(finished: &FinishedLoad) {
    if finished.newer_version_clamped {
        tracing::warn!(
            "将来バージョン向けの設定を検出した。既存の項目は維持し、version を現行に揃えた"
        );
    }
    if finished.unsupported_version_kept {
        tracing::warn!(
            "{}",
            crate::config::format_unsupported_config_version_message()
        );
    }
}

/// 破損した設定ファイルをバックアップする
///
/// # Returns
/// * `bool` - バックアップファイルの作成に成功した場合は `true`
pub(super) fn backup_corrupted_config(config_path: &Path) -> bool {
    let backup_path = config_path.with_file_name("config.toml.bak");
    match fs::copy(config_path, &backup_path) {
        Ok(_) => {
            if let Err(e) = restrict_private_file_permissions(&backup_path) {
                tracing::warn!("設定バックアップのパーミッション設定に失敗: {:?}", e);
            }
            tracing::info!(
                "破損した設定をバックアップしました: {}",
                backup_path.display()
            );
            true
        }
        Err(e) => {
            tracing::warn!("設定ファイルのバックアップに失敗: {:?}", e);
            false
        }
    }
}

// ======================================================================
// テスト
// ======================================================================
#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::paths::get_config_file_path;
    use crate::config::registered_clips::registered_clip_from_plain_text;

    /// 破損した `config.toml` はデフォルトへフォールバックし、`.bak` を作成すること
    #[test]
    fn load_parse_failure_falls_back_and_creates_backup() {
        crate::test_helpers::with_temp_config_dir(|| {
            let path = get_config_file_path().expect("path");
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).expect("dir");
            }
            fs::write(&path, "mode = [[invalid").expect("write");

            let outcome = AppConfig::load();
            assert!(outcome.fallback.is_some());
            let fallback = outcome.fallback.expect("fallback");
            assert!(matches!(fallback.error, ConfigReloadError::Parse(_)));
            assert!(fallback.backup_created);
            assert!(path.with_file_name("config.toml.bak").exists());
            assert_eq!(outcome.config.mode, AppConfig::default().mode);
            assert_eq!(outcome.unknown_keys.len(), 0);
        });
    }

    /// 起動時の読み込みは、一時的な占有が解けるまで再試行すること
    #[cfg(windows)]
    #[test]
    fn load_retries_while_config_is_locked() {
        use std::os::windows::fs::OpenOptionsExt;

        crate::test_helpers::with_temp_config_dir(|| {
            let path = get_config_file_path().expect("path");
            fs::write(&path, "version = 1\nmode = \"Trim\"\ninterval_ms = 2500\n").expect("write");

            // 共有を許可せずに開き、他プロセスの占有を再現する
            let held = fs::OpenOptions::new()
                .read(true)
                .share_mode(0)
                .open(&path)
                .expect("占有");
            let releaser = thread::spawn(move || {
                thread::sleep(Duration::from_millis(500));
                drop(held);
            });

            let outcome = AppConfig::load();
            releaser.join().expect("スレッドの終了");

            assert_eq!(outcome.fallback, None);
            assert_eq!(outcome.config.interval_ms, 2500);
        });
    }

    /// 再読み込みは、設定項目が無い本文を解析失敗とすること
    #[test]
    fn reload_rejects_content_without_settings() {
        crate::test_helpers::with_temp_config_dir(|| {
            let path = get_config_file_path().expect("path");

            // 空、空白だけ、コメントだけの順に確認する
            for content in ["", " \r\n\t\n", "# ClipRefiner\n\n# mode = \"Trim\"\n"] {
                fs::write(&path, content).expect("write");
                assert!(
                    matches!(
                        AppConfig::reload_from_disk(),
                        Err(ConfigReloadError::Parse(_))
                    ),
                    "本文: {content:?}"
                );
            }

            // 項目が 1 つでもあれば反映する
            fs::write(&path, "history_enabled = true\n").expect("write");
            let reloaded = AppConfig::reload_from_disk().expect("reload");
            assert!(reloaded.config.history_enabled);
        });
    }

    /// 解析失敗の通知文言に「シリアライズ」を含めないこと
    #[test]
    fn parse_failure_message_does_not_mention_serialize() {
        let err = parse_config_toml("mode = [[invalid")
            .err()
            .expect("parse error");
        let message = ConfigReloadError::Parse(err.to_string()).notification_message();
        assert!(message.starts_with("設定ファイルの形式が不正です"));
        assert!(!message.contains("シリアライズ"));
    }

    /// 登録クリップファイルを読み込めなかった起動後の設定保存で、ファイルを削除しないこと
    #[test]
    fn save_after_clips_load_failure_keeps_registered_clips_file() {
        crate::test_helpers::with_temp_config_dir(|| {
            let dir = crate::config::paths::get_config_dir().expect("dir");
            let dat = dir.join("registered-clips.dat");
            AppConfig::default().save().expect("初回保存");
            fs::write(&dat, b"broken").expect("write");

            let outcome = AppConfig::load();
            assert_eq!(outcome.config.clips.len(), 0);
            assert!(outcome.fallback.is_none());
            assert_eq!(
                fs::read(dir.join("registered-clips.dat.bak")).expect("backup"),
                b"broken"
            );

            outcome.config.save().expect("save");
            assert_eq!(fs::read(&dat).expect("kept"), b"broken");
        });
    }

    /// `config.toml` が無い・壊れている・読めない場合も、登録クリップを引き継いで削除しないこと
    #[test]
    fn fallback_keeps_registered_clips() {
        use crate::config::registered_clips::save_registered_clips;

        let prepare = || {
            let clip = registered_clip_from_plain_text("l".into(), "body").expect("enc");
            save_registered_clips(&[clip]).expect("clips save");
            let dir = crate::config::paths::get_config_dir().expect("dir");
            (
                dir.join("registered-clips.dat"),
                get_config_file_path().expect("path"),
            )
        };

        // config.toml が無い場合 (初回作成)
        crate::test_helpers::with_temp_config_dir(|| {
            let (dat, _) = prepare();
            let outcome = AppConfig::load();
            assert_eq!(outcome.config.clips.len(), 1);
            assert!(dat.exists());
        });

        // TOML 構文エラー: 復旧前の保存でも削除しない
        crate::test_helpers::with_temp_config_dir(|| {
            let (dat, path) = prepare();
            fs::write(&path, "mode = [[invalid").expect("write");
            let outcome = AppConfig::load();
            assert!(outcome.fallback.is_some());
            assert_eq!(outcome.config.clips.len(), 1);
            outcome.config.save().expect("save");
            assert!(dat.exists());
        });

        // UTF-8 でない config.toml: 元の内容を退避する
        crate::test_helpers::with_temp_config_dir(|| {
            let (dat, path) = prepare();
            fs::write(&path, [0xff, 0xfe, 0xfd]).expect("write");
            let outcome = AppConfig::load();
            assert!(matches!(
                outcome.fallback.map(|f| f.error),
                Some(ConfigReloadError::Parse(_))
            ));
            assert_eq!(
                fs::read(path.with_file_name("config.toml.bak")).expect("backup"),
                [0xff, 0xfe, 0xfd]
            );
            assert_eq!(outcome.config.clips.len(), 1);
            outcome.config.save().expect("save");
            assert!(dat.exists());
        });
    }

    /// 未知キーがあっても既知キーは読み込み、警告一覧に含めるようにすること
    #[test]
    fn load_keeps_known_values_and_reports_unknown_keys() {
        crate::test_helpers::with_temp_config_dir(|| {
            let path = get_config_file_path().expect("path");
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).expect("dir");
            }
            fs::write(
                &path,
                r#"
version = 1
mode = "Trim"
interval_ms = 1000
typo_root = true

[hotkeys]
quick_selector = "Alt+Shift+S"
typo_hotkey = "Alt+Shift+Z"
"#,
            )
            .expect("write");

            let outcome = AppConfig::load();
            assert!(outcome.fallback.is_none());
            assert_eq!(outcome.config.mode, crate::refiner::RefineMode::Trim);
            assert_eq!(
                outcome.unknown_keys,
                vec!["hotkeys.typo_hotkey".to_string(), "typo_root".to_string(),]
            );

            let reloaded = AppConfig::reload_from_disk().expect("reload");
            assert_eq!(reloaded.config.mode, crate::refiner::RefineMode::Trim);
            assert_eq!(reloaded.unknown_keys, outcome.unknown_keys);
        });
    }

    /// 登録クリップの鍵を復号できない場合は読み込み結果で知らせ、鍵が正常な場合は知らせないこと
    #[test]
    fn load_reports_registered_clips_key_unavailable() {
        crate::test_helpers::with_temp_config_dir(|| {
            let outcome = AppConfig::load();
            assert!(!outcome.registered_clips_key_unavailable);

            let dir = get_config_file_path()
                .expect("path")
                .parent()
                .expect("親ディレクトリ")
                .to_path_buf();
            fs::write(dir.join("registered-clips.key"), b"broken-key").expect("不正な鍵");
            fs::write(dir.join("registered-clips.dat"), b"existing").expect("既存のデータ");
            crate::config::clip_store_key::clear_clip_store_key_cache();

            let outcome = AppConfig::load();
            assert!(outcome.registered_clips_key_unavailable);
            assert!(outcome.fallback.is_none(), "設定自体は読み込めていること");
        });
    }
}
