use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, BufReader, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Barrier};
use std::thread;
use std::time::{Duration, Instant};

use super::super::protocol::{
    BoundedLine, OneshotIpcRequest, OneshotIpcStatus, OneshotRegexOverride, read_bounded_line,
};
use super::overlapped::{DeadlineReader, PipeWriter};
use super::pipe::{connect_pipe, create_pipe_instance_named};
use super::{
    ActiveSlots, MAX_ACTIVE_CONNECTIONS, OneshotIpcServer, REQUEST_READ_TIMEOUT, dispatch_request,
    should_claim_name, wait_for_free_slot,
};
use crate::consts;
use crate::refiner::RefineMode;
use crate::test_helpers::{stub_worker, test_app_state_arc, wait_for_oneshot_pipe};

/// 期限付き読み取りテストの期限
const SHORT_READ_TIMEOUT: Duration = Duration::from_millis(200);

/// 接続済みのサーバー側パイプとクライアントを作る
fn connected_pair(label: &str) -> (File, File) {
    let pipe_name = format!(
        r"\\.\pipe\com.gnudmna.clip-refiner.oneshot-deadline-{label}-{}",
        std::process::id()
    );
    let server = create_pipe_instance_named(&pipe_name, true).expect("create pipe");
    let client = OpenOptions::new()
        .read(true)
        .write(true)
        .open(&pipe_name)
        .expect("open pipe");
    connect_pipe(&server).expect("connect pipe");
    (server, client)
}

/// 期限付きで 1 行読み取る
fn read_line_with_deadline(server: &File) -> io::Result<BoundedLine> {
    let mut reader = BufReader::new(DeadlineReader::new(server, SHORT_READ_TIMEOUT));
    read_bounded_line(&mut reader)
}

/// 待受スレッド起動に成功したらサーバーガードを返すようにすること
#[test]
fn start_named_returns_ok_when_thread_spawns() {
    let (worker, _rx) = stub_worker(&test_app_state_arc());
    let pipe_name = format!(
        r"\\.\pipe\com.gnudmna.clip-refiner.oneshot-start-test-{}",
        std::process::id()
    );
    let server = OneshotIpcServer::start_named(worker, pipe_name.clone(), REQUEST_READ_TIMEOUT)
        .expect("待受スレッドを起動できる");
    assert!(
        wait_for_oneshot_pipe(&pipe_name, Duration::from_secs(2)),
        "待受開始を検知できること"
    );
    drop(server);
}

/// 現在ユーザー専用 DACL のパイプへ同一ユーザーが接続できるようにすること
#[test]
fn owner_only_pipe_allows_same_user_connect() {
    let pipe_name = format!(
        r"\\.\pipe\com.gnudmna.clip-refiner.oneshot-acl-test-{}",
        std::process::id()
    );
    let barrier = Arc::new(Barrier::new(2));
    let server_barrier = Arc::clone(&barrier);
    let server_name = pipe_name.clone();

    let server = thread::spawn(move || {
        let pipe = create_pipe_instance_named(&server_name, true).expect("create pipe");
        server_barrier.wait();
        connect_pipe(&pipe).expect("connect pipe");
        let mut reader = BufReader::new(DeadlineReader::new(&pipe, REQUEST_READ_TIMEOUT));
        let mut line = String::new();
        reader.read_line(&mut line).expect("read");
        assert_eq!(line.trim(), "ping");
        let mut writer = PipeWriter::new(&pipe, REQUEST_READ_TIMEOUT);
        writeln!(writer, "pong").expect("write");
        writer.flush().expect("flush");
    });

    barrier.wait();
    // パイプ作成直後の接続競合を避ける
    thread::sleep(Duration::from_millis(20));

    let mut client = OpenOptions::new()
        .read(true)
        .write(true)
        .open(&pipe_name)
        .expect("open pipe as current user");
    writeln!(client, "ping").expect("client write");
    client.flush().expect("client flush");

    let mut reader = BufReader::new(client);
    let mut line = String::new();
    reader.read_line(&mut line).expect("client read");
    assert_eq!(line.trim(), "pong");

    server.join().expect("server join");
}

/// 指定数の処理枠を埋めた `ActiveSlots` を作る
fn slots_with(count: u32) -> ActiveSlots {
    let slots = ActiveSlots::new();
    for _ in 0..count {
        slots.acquire();
    }
    slots
}

/// 処理枠に空きがあれば待たずに `true` を返すこと
#[test]
fn wait_for_free_slot_returns_true_when_below_limit() {
    let active = slots_with(MAX_ACTIVE_CONNECTIONS - 1);
    let stop = AtomicBool::new(false);
    assert!(wait_for_free_slot(&active, &stop));
}

/// 手持ちインスタンスが無く先取り防止が有効なときだけ名前を確保すること
#[test]
fn should_claim_name_only_without_held_instances() {
    let idle = slots_with(0);
    let busy = slots_with(1);
    assert!(should_claim_name(true, &idle));
    assert!(!should_claim_name(true, &busy));
    assert!(!should_claim_name(false, &idle));
}

/// 処理枠が埋まったまま停止要求を受けたら `false` を返すこと
#[test]
fn wait_for_free_slot_returns_false_on_stop() {
    let active = slots_with(MAX_ACTIVE_CONNECTIONS);
    let stop = AtomicBool::new(true);
    assert!(!wait_for_free_slot(&active, &stop));
}

/// 枠が埋まって待機中に解放されると、待たされていた側が `true` で戻ること
#[test]
fn wait_for_free_slot_wakes_when_slot_released() {
    let active = Arc::new(slots_with(MAX_ACTIVE_CONNECTIONS));
    let stop = Arc::new(AtomicBool::new(false));

    let waiter = {
        let active = Arc::clone(&active);
        let stop = Arc::clone(&stop);
        thread::spawn(move || wait_for_free_slot(&active, &stop))
    };
    active.release();

    assert!(waiter.join().expect("待機スレッドが完了する"));
}

/// 枠が埋まって待機中に停止要求と起床を受けると、待機側が `false` で戻ること
#[test]
fn wait_for_free_slot_wakes_on_stop() {
    let active = Arc::new(slots_with(MAX_ACTIVE_CONNECTIONS));
    let stop = Arc::new(AtomicBool::new(false));

    let waiter = {
        let active = Arc::clone(&active);
        let stop = Arc::clone(&stop);
        thread::spawn(move || wait_for_free_slot(&active, &stop))
    };
    stop.store(true, Ordering::SeqCst);
    active.wake_all();

    assert!(!waiter.join().expect("待機スレッドが完了する"));
}

/// 期限内に届いた要求行を読み取れるようにすること
#[test]
fn deadline_reader_reads_line_sent_in_time() {
    let (server, mut client) = connected_pair("line");
    writeln!(client, "ping").expect("client write");
    client.flush().expect("client flush");

    assert_eq!(
        read_line_with_deadline(&server).expect("read"),
        BoundedLine::Line("ping".into())
    );
}

/// 何も送らない接続は期限で `TimedOut` とすること
#[test]
fn deadline_reader_times_out_without_data() {
    let (server, _client) = connected_pair("idle");

    let started = Instant::now();
    let err = read_line_with_deadline(&server).expect_err("タイムアウトを期待");

    assert_eq!(err.kind(), io::ErrorKind::TimedOut);
    // 期限を過ぎてから打ち切り、無期限には待たない
    assert!(started.elapsed() >= SHORT_READ_TIMEOUT);
    assert!(started.elapsed() < SHORT_READ_TIMEOUT * 10);
}

/// 改行を送らないまま止まった接続も期限で `TimedOut` とすること
#[test]
fn deadline_reader_times_out_on_partial_line() {
    let (server, mut client) = connected_pair("partial");
    client.write_all(b"{\"type\":").expect("client write");
    client.flush().expect("client flush");

    let err = read_line_with_deadline(&server).expect_err("タイムアウトを期待");

    assert_eq!(err.kind(), io::ErrorKind::TimedOut);
}

/// 何も送らずに切断した接続は EOF とすること
#[test]
fn deadline_reader_returns_eof_on_disconnect() {
    let (server, client) = connected_pair("disconnect");
    drop(client);

    assert_eq!(
        read_line_with_deadline(&server).expect("read"),
        BoundedLine::Eof
    );
}

/// クライアントが読まないまま書き込みがバッファを超えたら期限で `TimedOut` とすること
#[test]
fn pipe_writer_times_out_when_client_does_not_read() {
    let (server, _client) = connected_pair("write-stall");
    // パイプバッファ (64 KiB) を確実に超える量
    let payload = vec![b'x'; 1024 * 1024];

    let started = Instant::now();
    let mut writer = PipeWriter::new(&server, SHORT_READ_TIMEOUT);
    let err = writer.write_all(&payload).expect_err("タイムアウトを期待");

    assert_eq!(err.kind(), io::ErrorKind::TimedOut);
    // 期限を過ぎてから打ち切り、無期限には待たない
    assert!(started.elapsed() >= SHORT_READ_TIMEOUT);
    assert!(started.elapsed() < SHORT_READ_TIMEOUT * 10);
}

/// 送信後に切断した接続でも未読の要求行を読み取れるようにすること
#[test]
fn deadline_reader_reads_pending_data_after_disconnect() {
    let (server, mut client) = connected_pair("pending");
    writeln!(client, "ping").expect("client write");
    client.flush().expect("client flush");
    drop(client);

    assert_eq!(
        read_line_with_deadline(&server).expect("read"),
        BoundedLine::Line("ping".into())
    );
}

/// 上限を超える段数のパイプラインはワーカーへ渡さず拒否すること
#[test]
fn dispatch_request_rejects_pipeline_over_limit() {
    let (worker, _rx) = stub_worker(&test_app_state_arc());
    let request = OneshotIpcRequest::ProcessClipboard {
        request_id: "req-long".into(),
        pipeline: vec![RefineMode::Trim; consts::MAX_PIPELINE_LENGTH + 1],
        regex: OneshotRegexOverride::default(),
    };

    let response = dispatch_request(request, &worker);

    // 要求 ID を引き継ぎ、長さ超過のエラーを返す
    assert_eq!(response.request_id, "req-long");
    assert_eq!(response.status, OneshotIpcStatus::Error);
    assert!(response.message.contains("長すぎ"));
}
