//! 名前付きパイプの作成と接続待ち
//!
//! パイプは現在ユーザー専用 DACL・overlapped I/O・リモート接続拒否で作成する

use std::fs::File;
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, RawHandle};

use anyhow::{Context, Result};
use windows::Win32::Foundation::{ERROR_PIPE_CONNECTED, HANDLE};
use windows::Win32::Storage::FileSystem::{
    FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, PIPE_ACCESS_DUPLEX,
};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS,
    PIPE_TYPE_BYTE, PIPE_WAIT,
};
use windows::core::PCWSTR;

use super::MAX_ACTIVE_CONNECTIONS;
use super::overlapped::{is_win32_error, overlapped_io};
use crate::config::permissions::OwnerOnlySecurityAttributes;

// ======================================================================
// 定数
// ======================================================================
/// パイプ入出力バッファサイズ
const PIPE_BUFFER_SIZE: u32 = 64 * 1024;
/// パイプインスタンス数の上限 (処理中の接続 + 待受 1)
const MAX_PIPE_INSTANCES: u32 = MAX_ACTIVE_CONNECTIONS + 1;

// ======================================================================
// パイプの作成と接続
// ======================================================================
/// 指定名で現在ユーザー専用 DACL 付きパイプを作成する
///
/// # Arguments
/// * `pipe_name` - `\\.\pipe\...` 形式のパイプ名
/// * `first_instance_only` - `true` のとき `FILE_FLAG_FIRST_PIPE_INSTANCE` を付ける
///
/// # Returns
/// * `Result<File>` - 作成したパイプハンドル
///
/// # Errors
/// セキュリティ記述子の構築または `CreateNamedPipeW` に失敗した場合
pub(in crate::ipc) fn create_pipe_instance_named(
    pipe_name: &str,
    first_instance_only: bool,
) -> Result<File> {
    let security = OwnerOnlySecurityAttributes::new()
        .context("ワンショット IPC のセキュリティ記述子の構築に失敗")?;

    let mut name: Vec<u16> = pipe_name.encode_utf16().collect();
    name.push(0);

    let mut open_mode = PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED;
    if first_instance_only {
        open_mode |= FILE_FLAG_FIRST_PIPE_INSTANCE;
    }
    // SAFETY: `name` は NUL 終端の UTF-16 で、`security` は呼び出し完了まで生存する
    let handle = unsafe {
        CreateNamedPipeW(
            PCWSTR(name.as_ptr()),
            open_mode,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            MAX_PIPE_INSTANCES,
            PIPE_BUFFER_SIZE,
            PIPE_BUFFER_SIZE,
            0,
            Some(security.as_ptr()),
        )
    };

    if handle.is_invalid() {
        return Err(anyhow::anyhow!(
            "名前付きパイプの作成に失敗: {}",
            windows::core::Error::from_thread()
        ));
    }

    // SAFETY: `handle` は直前に作成した有効なハンドルで、所有権を `File` へ移し他では閉じない
    Ok(unsafe { File::from_raw_handle(handle.0 as RawHandle) })
}

pub(super) fn connect_pipe(pipe: &File) -> io::Result<()> {
    let handle = HANDLE(pipe.as_raw_handle());
    // SAFETY: `pipe` が所有する有効なハンドルを借用し、`OVERLAPPED` は完了まで `overlapped_io` 内で生存する
    let connected = overlapped_io(pipe, None, |overlapped| unsafe {
        ConnectNamedPipe(handle, Some(overlapped))
    });
    match connected {
        Ok(_) => Ok(()),
        // 接続待ちに入る前にクライアントが接続済み
        Err(err) if is_win32_error(&err, ERROR_PIPE_CONNECTED.0) => Ok(()),
        Err(err) => Err(err),
    }
}
