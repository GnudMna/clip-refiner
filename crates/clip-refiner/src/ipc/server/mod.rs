//! ワンショット IPC サーバー (常駐側)
//!
//! パイプは現在ユーザー専用 DACL で作成し、他ユーザーからの接続を拒否する
//! 接続ごとに処理スレッドへ渡し、応答待ちの接続があっても次の接続を受け付ける
//! 要求の読み取りには期限を設け、要求を送らない接続が処理枠を占有し続けないようにする
//! パイプは overlapped I/O で作成し、到着や接続をイベント待ちで検知する (ポーリングしない)

mod overlapped;
mod pipe;
#[cfg(test)]
mod tests;

use std::fs::File;
use std::io::{self, BufReader, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use anyhow::{Context, Result};

use self::overlapped::{DeadlineReader, PipeWriter};
use self::pipe::connect_pipe;
use super::protocol::{
    BoundedLine, OneshotIpcRequest, OneshotIpcResponse, parse_request, read_bounded_line,
};
use super::session::resident_pipe_name;
use crate::consts;
use crate::tray::worker::ClipboardWorkerHandle;

pub(in crate::ipc) use self::pipe::create_pipe_instance_named;

// ======================================================================
// 定数
// ======================================================================
/// ワーカー応答待ちの上限
const WORKER_REPLY_TIMEOUT: Duration = Duration::from_secs(30);
/// 接続から要求 1 行を受け取り終えるまでの上限
pub(crate) const REQUEST_READ_TIMEOUT: Duration = Duration::from_secs(5);
/// 応答 1 件をクライアントへ書き終えるまでの上限
const RESPONSE_WRITE_TIMEOUT: Duration = WORKER_REPLY_TIMEOUT;
/// 同時に処理する接続数の上限
const MAX_ACTIVE_CONNECTIONS: u32 = 4;
/// パイプの作成・接続待ちに失敗してから再試行するまでの間隔
const PIPE_RETRY_INTERVAL: Duration = Duration::from_millis(200);

// ======================================================================
// サーバーハンドル
// ======================================================================
/// ワンショット IPC サーバーのライフタイム管理
pub struct OneshotIpcServer {
    stop: Arc<AtomicBool>,
    /// 処理枠待ちの待受スレッドを停止時に起こすため共有する
    slots: Arc<ActiveSlots>,
    thread: Option<JoinHandle<()>>,
    pipe_name: String,
}

impl OneshotIpcServer {
    /// 現在のログオンセッション用の本番パイプ名で待受スレッドを起動する
    ///
    /// # Arguments
    /// * `worker` - クリップボードワーカーへのハンドル
    ///
    /// # Returns
    /// * `Result<Self>` - 停止時に待受を終了するガード
    ///
    /// # Errors
    /// パイプ名の解決または待受スレッドの起動に失敗した場合
    pub fn start(worker: Arc<ClipboardWorkerHandle>) -> Result<Self> {
        let pipe_name = resident_pipe_name().context("ワンショット IPC のパイプ名の解決に失敗")?;
        // 他プロセスによる本番パイプ名の先取りを避けるため FIRST_PIPE_INSTANCE を付ける
        Self::spawn(worker, pipe_name, REQUEST_READ_TIMEOUT, true)
    }

    /// 指定パイプ名で待受スレッドを起動する
    ///
    /// 統合テストでは本番パイプと衝突しない一意な名前と、短い読み取り期限を渡す
    ///
    /// # Arguments
    /// * `worker` - クリップボードワーカーへのハンドル
    /// * `pipe_name` - `\\.\pipe\...` 形式のパイプ名
    /// * `read_timeout` - 接続から要求 1 行を受け取り終えるまでの上限
    ///
    /// # Returns
    /// * `Result<Self>` - 停止時に待受を終了するガード
    ///
    /// # Errors
    /// 待受スレッドの起動に失敗した場合
    #[cfg(any(test, feature = "test-helpers"))]
    pub(crate) fn start_named(
        worker: Arc<ClipboardWorkerHandle>,
        pipe_name: String,
        read_timeout: Duration,
    ) -> Result<Self> {
        // テスト用パイプは FIRST_PIPE_INSTANCE を付けない
        // 連続接続でインスタンス再作成が失敗し、クライアントが応答待ちのまま残るのを避ける
        Self::spawn(worker, pipe_name, read_timeout, false)
    }

    /// 待受スレッドを起動する
    ///
    /// # Arguments
    /// * `worker` - クリップボードワーカーへのハンドル
    /// * `pipe_name` - `\\.\pipe\...` 形式のパイプ名
    /// * `read_timeout` - 接続から要求 1 行を受け取り終えるまでの上限
    /// * `first_instance_only` - 手持ちインスタンスが無いときの作成に `FILE_FLAG_FIRST_PIPE_INSTANCE` を付けるか
    ///
    /// # Returns
    /// * `Result<Self>` - 停止時に待受を終了するガード
    ///
    /// # Errors
    /// 待受スレッドの起動に失敗した場合
    fn spawn(
        worker: Arc<ClipboardWorkerHandle>,
        pipe_name: String,
        read_timeout: Duration,
        first_instance_only: bool,
    ) -> Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = Arc::clone(&stop);
        let slots = Arc::new(ActiveSlots::new());
        let loop_slots = Arc::clone(&slots);
        let listen_name = pipe_name.clone();
        let thread = thread::Builder::new()
            .name("clip-refiner-oneshot-ipc".into())
            .spawn(move || {
                run_server_loop(
                    &worker,
                    &stop_flag,
                    &loop_slots,
                    &listen_name,
                    first_instance_only,
                    read_timeout,
                );
            })
            .context("ワンショット IPC 待受スレッドの起動に失敗")?;

        Ok(Self {
            stop,
            slots,
            thread: Some(thread),
            pipe_name,
        })
    }

    /// 待受を停止し、ブロッキング中の `ConnectNamedPipe` と処理枠待ちを解除する
    fn shutdown(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        self.slots.wake_all();
        // 待受解除用のダミー接続
        let _ = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&self.pipe_name);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for OneshotIpcServer {
    fn drop(&mut self) {
        self.shutdown();
    }
}

// ======================================================================
// 処理中の接続
// ======================================================================
/// 処理スレッドへ渡した接続
///
/// 破棄時にパイプを閉じてから処理中の接続数を減らし、待受ループの処理枠を空ける
struct ActiveConnection {
    /// 接続済みのパイプ
    pipe: File,
    /// 処理枠の占有。フィールドは宣言順に破棄されるため `pipe` より後ろに置く
    _slot: ActiveSlot,
}

impl ActiveConnection {
    /// 処理中の接続数を増やして接続を登録する
    ///
    /// # Arguments
    /// * `pipe` - 接続済みのパイプ
    /// * `active` - 処理中の接続数
    ///
    /// # Returns
    /// * `Self` - 破棄時に接続数を戻すガード
    fn register(pipe: File, active: &Arc<ActiveSlots>) -> Self {
        active.acquire();
        Self {
            pipe,
            _slot: ActiveSlot(Arc::clone(active)),
        }
    }
}

/// 処理中の接続数を 1 つ分占有するガード
///
/// 接続数が 0 になった時点でパイプのインスタンスが残っていないよう、`pipe` より後に破棄する
struct ActiveSlot(Arc<ActiveSlots>);

impl Drop for ActiveSlot {
    fn drop(&mut self) {
        self.0.release();
    }
}

/// 処理中の接続数と、枠が空くのを待つ `Condvar`
struct ActiveSlots {
    count: Mutex<u32>,
    freed: Condvar,
}

impl ActiveSlots {
    /// 接続数 0 の状態で生成する
    fn new() -> Self {
        Self {
            count: Mutex::new(0),
            freed: Condvar::new(),
        }
    }

    /// 接続数のロックを取得する (ポイズン時も値をそのまま使う)
    fn lock(&self) -> MutexGuard<'_, u32> {
        self.count.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// 現在の処理中の接続数を返す
    fn current(&self) -> u32 {
        *self.lock()
    }

    /// 接続数を 1 増やす
    fn acquire(&self) {
        *self.lock() += 1;
    }

    /// 接続数を 1 減らし、待機中の待受スレッドを起こす
    fn release(&self) {
        {
            let mut count = self.lock();
            *count = count.saturating_sub(1);
        }
        self.freed.notify_all();
    }

    /// 待機中のスレッドを全て起こす
    ///
    /// 停止フラグの設定後に呼ぶ。ロックを挟むことで、待機直前の確認との間で起こし損ねない
    fn wake_all(&self) {
        drop(self.lock());
        self.freed.notify_all();
    }

    /// 処理中の接続数が上限未満になるまで待つ
    ///
    /// # Arguments
    /// * `stop` - 停止要求フラグ
    ///
    /// # Returns
    /// * `bool` - 処理枠が空いた場合は `true`、待機中に停止要求を受けた場合は `false`
    fn wait_for_free(&self, stop: &AtomicBool) -> bool {
        let mut count = self.lock();
        while *count >= MAX_ACTIVE_CONNECTIONS {
            if stop.load(Ordering::SeqCst) {
                return false;
            }
            count = self
                .freed
                .wait(count)
                .unwrap_or_else(PoisonError::into_inner);
        }
        true
    }
}

// ======================================================================
// 待受ループ
// ======================================================================
fn run_server_loop(
    worker: &Arc<ClipboardWorkerHandle>,
    stop: &AtomicBool,
    active: &Arc<ActiveSlots>,
    pipe_name: &str,
    first_instance_only: bool,
    read_timeout: Duration,
) {
    let mut listening: Option<File> = None;

    while !stop.load(Ordering::SeqCst) {
        let pipe = match listening.take() {
            Some(pipe) => pipe,
            // 待受も処理中の接続も無いときだけ名前を確保し直す
            // 手持ちがある状態で FIRST_PIPE_INSTANCE を付けると作成が失敗し続ける
            None => match create_pipe_instance_named(
                pipe_name,
                should_claim_name(first_instance_only, active),
            ) {
                Ok(pipe) => pipe,
                Err(err) => {
                    crate::log_warn!("ワンショット IPC パイプの作成に失敗: {err}");
                    thread::sleep(PIPE_RETRY_INTERVAL);
                    continue;
                }
            },
        };

        // 作成前に停止要求とダミー接続が済んでいた場合に `ConnectNamedPipe` で止まらないよう確認する
        if stop.load(Ordering::SeqCst) {
            break;
        }

        if let Err(err) = connect_pipe(&pipe) {
            crate::log_debug!("ワンショット IPC 接続待ち失敗: {err}");
            // 失敗が続いてもビジーループにならないよう、インスタンスを作り直す前に待つ
            thread::sleep(PIPE_RETRY_INTERVAL);
            continue;
        }

        if stop.load(Ordering::SeqCst) || !wait_for_free_slot(active, stop) {
            break;
        }

        let connection = ActiveConnection::register(pipe, active);
        // 接続を保持している間に次の待受インスタンスを作る (FIRST_PIPE_INSTANCE は付けない)
        listening = match create_pipe_instance_named(pipe_name, false) {
            Ok(next) => Some(next),
            Err(err) => {
                crate::log_debug!("ワンショット IPC 次インスタンスの作成に失敗: {err}");
                None
            }
        };
        spawn_connection_handler(connection, worker, read_timeout);
    }
}

/// 新しいパイプインスタンスの作成に `FILE_FLAG_FIRST_PIPE_INSTANCE` を付けるか判定する
///
/// 待受インスタンスを持たない呼び出し側から使うため、手持ちは処理中の接続だけになる
///
/// # Arguments
/// * `first_instance_only` - 名前の先取り防止が有効か
/// * `active` - 処理中の接続数
///
/// # Returns
/// * `bool` - 手持ちインスタンスが無く、先取り防止が有効な場合は `true`
fn should_claim_name(first_instance_only: bool, active: &ActiveSlots) -> bool {
    first_instance_only && active.current() == 0
}

/// 処理中の接続数が上限未満になるまでイベントで待つ
///
/// # Arguments
/// * `active` - 処理中の接続数
/// * `stop` - 停止要求フラグ
///
/// # Returns
/// * `bool` - 処理枠が空いた場合は `true`、待機中に停止要求を受けた場合は `false`
fn wait_for_free_slot(active: &ActiveSlots, stop: &AtomicBool) -> bool {
    active.wait_for_free(stop)
}

/// 接続済みクライアントを専用スレッドで処理する
///
/// スレッドを起動できない場合は接続を閉じる (クライアントは切断を検知する)
///
/// # Arguments
/// * `connection` - 処理中として登録済みの接続
/// * `worker` - クリップボードワーカーへのハンドル
/// * `read_timeout` - 要求 1 行を受け取り終えるまでの上限
fn spawn_connection_handler(
    connection: ActiveConnection,
    worker: &Arc<ClipboardWorkerHandle>,
    read_timeout: Duration,
) {
    let worker = Arc::clone(worker);
    let spawned = thread::Builder::new()
        .name("clip-refiner-oneshot-ipc-conn".into())
        .spawn(move || {
            handle_connected_client(&connection.pipe, &worker, read_timeout);
        });
    if let Err(err) = spawned {
        crate::log_warn!("ワンショット IPC 接続処理スレッドの起動に失敗: {err}");
    }
}

fn handle_connected_client(pipe: &File, worker: &ClipboardWorkerHandle, read_timeout: Duration) {
    let mut reader = BufReader::new(DeadlineReader::new(pipe, read_timeout));
    let line = match read_bounded_line(&mut reader) {
        Ok(BoundedLine::Line(line)) => line,
        Ok(BoundedLine::Eof) => return,
        Ok(BoundedLine::TooLarge) => {
            crate::log_warn!("ワンショット IPC 要求が大きすぎるため破棄");
            return;
        }
        Err(err) if err.kind() == io::ErrorKind::TimedOut => {
            crate::log_warn!("ワンショット IPC 要求が期限内に届かないため切断");
            return;
        }
        Err(err) => {
            crate::log_warn!("ワンショット IPC 要求の読み取りに失敗: {err}");
            return;
        }
    };

    let trimmed = line.trim();
    if trimmed.is_empty() {
        return;
    }

    let request = match parse_request(trimmed) {
        Ok(request) => request,
        Err(err) => {
            crate::log_warn!("ワンショット IPC 要求の解析に失敗: {err}");
            let _ = write_response(
                pipe,
                &OneshotIpcResponse::error(String::new(), "要求を解釈できませんでした"),
            );
            return;
        }
    };

    let response = dispatch_request(request, worker);
    if let Err(err) = write_response(pipe, &response) {
        crate::log_warn!("ワンショット IPC 応答の書き込みに失敗: {err}");
    }
}

fn dispatch_request(
    request: OneshotIpcRequest,
    worker: &ClipboardWorkerHandle,
) -> OneshotIpcResponse {
    let request_id = request.request_id().to_string();
    let (pipeline, refine_ctx) = request.into_pipeline_and_context();

    if pipeline.is_empty() {
        return OneshotIpcResponse::error(request_id, "加工パイプラインが空です");
    }

    if pipeline.len() > consts::MAX_PIPELINE_LENGTH {
        return OneshotIpcResponse::error(
            request_id,
            format!(
                "加工パイプラインが長すぎます (上限 {} 段)",
                consts::MAX_PIPELINE_LENGTH
            ),
        );
    }

    match worker.process_oneshot(pipeline, refine_ctx, WORKER_REPLY_TIMEOUT) {
        Ok(result) => result.into_response(request_id),
        Err(err) => OneshotIpcResponse::error(request_id, err.to_string()),
    }
}

fn write_response(stream: &File, response: &OneshotIpcResponse) -> std::io::Result<()> {
    let body = serde_json::to_string(response)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let mut writer = PipeWriter::new(stream, RESPONSE_WRITE_TIMEOUT);
    writeln!(writer, "{body}")?;
    writer.flush()
}
