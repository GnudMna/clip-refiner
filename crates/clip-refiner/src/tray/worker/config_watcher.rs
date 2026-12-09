//! 設定ディレクトリの `FindFirstChangeNotification` 監視
//!
//! 本文は読まない。起床だけをワーカーへ伝え、変更判定は内容指紋に任せる

use std::fs;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

use thiserror::Error;
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Storage::FileSystem::{
    FILE_NOTIFY_CHANGE_CREATION, FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE,
    FILE_NOTIFY_CHANGE_SIZE, FindCloseChangeNotification, FindFirstChangeNotificationW,
    FindNextChangeNotification,
};
use windows::Win32::System::Threading::{
    CreateEventW, INFINITE, SetEvent, WaitForMultipleObjects, WaitForSingleObject,
};
use windows::core::PCWSTR;

use super::command::ClipboardCommand;

// ======================================================================
// 定数
// ======================================================================
/// 監視の再開を試みる最初の待ち時間
const RETRY_INITIAL_MS: u64 = 500;
/// 再開の待ち時間の上限
const RETRY_MAX_MS: u64 = 30_000;
/// 利用者へ通知するまでの連続失敗回数
const RETRY_NOTIFY_AFTER: u32 = 5;

// ======================================================================
// エラー
// ======================================================================
/// 設定ディレクトリ監視の起動失敗
#[derive(Debug, Error)]
pub(super) enum ConfigWatcherError {
    /// 専用スレッドの spawn 失敗
    #[error("設定監視スレッドの起動に失敗: {0}")]
    Spawn(String),
    /// 監視対象ディレクトリの解決または通知ハンドルの初期化失敗
    #[error("設定ディレクトリ監視の初期化に失敗: {0}")]
    Init(String),
    /// 準備完了通知前にスレッドが終了した
    #[error("設定監視スレッドが準備完了前に終了した")]
    ReadyChannelClosed,
}

// ======================================================================
// 連打抑制
// ======================================================================
/// 未処理の変更通知が無ければ `ConfigFileChanged` を送る
///
/// # Arguments
/// * `pending` - 未処理の `ConfigFileChanged` があるかを示すフラグ
/// * `tx` - ワーカーへのコマンド送信チャネル
///
/// # Returns
/// * `bool` - 新たにコマンドを送った場合は `true`
pub(crate) fn try_notify_config_changed(
    pending: &AtomicBool,
    tx: &Sender<ClipboardCommand>,
) -> bool {
    if pending.swap(true, Ordering::AcqRel) {
        return false;
    }

    if tx.send(ClipboardCommand::ConfigFileChanged).is_err() {
        pending.store(false, Ordering::Release);
        return false;
    }
    true
}

/// 未処理フラグを下げ、次の変更通知を受けられるようにする
///
/// # Arguments
/// * `pending` - 未処理の `ConfigFileChanged` があるかを示すフラグ
pub(crate) fn clear_config_changed_pending(pending: &AtomicBool) {
    pending.store(false, Ordering::Release);
}

// ======================================================================
// 停止イベント
// ======================================================================
/// 監視スレッドを待機中に起こすための手動リセットイベント
struct StopEvent(HANDLE);

// SAFETY: イベントハンドルはカーネルオブジェクトで、どのスレッドからも待機・シグナルできる
unsafe impl Send for StopEvent {}
// SAFETY: 同上。内部状態をユーザー空間で持たない
unsafe impl Sync for StopEvent {}

impl StopEvent {
    /// 非シグナル状態の停止イベントを作る
    ///
    /// # Returns
    /// * `windows::core::Result<Self>` - 成功時は停止イベント
    fn new() -> windows::core::Result<Self> {
        // SAFETY: 属性・名前とも未指定の無名イベントを作るだけで、ポインタ引数は無い
        unsafe { CreateEventW(None, true, false, PCWSTR::null()) }.map(Self)
    }

    /// 停止を通知し、待機中のスレッドを起こす
    fn signal(&self) {
        // SAFETY: `self.0` は自身が所有する生存中のイベントハンドル
        if let Err(err) = unsafe { SetEvent(self.0) } {
            crate::log_warn!("設定監視の停止通知に失敗: {err}");
        }
    }

    /// 停止通知または時間切れまで待つ
    ///
    /// # Arguments
    /// * `timeout_ms` - 待ち時間 (ミリ秒)
    ///
    /// # Returns
    /// * `bool` - 待機中に停止が通知された場合は `true`
    fn wait(&self, timeout_ms: u64) -> bool {
        let timeout = u32::try_from(timeout_ms).unwrap_or(u32::MAX - 1);
        // SAFETY: `self.0` は自身が所有する生存中のイベントハンドル
        unsafe { WaitForSingleObject(self.0, timeout) == WAIT_OBJECT_0 }
    }
}

impl Drop for StopEvent {
    fn drop(&mut self) {
        // SAFETY: `self.0` は自身が所有するハンドルで、ここで 1 度だけ閉じる
        if let Err(err) = unsafe { CloseHandle(self.0) } {
            crate::log_warn!("設定監視の停止イベントの解放に失敗: {err}");
        }
    }
}

// ======================================================================
// ウォッチャーハンドル
// ======================================================================
/// 設定ディレクトリ変更を専用スレッドで待ち、ワーカーへ起床通知する
pub(super) struct ConfigFileWatcher {
    stop: Arc<StopEvent>,
    join: Mutex<Option<JoinHandle<()>>>,
}

impl ConfigFileWatcher {
    /// 現在の設定ディレクトリを監視するスレッドを起動する
    ///
    /// # Arguments
    /// * `tx` - ワーカーへのコマンド送信チャネル
    /// * `pending` - `ConfigFileChanged` の連打抑制フラグ
    ///
    /// # Returns
    /// * `Result<Self, ConfigWatcherError>` - 起動成功時はハンドル
    pub fn start(
        tx: Sender<ClipboardCommand>,
        pending: Arc<AtomicBool>,
    ) -> Result<Self, ConfigWatcherError> {
        let watch_dir = crate::config::get_config_dir()
            .map_err(|err| ConfigWatcherError::Init(err.to_string()))?;
        Self::start_watching(watch_dir, tx, pending)
    }

    /// 指定ディレクトリを監視するスレッドを起動する
    ///
    /// 呼び出しスレッドで解決したパスを渡す (テスト用設定ディレクトリは thread-local のため)
    ///
    /// # Arguments
    /// * `watch_dir` - 監視する設定ディレクトリ
    /// * `tx` - ワーカーへのコマンド送信チャネル
    /// * `pending` - `ConfigFileChanged` の連打抑制フラグ
    ///
    /// # Returns
    /// * `Result<Self, ConfigWatcherError>` - 起動成功時はハンドル
    pub(crate) fn start_watching(
        watch_dir: PathBuf,
        tx: Sender<ClipboardCommand>,
        pending: Arc<AtomicBool>,
    ) -> Result<Self, ConfigWatcherError> {
        fs::create_dir_all(&watch_dir).map_err(|err| ConfigWatcherError::Init(err.to_string()))?;

        let stop =
            Arc::new(StopEvent::new().map_err(|err| ConfigWatcherError::Init(err.to_string()))?);
        let stop_flag = Arc::clone(&stop);
        let (ready_tx, ready_rx) = mpsc::channel();
        let join = thread::Builder::new()
            .name("clip-refiner-config-watcher".into())
            .spawn(move || run_watch_loop(&watch_dir, &tx, &pending, &stop_flag, &ready_tx))
            .map_err(|err| ConfigWatcherError::Spawn(err.to_string()))?;

        match ready_rx.recv() {
            Ok(Ok(())) => Ok(Self {
                stop,
                join: Mutex::new(Some(join)),
            }),
            Ok(Err(err)) => Err(err),
            Err(_) => Err(ConfigWatcherError::ReadyChannelClosed),
        }
    }

    /// 監視を停止し、スレッド終了を待つ
    ///
    /// # Arguments
    /// * `self` - 自身
    pub fn stop(&self) {
        self.stop.signal();
        if let Ok(mut guard) = self.join.lock()
            && let Some(join) = guard.take()
        {
            let _ = join.join();
        }
    }
}

impl Drop for ConfigFileWatcher {
    fn drop(&mut self) {
        self.stop();
    }
}

/// ディレクトリ変更を待ち、ワーカーへ通知する
fn run_watch_loop(
    watch_dir: &Path,
    tx: &Sender<ClipboardCommand>,
    pending: &Arc<AtomicBool>,
    stop: &StopEvent,
    ready_tx: &Sender<Result<(), ConfigWatcherError>>,
) {
    let wide = path_to_wide(watch_dir);
    let mut change = match open_change_notification(&wide) {
        Ok(handle) => handle,
        Err(err) => {
            let _ = ready_tx.send(Err(ConfigWatcherError::Init(err.to_string())));
            return;
        }
    };

    if ready_tx.send(Ok(())).is_err() {
        close_change_notification(change);
        return;
    }

    loop {
        // 停止イベントと変更通知を同時に待つ。待機中は CPU を使わない
        let handles = [stop.0, change];
        // SAFETY: `handles` の両ハンドルは呼び出し中に閉じられない生存中のもの
        let wait = unsafe { WaitForMultipleObjects(&handles, false, INFINITE) };
        if wait == WAIT_OBJECT_0 {
            break;
        }
        let failed = if wait.0 == WAIT_OBJECT_0.0 + 1 {
            let _ = try_notify_config_changed(pending, tx);
            // SAFETY: `change` は生存中の変更通知ハンドル
            match unsafe { FindNextChangeNotification(change) } {
                Ok(()) => false,
                Err(err) => {
                    crate::log_warn!("設定ディレクトリ監視の継続に失敗: {err}");
                    true
                }
            }
        } else {
            crate::log_warn!("設定ディレクトリ監視が予期しない待ち結果を返した");
            true
        };

        if failed {
            close_change_notification(change);
            match reopen_change_notification(&wide, stop) {
                Some(handle) => {
                    change = handle;
                    // 監視が途切れていた間の編集を取りこぼさないよう、再確認を促す
                    let _ = try_notify_config_changed(pending, tx);
                }
                // 停止要求による中断。ハンドルは解放済み
                None => return,
            }
        }
    }

    close_change_notification(change);
}

/// 設定ディレクトリの変更通知ハンドルを開く
///
/// # Arguments
/// * `wide` - NUL 終端の UTF-16 パス
///
/// # Returns
/// * `windows::core::Result<HANDLE>` - 成功時は変更通知ハンドル
fn open_change_notification(wide: &[u16]) -> windows::core::Result<HANDLE> {
    let notify_filter = FILE_NOTIFY_CHANGE_FILE_NAME
        | FILE_NOTIFY_CHANGE_LAST_WRITE
        | FILE_NOTIFY_CHANGE_SIZE
        | FILE_NOTIFY_CHANGE_CREATION;
    // SAFETY: `wide` は NUL 終端の UTF-16 で、呼び出し中は生存する
    unsafe { FindFirstChangeNotificationW(PCWSTR(wide.as_ptr()), false, notify_filter) }
}

/// 変更通知ハンドルを指数バックオフで開き直す
///
/// 停止要求があるまで再試行する。連続失敗が一定回数に達した時点で 1 度だけ利用者へ通知する
///
/// # Arguments
/// * `wide` - NUL 終端の UTF-16 パス
/// * `stop` - 停止フラグ
///
/// # Returns
/// * `Option<HANDLE>` - 再取得できた場合はハンドル、停止要求で中断した場合は `None`
fn reopen_change_notification(wide: &[u16], stop: &StopEvent) -> Option<HANDLE> {
    let mut delay_ms = RETRY_INITIAL_MS;
    let mut attempts = 0_u32;
    let mut notified = false;

    while !stop.wait(delay_ms) {
        match open_change_notification(wide) {
            Ok(handle) => {
                crate::log_warn!("設定ディレクトリ監視を再開した");
                return Some(handle);
            }
            Err(err) => {
                attempts += 1;
                crate::log_warn!("設定ディレクトリ監視の再開に失敗 ({attempts} 回目): {err}");
                if attempts >= RETRY_NOTIFY_AFTER && !notified {
                    notified = true;
                    crate::platform::show_notification(
                        "設定ファイルの監視",
                        "設定ファイルの変更を監視できません。再試行を続けています。反映されない場合はアプリを再起動してください",
                    );
                }
                delay_ms = (delay_ms * 2).min(RETRY_MAX_MS);
            }
        }
    }
    None
}

fn close_change_notification(handle: HANDLE) {
    // SAFETY: 呼び出し元は `FindFirstChangeNotificationW` で得たハンドルを 1 度だけ渡し、以降は使わない
    if let Err(err) = unsafe { FindCloseChangeNotification(handle) } {
        crate::log_warn!("設定ディレクトリ監視ハンドルの解放に失敗: {err}");
    }
}

fn path_to_wide(path: &Path) -> Vec<u16> {
    path.as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

// ======================================================================
// テスト
// ======================================================================
#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicBool;
    use std::sync::mpsc;
    use std::time::Duration;

    use super::*;
    use crate::config::AppConfig;
    use crate::test_helpers::with_temp_config_dir;

    /// 未処理が無いときは `ConfigFileChanged` を送るようにすること
    #[test]
    fn try_notify_sends_when_not_pending() {
        let (tx, rx) = mpsc::channel();
        let pending = AtomicBool::new(false);

        assert!(try_notify_config_changed(&pending, &tx));
        assert!(pending.load(Ordering::Acquire));
        assert!(matches!(
            rx.try_recv(),
            Ok(ClipboardCommand::ConfigFileChanged)
        ));
    }

    /// 未処理中は追加の `ConfigFileChanged` を送らないようにすること
    #[test]
    fn try_notify_coalesces_while_pending() {
        let (tx, rx) = mpsc::channel();
        let pending = AtomicBool::new(false);

        assert!(try_notify_config_changed(&pending, &tx));
        assert!(!try_notify_config_changed(&pending, &tx));
        assert!(matches!(
            rx.try_recv(),
            Ok(ClipboardCommand::ConfigFileChanged)
        ));
        assert!(rx.try_recv().is_err());
    }

    /// フラグを下げた後は再び通知できるようにすること
    #[test]
    fn clear_pending_allows_next_notify() {
        let (tx, rx) = mpsc::channel();
        let pending = AtomicBool::new(false);

        assert!(try_notify_config_changed(&pending, &tx));
        let _ = rx.try_recv();
        clear_config_changed_pending(&pending);

        assert!(try_notify_config_changed(&pending, &tx));
        assert!(matches!(
            rx.try_recv(),
            Ok(ClipboardCommand::ConfigFileChanged)
        ));
    }

    /// 送信失敗時は未処理フラグを戻すようにすること
    #[test]
    fn try_notify_clears_pending_when_send_fails() {
        let (tx, rx) = mpsc::channel();
        drop(rx);
        let pending = AtomicBool::new(false);

        assert!(!try_notify_config_changed(&pending, &tx));
        assert!(!pending.load(Ordering::Acquire));
    }

    /// 起動失敗の `Display` がユーザー向け文言になるようにすること
    #[test]
    fn config_watcher_error_display() {
        let spawn = ConfigWatcherError::Spawn("os error".into());
        assert!(spawn.to_string().contains("設定監視スレッドの起動に失敗"));

        let init = ConfigWatcherError::Init("watch".into());
        assert!(
            init.to_string()
                .contains("設定ディレクトリ監視の初期化に失敗")
        );

        assert_eq!(
            ConfigWatcherError::ReadyChannelClosed.to_string(),
            "設定監視スレッドが準備完了前に終了した"
        );
    }

    /// 停止通知済みなら待機を即座に打ち切ること
    #[test]
    fn stop_event_wait_returns_early_on_signal() {
        let stop = StopEvent::new().expect("event");
        stop.signal();
        let started = std::time::Instant::now();

        assert!(stop.wait(10_000));
        assert!(started.elapsed() < Duration::from_secs(1));
    }

    /// 停止通知が無ければ時間切れまで待ち `false` を返すこと
    #[test]
    fn stop_event_wait_times_out_without_signal() {
        let stop = StopEvent::new().expect("event");

        assert!(!stop.wait(150));
    }

    /// 設定ファイルの書き込みで `ConfigFileChanged` を受け取れるようにすること
    #[test]
    fn watcher_notifies_on_config_write() {
        with_temp_config_dir(|| {
            let watch_dir = crate::config::get_config_dir().expect("config dir");
            let (tx, rx) = mpsc::channel();
            let pending = Arc::new(AtomicBool::new(false));
            let watcher =
                ConfigFileWatcher::start_watching(watch_dir, tx, pending).expect("watcher start");

            AppConfig::default().save().expect("config save");

            let received = rx.recv_timeout(Duration::from_secs(3));
            watcher.stop();
            assert!(
                matches!(received, Ok(ClipboardCommand::ConfigFileChanged)),
                "書き込み後に ConfigFileChanged を受け取ること: {received:?}"
            );
        });
    }
}
