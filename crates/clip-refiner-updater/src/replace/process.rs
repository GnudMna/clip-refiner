//! ポータブル差し替えのプロセス操作
//!
//! プロセスの実行ファイルのパス取得、作業フォルダ削除の遅延予約、
//! 失敗時のメッセージボックス通知を担う

use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use clip_refiner_core::consts::APP_NAME;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Threading::{PROCESS_NAME_WIN32, QueryFullProcessImageNameW};
use windows::core::{PCWSTR, PWSTR};

use super::super::error::UpdateError;
use super::super::system_exe_path;
use super::CREATE_NO_WINDOW;
use super::files::path_to_string;
use super::validate::canonicalize_dir;

// ======================================================================
// 定数
// ======================================================================
/// 一時フォルダ削除の遅延に使う `ping` の回数 (約 N-1 秒の遅延)
const CLEANUP_PING_COUNT: u32 = 3;
/// プロセス画像パス取得バッファ (UTF-16 単位)
const PROCESS_IMAGE_NAME_CHARS: usize = 32_768;

// ======================================================================
// プロセス情報
// ======================================================================
/// プロセスの実行ファイルのパスを返す
///
/// # Arguments
/// * `handle` - `PROCESS_QUERY_LIMITED_INFORMATION` 付きで開いたプロセスハンドル
///
/// # Returns
/// * `Option<PathBuf>` - 取得できない場合は `None`
pub(crate) fn process_image_path(handle: HANDLE) -> Option<PathBuf> {
    let mut buf = vec![0u16; PROCESS_IMAGE_NAME_CHARS];
    let mut size = u32::try_from(buf.len()).unwrap_or(u32::MAX);
    // SAFETY: `buf` は `size` 文字分の書き込み可能な領域で、`size` は呼び出し中に生存する
    // 書き込まれた文字数は `size` に返り、読み取りは `buf.len()` で上限を切る
    unsafe {
        QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &raw mut size,
        )
    }
    .ok()?;
    let len = usize::try_from(size).unwrap_or(0).min(buf.len());
    Some(PathBuf::from(OsString::from_wide(&buf[..len])))
}

// ======================================================================
// 後片付け / 通知
// ======================================================================
/// `cmd.exe` の `rmdir` に渡せるよう拡張プレフィックスを外し、危険文字を拒否する
fn path_for_cmd_rmdir(path: &Path) -> Result<String, UpdateError> {
    let canonical = canonicalize_dir(path)?;
    let raw = path_to_string(&canonical)?;
    let stripped = raw
        .strip_prefix(r"\\?\UNC\")
        .map(|rest| format!(r"\\{rest}"))
        .or_else(|| raw.strip_prefix(r"\\?\").map(str::to_string))
        .unwrap_or(raw);
    if stripped
        .chars()
        .any(|ch| matches!(ch, '"' | '&' | '|' | '%' | '<' | '>' | '\r' | '\n'))
    {
        tracing::warn!("削除対象パスに不正な文字がある");
        return Err(UpdateError::PathInvalid);
    }
    Ok(stripped)
}

/// プロセス終了後にディレクトリ削除を予約する
///
/// # Arguments
/// * `dir` - 削除するディレクトリ
pub(crate) fn schedule_dir_delete(dir: &Path) {
    let Ok(dir_str) = path_for_cmd_rmdir(dir) else {
        tracing::warn!(
            "更新一時フォルダの削除をスキップ (パス不正): {}",
            dir.display()
        );
        return;
    };
    let Some(mut command) = cleanup_command(&dir_str, CLEANUP_PING_COUNT) else {
        tracing::warn!("システムフォルダの取得に失敗 (更新一時フォルダの削除をスキップ)");
        return;
    };
    if let Err(err) = command.spawn() {
        tracing::warn!("更新一時フォルダの削除予約に失敗: {err}");
    }
}

/// 遅延後に `rmdir` を実行する `cmd.exe` コマンドを組み立てる
///
/// `cmd.exe` はシステムフォルダの絶対パスで起動する。スクリプトは `"` を含むため、
/// `args` だと Rust が `\"` へエスケープして `cmd.exe` が解釈できず `rmdir` が失敗する
/// `raw_arg` でそのまま渡す
///
/// # Arguments
/// * `dir_str` - 削除対象のパス (`path_for_cmd_rmdir` で検証済み)
/// * `ping_count` - 遅延に使う `ping` の回数
///
/// # Returns
/// * `Option<Command>` - システムフォルダを取得できない場合は `None`
fn cleanup_command(dir_str: &str, ping_count: u32) -> Option<Command> {
    let cmd_exe = system_exe_path("cmd.exe")?;
    let mut command = Command::new(&cmd_exe);
    // 作業フォルダを引き継ぐと、削除対象を自身が使用中になり `rmdir` が失敗する
    if let Some(system_dir) = cmd_exe.parent() {
        command.current_dir(system_dir);
    }
    command
        .arg("/C")
        .raw_arg(format!(
            "ping 127.0.0.1 -n {ping_count} >nul & rmdir /s /q \"{dir_str}\""
        ))
        .creation_flags(CREATE_NO_WINDOW);
    Some(command)
}

/// 更新画面を出せない状況で、失敗をメッセージボックスで知らせる
///
/// # Arguments
/// * `message` - 表示する文言
pub(crate) fn show_error_box(message: &str) {
    use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};

    let title = wide_null(&format!("{APP_NAME} の更新"));
    let body = wide_null(message);
    // SAFETY: `title` / `body` は NUL 終端の UTF-16 で、呼び出し中は生存する
    unsafe {
        let _ = MessageBoxW(
            None,
            PCWSTR(body.as_ptr()),
            PCWSTR(title.as_ptr()),
            MB_OK | MB_ICONERROR,
        );
    }
}

/// UTF-16 null 終端へ変換する
fn wide_null(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

// ======================================================================
// テスト
// ======================================================================
#[cfg(test)]
mod tests {
    use super::super::test_support::{cleanup_layout, prepare_valid_replace_layout};
    use super::*;

    /// `rmdir` 用パスから拡張プレフィックスを外せるようにすること
    #[test]
    fn path_for_cmd_rmdir_strips_extended_prefix() {
        let (_work_root, work_dir, _source, install) = prepare_valid_replace_layout();
        let cmd_path = path_for_cmd_rmdir(&work_dir).expect("cmd path");
        assert!(!cmd_path.starts_with(r"\\?\"), "{cmd_path}");
        assert!(!cmd_path.contains('"'));
        cleanup_layout(&work_dir, &install);
    }

    /// システムフォルダの絶対パスで `cmd.exe` と `msiexec.exe` を解決できるようにすること
    #[test]
    fn system_exe_path_is_absolute_and_exists() {
        for name in ["cmd.exe", "msiexec.exe"] {
            let path = system_exe_path(name).expect("system exe path");
            assert!(path.is_absolute(), "{}", path.display());
            assert!(path.is_file(), "{}", path.display());
        }
    }

    /// 空白を含むパスでも遅延削除コマンドが作業フォルダを実際に削除すること
    ///
    /// パスを `"` で囲むため、`args` 経由のエスケープ (`\"`) で `rmdir` が失敗する退行を検出する
    #[test]
    fn cleanup_command_removes_directory_with_spaces() {
        let dir =
            std::env::temp_dir().join(format!("clip-refiner cleanup test {}", std::process::id()));
        std::fs::create_dir_all(dir.join("nested")).expect("create dir");
        std::fs::write(dir.join("nested").join("file.txt"), b"x").expect("write file");

        let dir_str = path_for_cmd_rmdir(&dir).expect("cmd path");
        let status = cleanup_command(&dir_str, 1)
            .expect("cleanup command")
            .status()
            .expect("run cleanup");

        assert!(status.success(), "{status}");
        assert!(!dir.exists(), "{}", dir.display());
    }
}
