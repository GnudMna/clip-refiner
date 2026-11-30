//! overlapped I/O の発行・完了待ちと、期限付きのパイプ読み書き
//!
//! パイプ入出力に関わる `unsafe` をこのモジュールへ集約する
//! 期限を過ぎた I/O は `CancelIoEx` で取り消し、完了を確認してから `TimedOut` を返す

use std::fs::File;
use std::io::{self, Read, Write};
use std::os::windows::io::AsRawHandle;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{
    ERROR_BROKEN_PIPE, ERROR_HANDLE_EOF, ERROR_IO_PENDING, ERROR_OPERATION_ABORTED, HANDLE,
    WAIT_EVENT, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows::Win32::Storage::FileSystem::{ReadFile, WriteFile};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};
use windows::core::{Owned, PCWSTR};

// ======================================================================
// overlapped I/O
// ======================================================================
/// 完了通知用の手動リセットイベント
pub(super) struct EventHandle(Owned<HANDLE>);

impl EventHandle {
    /// 非シグナル状態のイベントを作る
    ///
    /// # Returns
    /// * `io::Result<Self>` - 破棄時に閉じるイベント
    fn new() -> io::Result<Self> {
        // SAFETY: セキュリティ属性と名前を渡さない単純なイベント作成
        let handle = unsafe { CreateEventW(None, true, false, PCWSTR::null()) }
            .map_err(|err| win32_io_error(&err))?;
        // SAFETY: `CreateEventW` が返した有効なハンドルの所有権を `Owned` へ移す
        Ok(Self(unsafe { Owned::new(handle) }))
    }
}

/// イベントのシグナルを期限まで待つ
///
/// 待機時間は切り上げ、タイマー精度で期限前に `WAIT_TIMEOUT` が返った場合は残りを再度待つ。
/// 期限より早く打ち切らないことを保証する
///
/// # Arguments
/// * `event` - 待機対象のイベント
/// * `deadline` - 待機を打ち切る時刻。`None` は無期限
///
/// # Returns
/// * `WAIT_EVENT` - `WaitForSingleObject` の結果。期限到達時は `WAIT_TIMEOUT`
///
/// # Safety
/// `event` は有効なハンドルで、呼び出し中は生存していること
unsafe fn wait_until(event: HANDLE, deadline: Option<Instant>) -> WAIT_EVENT {
    loop {
        let timeout_ms = deadline.map_or(INFINITE, |limit| {
            let remaining = limit.saturating_duration_since(Instant::now());
            // ミリ秒未満の端数も待つ。INFINITE (u32::MAX) と取り違えない範囲に収める
            let ms = remaining.as_micros().div_ceil(1000);
            u32::try_from(ms).map_or(u32::MAX - 1, |ms| ms.min(u32::MAX - 1))
        });
        // SAFETY: 呼び出し側が `event` の有効性を保証している
        let waited = unsafe { WaitForSingleObject(event, timeout_ms) };
        let reached = deadline.is_none_or(|limit| Instant::now() >= limit);
        if waited != WAIT_TIMEOUT || reached {
            return waited;
        }
    }
}

/// Win32 エラーを `io::Error` へ変換する
///
/// # Arguments
/// * `err` - `windows` クレートのエラー
///
/// # Returns
/// * `io::Error` - Win32 エラーコードを保持するエラー
pub(super) fn win32_io_error(err: &windows::core::Error) -> io::Error {
    io::Error::from_raw_os_error(err.code().0 & 0xFFFF)
}

/// `io::Error` が指定の Win32 エラーコードか判定する
pub(super) fn is_win32_error(err: &io::Error, code: u32) -> bool {
    err.raw_os_error() == Some(code.cast_signed())
}

/// overlapped I/O を 1 回発行して完了まで待つ
///
/// 完了はイベントのシグナルで検知する。期限を過ぎたら `CancelIoEx` で取り消し、
/// 完了を確認してから `TimedOut` を返す (バッファと `OVERLAPPED` は完了まで生存させる)
///
/// # Arguments
/// * `pipe` - `FILE_FLAG_OVERLAPPED` 付きのパイプ
/// * `deadline` - 待機を打ち切る時刻。`None` は無期限
/// * `start` - `OVERLAPPED` を受け取って I/O を発行する処理
///
/// # Returns
/// * `io::Result<u32>` - 転送したバイト数
pub(super) fn overlapped_io(
    pipe: &File,
    deadline: Option<Instant>,
    start: impl FnOnce(*mut OVERLAPPED) -> windows::core::Result<()>,
) -> io::Result<u32> {
    let event = EventHandle::new()?;
    let mut overlapped = OVERLAPPED {
        hEvent: *event.0,
        ..Default::default()
    };
    let handle = HANDLE(pipe.as_raw_handle());
    let mut timed_out = false;

    match start(&raw mut overlapped) {
        Ok(()) => {}
        Err(err) if err.code() == ERROR_IO_PENDING.into() => {
            // SAFETY: `event` は有効なイベントハンドルで、呼び出し中は生存する
            let waited = unsafe { wait_until(*event.0, deadline) };
            if waited != WAIT_OBJECT_0 {
                timed_out = waited == WAIT_TIMEOUT;
                // SAFETY: `handle` は有効なパイプで、`overlapped` は発行した I/O のもの
                unsafe {
                    let _ = CancelIoEx(handle, Some(&raw const overlapped));
                }
            }
        }
        Err(err) => return Err(win32_io_error(&err)),
    }

    // 取り消した I/O も完了するまで待ち、バッファが I/O から解放されてから戻る
    let mut transferred = 0u32;
    // SAFETY: `overlapped` と `transferred` は呼び出し中に生存し、`handle` は有効なパイプ
    let result =
        unsafe { GetOverlappedResult(handle, &raw const overlapped, &raw mut transferred, true) };
    match result {
        Ok(()) => Ok(transferred),
        Err(err) => {
            let err = win32_io_error(&err);
            if timed_out && is_win32_error(&err, ERROR_OPERATION_ABORTED.0) {
                Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "パイプ入出力が期限を超えた",
                ))
            } else {
                Err(err)
            }
        }
    }
}

// ======================================================================
// 期限付き読み取り
// ======================================================================
/// 期限までに届いた分だけを読み取るパイプリーダー
///
/// overlapped な `ReadFile` の完了をイベントで待つ。データが届いた時点で即座に戻り、
/// 期限を過ぎると `TimedOut` を返す
pub(super) struct DeadlineReader<'a> {
    /// 接続済みのパイプ
    pipe: &'a File,
    /// 読み取りを打ち切る時刻
    deadline: Instant,
}

impl<'a> DeadlineReader<'a> {
    /// 現在時刻から `timeout` 後を期限とするリーダーを作る
    ///
    /// # Arguments
    /// * `pipe` - 接続済みのパイプ
    /// * `timeout` - 読み取り全体の上限
    ///
    /// # Returns
    /// * `Self` - 期限付きリーダー
    pub(super) fn new(pipe: &'a File, timeout: Duration) -> Self {
        Self {
            pipe,
            deadline: Instant::now() + timeout,
        }
    }
}

impl Read for DeadlineReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let handle = HANDLE(self.pipe.as_raw_handle());
        // SAFETY: `buf` は完了まで `overlapped_io` 内で生存し、`handle` は有効なパイプ
        let read = overlapped_io(self.pipe, Some(self.deadline), |overlapped| unsafe {
            ReadFile(handle, Some(buf), None, Some(overlapped))
        });
        match read {
            Ok(len) => Ok(len as usize),
            // クライアント切断後は EOF。切断前に書かれた分は先に読み取れる
            Err(err)
                if is_win32_error(&err, ERROR_BROKEN_PIPE.0)
                    || is_win32_error(&err, ERROR_HANDLE_EOF.0) =>
            {
                Ok(0)
            }
            Err(err) => Err(err),
        }
    }
}

/// 期限までに書ける分だけを書き込むパイプライター
///
/// クライアントが読まずにバッファが埋まった場合も、期限を過ぎると `TimedOut` を返し、
/// 接続スレッドが処理枠を占有し続けないようにする
pub(super) struct PipeWriter<'a> {
    /// 接続済みのパイプ
    pipe: &'a File,
    /// 書き込みを打ち切る時刻
    deadline: Instant,
}

impl<'a> PipeWriter<'a> {
    /// 現在時刻から `timeout` 後を期限とするライターを作る
    ///
    /// # Arguments
    /// * `pipe` - 接続済みのパイプ
    /// * `timeout` - 書き込み全体の上限
    ///
    /// # Returns
    /// * `Self` - 期限付きライター
    pub(super) fn new(pipe: &'a File, timeout: Duration) -> Self {
        Self {
            pipe,
            deadline: Instant::now() + timeout,
        }
    }
}

impl Write for PipeWriter<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let handle = HANDLE(self.pipe.as_raw_handle());
        // SAFETY: `buf` は完了まで `overlapped_io` 内で生存し、`handle` は有効なパイプ
        let written = overlapped_io(self.pipe, Some(self.deadline), |overlapped| unsafe {
            WriteFile(handle, Some(buf), None, Some(overlapped))
        })?;
        Ok(written as usize)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
