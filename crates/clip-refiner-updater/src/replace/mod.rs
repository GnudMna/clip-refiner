//! ポータブル更新の差し替え
//!
//! 更新プログラムは `install_portable` で、展開済みの配布物を実行フォルダへ反映する
//! 渡されたフォルダは検証してから使う

mod files;
mod process;
#[cfg(test)]
mod test_support;
mod validate;

use std::path::Path;

use super::error::UpdateError;
use files::copy_portable_payload;
use validate::validate_replace_request;

pub(crate) use files::portable_exe_name;
pub(crate) use process::{process_image_path, schedule_dir_delete, show_error_box};
pub(crate) use validate::{canonicalize_dir, is_strict_descendant, update_work_root};

// ======================================================================
// 定数
// ======================================================================
/// コンソールウィンドウを出さないプロセス作成フラグ
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

// ======================================================================
// パブリック関数
// ======================================================================
/// 差し替え元・先がポータブル更新の前提を満たすか検証する
///
/// # Arguments
/// * `source_dir` - 展開ルート (新しい `ClipRefiner.exe` があるフォルダ)
/// * `install_dir` - 差し替え先
///
/// # Returns
/// * `Result<(), UpdateError>` - 差し替えてよい場合は `Ok(())`
pub(crate) fn validate_portable(source_dir: &Path, install_dir: &Path) -> Result<(), UpdateError> {
    validate_replace_request(source_dir, install_dir)
}

/// 展開済みの配布物を実行フォルダへ反映する
///
/// アプリの終了後に呼ぶ。失敗した場合は差し替え前の状態へ戻す
///
/// # Arguments
/// * `source_dir` - 展開ルート
/// * `install_dir` - 差し替え先
///
/// # Returns
/// * `Result<(), UpdateError>` - 成功時 `Ok(())`
pub(crate) fn install_portable(source_dir: &Path, install_dir: &Path) -> Result<(), UpdateError> {
    validate_portable(source_dir, install_dir)?;
    copy_portable_payload(source_dir, install_dir)
}
