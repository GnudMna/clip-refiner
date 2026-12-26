# テストと品質チェック

テストの実行方法、品質チェック一式 (`check.ps1`)、テストの構成とテスト用ヘルパー、E2E・プロパティテスト・ファジング・性能計測、静的検査・カバレッジ・Git フックをまとめる。環境の準備は [setup.md](setup.md) を参照。

日常の変更では [テストの実行](#テストの実行) と [品質チェック](#品質チェック) を、テストを書くときは [テストの構成](#テストの構成) と [テスト用ヘルパー](#テスト用ヘルパー-test_helpers) を参照する。[プロパティテスト](#プロパティテスト-proptest)・[ファジング](#ファジング-cargo-fuzz)・[性能計測](#性能計測) は変換や表示まわりを追加・変更したときに使う。

## テストの実行

変更中は対象テストを絞り、完了前に [品質チェック](#品質チェック) 一式 (`check.ps1`) を実行する。

```powershell
# 単体テスト・統合テスト (check.ps1 と同じ条件。--release を付けても通る)
cargo test --all-targets --features test-helpers

# 特定の統合テストのみ実行 (短いフィードバックループ。統合テストは 1 つの実行ファイル `flow` にまとめてあり、モジュール名で絞る)
cargo test --test flow monitor::
cargo test --test flow settings::

# UI 純粋ロジック (Node.js。未インストール時はスキップ)
cargo test --test flow settings_shared_logic::
cargo test --test flow selector_logic::

# core をテキスト変換のみ (feature なし) で検証
cargo test -p clip-refiner-core --no-default-features --all-targets --features test-helpers

# ライブラリ API のドキュメントを生成
cargo doc -p clip-refiner-core --no-deps --open
```

UI ロジックテストと Rust ↔ JS の型テスト (`webview_contract_tests`) は Node.js 未インストール時 (型テストは `pnpm install --frozen-lockfile` 未実行で TypeScript が無いときも) にスキップする (`note:` を出力)。`check.ps1` は Node.js を検証し `CLIP_REFINER_REQUIRE_NODE=1` で必須化する。意図的にスキップする場合は `CLIP_REFINER_SKIP_NODE_TESTS=1` を設定する。

### UI バンドルの再生成

UI の TypeScript (`crates/clip-refiner/src/ui/`) を変更したら `pnpm run build:ui` でバンドルを再生成し、`*.bundle.js` も同じコミットに含める。

設定画面とセレクターの UI は ESM (`import`/`export`) に分割し、`pnpm run build:ui` (`scripts/common/build-ui.ts` / esbuild) で IIFE バンドル (`settings.bundle.js` / `quick_selector.bundle.js` / `clip_selector.bundle.js`) にまとめる。Rust は生成物を `include_str!` で埋め込むため、バンドルはリポジトリにコミットし、`cargo build` 単体では Node.js を要求しない。ソースだけ更新してバンドルを忘れる事故は 2 段で防ぐ。

1. バンドル先頭に入力ファイル一覧 (`build-ui.ts` 自身を含む) と SHA-256 を刻み、`cargo test` の `flow/ui_bundle.rs` が Node.js なしで再計算して照合する
2. `check.ps1` の `pnpm run build:ui:check` が作業ツリーを書き換えずに再生成し、コミット済みバンドルとバイト比較する (手編集や esbuild の版差も検出する)

UI のファイル構成と `innerHTML` の扱いは [アーキテクチャ](architecture.md#webview-ui-srcui) を参照。

## 品質チェック

`scripts/windows/check.ps1` で品質チェック一式を実行する。コード整形だけなら `scripts/windows/format.ps1` で rustfmt と Prettier を適用し、markdownlint で自動修正できる Markdown の違反を直す。

```powershell
./scripts/windows/check.ps1
./scripts/windows/format.ps1
# WebView E2E のみスキップする場合 (どちらも同じ。pre-push は -SkipE2E を指定する)
./scripts/windows/check.ps1 -SkipE2E
# 基準ブランチ (develop など) との差分に関係するレーンだけを実行する (作業中の素早い確認用)
./scripts/windows/check.ps1 -Quick
$env:CLIP_REFINER_SKIP_E2E = '1'; ./scripts/windows/check.ps1
# テストをカバレッジ計測付きで実行する場合 (cargo-llvm-cov)
./scripts/windows/check.ps1 -Coverage
# または
$env:CLIP_REFINER_COVERAGE = '1'; ./scripts/windows/check.ps1
```

`check.ps1` は Node.js の確認と `pnpm install --frozen-lockfile` (依存が変わったときだけ) を先に済ませ、続けて supply レーン (整形検証・cargo deny)・rust レーン (clippy・rustdoc・テスト)・pnpm レーンを並列に実行する。レーン内は上から順に実行して最初の失敗で止まる。1 つのレーンが失敗しても、他は最後まで実行し、全レーンの終了後に失敗したレーンを報告する。出力は行頭に `[supply]` / `[rust]` / `[pnpm]` を付けて混在表示する。clippy・rustdoc・テストの cargo は `target` のロックを取り合うため rust レーンにまとめ、`target` を使わない整形検証と cargo deny (advisory DB の取得で待つ) は supply レーンに分けている。並列実行の共通処理は `scripts/common/parallel.ps1`。

| 順 | レーン | 内容 | 相当するコマンド |
| :--- | :--- | :--- | :--- |
| 1 | 先行 | Node.js の確認 (`CLIP_REFINER_REQUIRE_NODE=1` を設定) と依存のインストール | `pnpm install --frozen-lockfile` |
| 2 | supply | Rust の整形検証 | `cargo fmt --check` |
| 3 | rust | Clippy (アプリ全体 + core の feature なし) | `cargo clippy --all-targets --features test-helpers -- -D warnings` ほか |
| 4 | rust | rustdoc (壊れた intra-doc リンクなどの警告をエラー扱い。core の feature なしを含む) | `RUSTDOCFLAGS='-D warnings' cargo doc --workspace --no-deps --features test-helpers` ほか |
| 5 | supply | サプライチェーン監査 | `cargo deny check` |
| 6 | rust | テスト (doctest 含む。`-Coverage` 時は `cargo llvm-cov`。`cargo-nextest` があれば doctest 以外をそれで実行) | `cargo test --all-targets --features test-helpers` ほか |
| 7 | pnpm | npm パッケージ依存の脆弱性監査 (high 以上で失敗。low / moderate は許容) | `pnpm run audit:deps` |
| 8 | pnpm | UI バンドルの最新性・ESLint・Prettier・TypeScript 型チェック・未使用 export・UI のカバレッジの下限 | `pnpm run build:ui:check` / `pnpm run lint` / `pnpm run format:check` / `pnpm run typecheck` / `pnpm run knip` / `pnpm run test:ui:coverage` |
| 9 | pnpm | markdownlint | `pnpm run lint:md` |
| 10 | 後続 | WebView E2E (`-SkipE2E` / `CLIP_REFINER_SKIP_E2E=1` / GUI セッションなしでスキップ) | `cargo build --all-targets --features test-helpers` → `pnpm run test:e2e` |

E2E 用のビルドは対象と feature を `cargo test` と揃え、互いのビルド結果を無効にし合わないようにする (`-p clip-refiner` だけでは dev-dependencies の feature が統合されず、毎回再コンパイルになる)。テスト・E2E 用ビルド・カバレッジの cargo は、リンカーがライブラリを開けない一過性の失敗 (`LNK1104`。並列リンク中にウイルス対策ソフトのスキャンと競合して起きると推定) のときだけ 1 回再実行する。並列化と再実行の判定のため出力を行単位で中継するので、cargo の進捗バーと色は出ない。

`-Quick` は基準ブランチ (`origin/develop`、なければ `develop` / `main`) との分岐点以降の変更 (コミット済み・作業ツリー・未追跡) から、実行するレーンを絞る。判定は `scripts/common/changed-files.ps1` にある。

| 変更の内容 | 実行するもの |
| :--- | :--- |
| `e2e/`、`package.json`、ESLint・Prettier などの設定、`scripts/common/*.ts` だけ | pnpm レーン (+ アプリ・E2E に関われば E2E) |
| `.rs`、`Cargo.*`、`deny.toml`、`clippy.toml`、`rustfmt.toml`、`about.toml`、`rust-toolchain.toml`、`.cargo/` だけ | supply・rust レーン (E2E は `crates/clip-refiner/`・`crates/clip-refiner-updater/`・ルートの `Cargo.*`・`.cargo/`・`rust-toolchain.toml` の変更時のみ。`crates/clip-refiner-core/` だけの変更では実行しない) |
| 上記のどちらにも当たらないファイル (`crates/` の `.rs` 以外、`docs/`、`scripts/`、`CHANGELOG.md`、`assets/` など) | 全レーン (`cargo test` が docs と UI バンドルの整合も検証するため) |

基準が見つからない、または差分が無いときは全チェックを実行する。PR 前・リリース前の最終確認は `-Quick` なしで行う。

`check.ps1` の各段を個別に実行するときは、表の「相当するコマンド」を使う。「ほか」にあたる core の feature なしと doctest は次のとおり。カバレッジ付きのテストは [Rust カバレッジ](#rust-カバレッジ-cargo-llvm-cov) を参照。

```powershell
cargo clippy -p clip-refiner-core --no-default-features --all-targets --features test-helpers -- -D warnings
$env:RUSTDOCFLAGS = '-D warnings'; cargo doc -p clip-refiner-core --no-default-features --no-deps
cargo test -p clip-refiner-core --no-default-features --all-targets --features test-helpers
cargo test --doc --features test-helpers
```

## テストの構成

### 統合テスト (`tests/flow/`)

統合テスト (`crates/clip-refiner/tests/flow/`) では監視ループ・ワーカー・履歴・正規表現・連続記録・登録クリップの主要経路を検証する。`ClipboardHarness` が監視ループとワーカーコマンドを横断的に駆動する。

| モジュール | 検証内容 |
| :--- | :--- |
| `monitor` | 監視加工、Undo、自動変換無効時のスキップ、履歴上限、本文上限超過時の非加工、同一テキストの再加工抑制、自身の書き戻しスキップ、パイプライン、連続記録中の自動加工停止、HTML 形式の読み取り (`html-to-markdown`) と書き込み (`markdown-to-rich-text`) |
| `worker` | 手動加工 (`ProcessMode`)、変更なし加工、Undo 空実行、履歴復元後の再加工抑制 (Polling / Event)、手動加工の結果の履歴への記録、除外形式の維持 |
| `worker_recovery` | クリップボードワーカーの起動、`restart` による復旧、復旧メニュー表示 |
| `history` | 暗号化履歴の記録・重複処理・復号 |
| `regex` | `config` の正規表現設定、コンパイルキャッシュ、Event 方式 |
| `ocr` | OCR 結果のクリップボード書き込みと再加工抑制 |
| `record` | 連続記録キュー (FIFO、貼り付け排出、履歴との独立性) |
| `clips` | 登録クリップの保存・コピーと再加工抑制、本文・ラベルの編集後のコピー、テンプレートの展開 (通常クリップは展開しない・書式不正時はクリップボードを変えない) と連番、読み込めないクリップの通知、除外形式の付与 |
| `settings` | 設定ウィンドウ IPC のマージ・パッチ適用・監視/正規表現/連続記録/自動変換と連続記録の排他・`config.toml` 永続化往復 |
| `notification` | 通知設定の IPC パッチ・トレイメニュー連携 |
| `platform` | ホットキー解釈・OS 登録・自動起動状態照会 |
| `regex_preview_logic` | 設定 UI の正規表現プレビューのロジック (Node.js 実行) |
| `settings_ui_logic` | 設定 UI のパッチマージのロジック (`settings_patch.ts` / Node.js 実行) |
| `settings_shared_logic` | 設定 UI 共有純粋ロジック (`shared_logic.ts` / Node.js 実行) |
| `settings_context_logic` | 設定 UI の共有状態と、それを参照する HTML 組み立て・制限値・正規表現の検証 (`ctx.ts` / `html_builders.ts` / `limits.ts` / `regex_validation.ts` / Node.js 実行) |
| `settings_panels_logic` | 設定 UI パネル / イベント純粋ロジック (`panels_logic.ts`: サイドバー HTML・WAI-ARIA タブ移動・クリップ行・パイプライン操作・クリック委譲 / Node.js 実行) |
| `selector_logic` | セレクター共有・クイック・登録クリップ純粋ロジック (`selector_common.ts` / `quick_selector_logic.ts` / `clip_selector_logic.ts` / Node.js 実行) |
| `ui_bundle` | コミット済み `*.bundle.js` 先頭の入力一覧・SHA-256 をソースから再計算し、バンドルの再生成忘れを検出 (Node.js 不要) |
| `license_ui` | 設定ウィンドウの情報タブ (`panels.ts`) に載せた著作権表記とライセンス形態が `LICENSE` 冒頭と一致することを検証 (`LICENSE` だけ更新した取り残しを検出。Node.js 不要) |
| `architecture_doc` | `docs/dev/architecture.md` の構成図・基準ディレクトリ付きの表・バッククォート内のパスが実在することを検証 (移動・改名後の記述の取り残しを検出) |
| `oneshot` | ワンショット相当のパイプライン加工・常駐委譲時の監視エコー回避 |
| `oneshot_ipc` | 実名前付きパイプ IPC の往復 (加工成功 / 変更なし / 正規表現上書き / 複数ステッププリセット / 空パイプライン / 不正 JSON / ワーカー停止 / 過大要求 / 連続委譲 / 無応答接続の並行 / 同時処理上限からの回復 / 読み取り期限による無応答・途中送信接続の切断)。パイプ ACL の同一ユーザー接続は `ipc/server/tests.rs` ユニットでも検証 |

### モジュール内のユニットテスト

OCR / 画面キャプチャの直接テストは統合テストではなく、次のモジュール内ユニットテストで行う。

| モジュール | 検証内容 |
| :--- | :--- |
| `platform/screen_capture/capture.rs` | 空矩形拒否、BGRA→RGBA 変換、仮想画面境界、左上小領域の実キャプチャ |
| `platform/ocr/recognize.rs` | 空画像拒否、RGBA→BGRA 変換、`SoftwareBitmap` 生成、単色画像でのパイプライン完走 (エンジン未導入時は初期化失敗を許容) |
| `platform/ocr/prepare.rs` / `normalize.rs` | 小画像拡大・最近傍補間・日本語スペース除去 |
| `platform/ocr_overlay/overlay_window.rs` | 生成・表示・非表示、マウスメッセージ注入による範囲確定、Escape キャンセル、枠色ピクセル |
| `platform/ocr_overlay/layered.rs` | 選択範囲の透明化、暗転復元、透明穴+枠色のプレビュー画素 |
| `platform/ocr_overlay/geometry.rs` | 矩形正規化、仮想デスクトップ座標変換、`LPARAM` 往復 |
| `tray/ocr/capture.rs` | 擬似表示トグル、`OcrJobGate` 世代破棄・スロット待ち後破棄 |

OCR オーバーレイは WebView ではない (Win32 レイヤードウィンドウ) ため、ライフサイクル・ドラッグ確定・枠描画は上表のユニットテストで回帰検知する。ホットキーによる OCR とセレクターの相互排他は `tray/hotkey/tests.rs`、OCR 結果のクリップボード書き込みは統合テストの `ocr` で検証する。

### core の公開 API と設定仕様

core クレートの公開加工 API は `crates/clip-refiner-core/tests/` で検証する。設定仕様 (スキーマ番号・既定値・上限) と `docs/user/configuration.md` / README / 生成 TOML の同期は `crates/clip-refiner-core/src/config/spec.rs` のユニットテストが担う。設定項目・上限・既定ホットキーを変えたら、実装・生成コメント・Markdown を同じ変更に含める ([ドキュメント同期](contributing.md#ドキュメント同期))。

| ファイル | 検証内容 |
| :--- | :--- |
| `refine_modes.rs` | 全 `RefineMode` の代表入力・出力とモード追加時のカバレッジ |
| `pipeline_api.rs` | テキスト / クリップボードのパイプライン API |
| `property_transforms.rs` | `proptest` による任意入力で成り立つ性質 ([プロパティテスト](#プロパティテスト-proptest)) |

### アプリ更新 (`clip-refiner-updater/tests/`)

アプリ更新の統合テストは `crates/clip-refiner-updater/tests/update.rs` にある (`flow` ではないため `cargo test -p clip-refiner-updater --test update --features test-helpers` で絞る)。

| ファイル | 検証内容 |
| :--- | :--- |
| `update.rs` | ローカル HTTP モックサーバによる更新確認 → ダウンロード検証 → ポータブル ZIP 展開 / MSI 検証 (digest 欠落・ハッシュ / サイズ不一致・署名の欠落 / 信頼しない鍵 / 内容差し替え / 別バージョン向け署名 / 公開鍵なし・応答本文の宣言サイズ超過による途中打ち切り・API 404・回数制限 (403 / 429) 含む。アセットはリダイレクト経由で返す。`msiexec` は起動せず、インストール先も変更しない) |

### WebView の回帰検知

設定 / セレクター WebView の回帰検知は次の **4 層**で行う。

| 層 | 手段 | カバー範囲 |
| :--- | :--- | :--- |
| UI 純粋ロジック | `settings_*_logic` / `regex_preview_logic` / `selector_logic` (Node.js) | パッチマージ、再描画判定、件数クランプ、閉じる IPC (`apply`→`close`)、Escape / ショートカット差分更新、正規表現プレビュー (タイムアウト表示含む)、パネル HTML / クリック委譲、セレクター検索・選択・行組み立て |
| Rust ↔ JS の型 | `tray/settings/webview_contract_tests.rs` ユニット (Node.js と `pnpm install --frozen-lockfile` 済みの TypeScript) | Rust の実際の型から作った JSON (設定スナップショット・差分更新・適用結果・正規表現プレビュー・セレクターの `focusInput` / `refreshModes` / `refreshItems` スクリプト) を `window.*` の引数として `src/ui/ipc.ts` で型検査 (`tsc`)。設定ウィンドウの IPC メッセージ全種類が Rust で解釈でき、かつ TypeScript の型を満たすこと。Rust の enum バリアントと TypeScript の union の網羅 |
| Rust IPC / 組み立て | `flow/settings.rs` / `settings/window/` / `settings/ipc/` / `settings/geometry.rs` / `settings/apply/patch/selector_webview.rs` / `selector/{window,lazy,quick,clip,retention}.rs` / `app_control` / `favorites` / `paths` ユニット | `apply` パッチ適用と `config.toml` 往復、HTML/JS インライン展開、シェル DOM・タブ定義、`closeWindow` 公開、ウィンドウ幾何 JSON 往復、セレクターアセット埋め込み・保持方針 (`Keep` / `DisposeOnHide` / `DisposeAfterIdle`)、トレイ「設定」メニュー、お気に入り並び→`modes_to_json_list`、`open_config_file` 起動パスキャプチャ |
| Playwright E2E | `e2e/specs/*.spec.ts` (`pnpm run test:e2e`) | 実 WebView2 での描画・キー操作・`config.toml` への保存。ファイルごとの範囲は [WebView E2E](#webview-e2e-playwright) |

### 手動確認が残る範囲

設定 / セレクター / OCR ドラッグ / 画像プレビュー / お気に入り並びは、上記と [WebView E2E](#webview-e2e-playwright) の自動テストでカバーする。次は OS / 実機依存のため自動化していない。

| 項目 | 理由 |
| :--- | :--- |
| トレイアイコンの実クリックでメニューが開くこと | OS シェルのトレイ UI。メニュー ID → イベント経路はユニットで検証 |
| 既定エディタの実ウィンドウ表示 | `open_config_file` は起動引数をキャプチャテスト済み。実エディタ UI は環境依存 |
| グローバルホットキーの実キー押下 | 通常のテストはインメモリの登録先 (`FakeRegistrar`) を使い OS に登録しない。実際の OS 登録は `#[ignore]` 付きの `real_os_registration_matches_fake` が検証し、`release.ps1` が `--ignored` で実行する。合成イベントは `hotkey/tests`。他アプリとの競合は実機のみ |
| ウィンドウの前面表示・フォーカスの取得・表示位置 | E2E は[画面外にアクティブ化せず表示する](#実行中の-pc-への影響)。位置の計算はユニット済み |
| トースト通知の見た目 | 文言組み立てはユニット済み。OS トースト描画は環境依存 |
| 連続記録のフォアグラウンド貼り付け (`SendInput`) | 注入ロジックはユニット済み。アクティブウィンドウへの実貼り付けは実機のみ |
| アプリ更新の `msiexec` の実行・更新の画面・アプリの終了と再起動 | 確認〜検証〜展開は `clip-refiner-updater/tests/update.rs`、成否の判定とボタンの受け付けは `app/flow.rs`・`app/dialog.rs` のユニットテストで固定。実際のインストールと `TaskDialog` の描画は実機のみ |

## テスト用ヘルパー (`test_helpers`)

`clip_refiner::test_helpers` は feature `app` を前提とし、`cargo test` の実行時か `test-helpers` feature が有効なときだけ使える。debug ビルドでも feature が無ければ無効で、release と同じ経路を通る。リリースビルドで Clippy・テスト・ドキュメントテストを走らせる場合は `--features test-helpers` を付ける (`cargo test --release --all-targets --features test-helpers` も通る)。テスト専用の公開シンボル (`ipc::ClientError` など) も同じ条件に限定し、通常のリリースビルドでは未使用警告を出さない。

| モジュール | 所在 | 内容 |
| :--- | :--- | :--- |
| `clip_refiner::test_helpers` | `clip-refiner/src/test_helpers/` | アプリ層の統合テスト用 (`ClipboardHarness`, `TrayTestContext`, `SettingsTestContext` / `with_persistence`、oneshot IPC など) |
| `clip_refiner_updater::test_helpers` | `clip-refiner-updater/src/test_helpers.rs` | 更新フローの統合テスト用 (GitHub 互換のモックサーバ、ポータブル ZIP のフィクスチャなど) |
| `clip_refiner_core::test_helpers` | `clip-refiner-core/src/test_helpers/` | コア単体テスト用 (`InMemoryTextClipboard`, `with_temp_config_dir`) |

アプリ側の `test_helpers` は core のヘルパーを re-export する。設定ディレクトリを触るテストは `with_temp_config_dir` で一時ディレクトリへ切り替える。

### `ClipboardHarness`

監視ループ (`handle_clipboard_update`) とワーカーコマンド (`handle_command`) を、OS クリップボードなしで横断検証するハーネス。`InMemoryTextClipboard` と `AppState` (テスト用初期化) を束ね、本番と同じ処理関数を直接呼び出す。

ビルダー (`with_*`)・監視ループ経路 (`run_monitor_update` など)・ワーカーコマンド経路 (`process_mode` / `undo` など。メソッドは `ClipboardCommand` の各コマンドに対応する)・検証用アクセサの一覧と引数・戻り値は、`crates/clip-refiner/src/test_helpers/harness.rs` の rustdoc を参照する (`cargo doc --features test-helpers --open`)。ここには使い方の要点だけを置く。

- 戻り値 `bool` の監視メソッドは、加工が実行されたか (`handle_clipboard_update` と同じ) を返す
- 外部コピーの模倣は `replace_clipboard` / `reset_clipboard`、加工中の割り込みコピーは `with_external_copy_after_read` を使う

```rust
use clip_refiner::test_helpers::ClipboardHarness;
use clip_refiner_core::RefineMode;

let mut harness = ClipboardHarness::with_text("  hello  ")
    .with_mode(RefineMode::Trim);

assert!(harness.run_monitor_update(false));
assert_eq!(harness.clipboard_text(), "hello");

harness.undo();
assert_eq!(harness.clipboard_text(), "  hello  ");
```

新しい統合テストを追加するときは、`tests/flow/` の既存モジュールに近い経路かどうかでファイルを選び (新規ファイルは `tests/flow/main.rs` に `mod` を 1 行足す)、監視とワーカーの両方にまたがるケースは `ClipboardHarness` で往復検証する。トレイメニュー / メニューイベントは `TrayTestContext`、設定ウィンドウの IPC とパッチ適用は `SettingsTestContext` を使う。

### `TrayTestContext`

`AppState`・`TrayMenu`・スタブ `ClipboardWorkerHandle` を束ねたトレイ単体テスト用ヘルパー。メニューイベントやパッチ適用など、メニューとワーカーが揃う経路向け。コンストラクタの使い分けは `test_helpers/tray.rs` の rustdoc を参照する。

### `SettingsTestContext`

設定ウィンドウの `apply` IPC・適用待ちキューのマージ・`config.toml` へのパッチ反映を、WebView なしで検証するヘルパー。本番と同じ `apply_settings_patch_without_ui` を呼び出す。ディスク往復は `with_persistence` を使う。メソッドは `test_helpers/settings.rs` の rustdoc を参照する。

### ワンショット IPC (`flow/oneshot_ipc.rs`)

本番パイプ名と衝突しないテスト用パイプで `OneshotIpcServer` を起動し、クライアント往復を検証する。クリップボード I/O はスタブワーカー (`spawn_oneshot_stub_responder`) で差し替え、トランスポートとプロトコル境界に焦点を当てる。通信失敗は `ClientError` (`thiserror`) として返す (テストヘルパー経由で利用)。ヘルパー関数 (`start_oneshot_ipc_for_test` など) は `test_helpers/ipc.rs` の rustdoc を参照する。

## WebView E2E (Playwright)

対話 GUI セッションと WebView2 Runtime が必要 (ヘッドレス非対応)。`check.ps1` でデフォルト実行する。pre-push には含めない (push のたびに実行すると時間がかかるため)。`/check` の実行時とリリース前 (`release.ps1` が `check.ps1` を呼ぶ) には必ず通す。

```powershell
cargo build --all-targets --features test-helpers
pnpm run test:e2e
```

スキップ: `CLIP_REFINER_SKIP_E2E=1`。`check.ps1` は対話 GUI セッションが無い (`[Environment]::UserInteractive` が偽) 場合も自動でスキップする。`CLIP_REFINER_REQUIRE_E2E=1` で自動スキップを無効にできる (`release.ps1` が設定)

| ファイル | カバー範囲 |
| :--- | :--- |
| `settings.spec.ts` | タブの表示と矢印キー移動、監視周期の debounce 保存と外部変更の `config.toml` バナー、履歴クリアの確認ダイアログ、自動変換と連続記録の排他、お気に入り並べ替えの保存、登録クリップ編集ダイアログ (検証・保存失敗の表示・Esc・一覧変更で閉じる) と最小幅での操作ボタンの表示、情報タブのボタンとライセンス表示、閉じるボタン |
| `quick_selector.spec.ts` | 検索・矢印 / Enter・Escape、カテゴリ見出しの開閉と再表示時の復元、`Ctrl+Enter` による自動変換への切替 (連続記録中を含む)、お気に入り順と `Ctrl+Shift+↑/↓` 並べ替えの保存 |
| `clip_selector.spec.ts` | 空表示・検索・矢印 / Enter・Escape、`×` による行内の削除確認と Esc での取り消し、並べ替えボタン、テンプレートバッジ、画像のサムネイルとホバープレビュー、サムネイル反映時のスクロール位置と削除確認の維持 |

ハーネスは `ClipRefiner.exe --e2e-window settings|quick|clip` を一時設定ディレクトリ (`CLIP_REFINER_CONFIG_DIR`) で起動し、stdout の `E2E_READY` のあと Playwright が CDP 接続する。実行ファイルパスは `CLIP_REFINER_E2E_EXE` で上書きできる (未設定時は Cargo の target ディレクトリの `debug/ClipRefiner.exe`)。失敗したテストは `fixtures.ts` が手動で記録した Playwright トレースを `test-results/**/trace.zip` に残す (`pnpm exec playwright show-trace <trace.zip>`)。

ハーネスは終了時に、一時設定ディレクトリと `%TEMP%` の `ClipRefiner-WebView2-e2e-<ポート>` (全 `WebView` で共有する WebView2 のデータ) を削除する。強制終了で残った分は、次の実行の開始時 (`e2e/support/global_setup.ts`) に、作成から 10 分以上たったものだけ削除する。

### 実行中の PC への影響

実行中も PC を操作できるよう、`--e2e-window` で起動したアプリは OS の状態に触れない (`tray/e2e.rs`)。

| 対象 | E2E での動作 |
| :--- | :--- |
| ウィンドウ | 画面外にアクティブ化せず表示する。最前面にもせず、タスクバーにも出さない。キー・マウス操作は CDP で `WebView` に直接送り、フォーカスは Playwright がエミュレートする |
| クリップボード | プロセス内のクリップボード (`tray/worker/isolated_clipboard.rs`) を使い、OS のクリップボードは読み書きも監視もしない |
| グローバルホットキー | インメモリの登録先 (`FakeRegistrar`) を使い、OS に登録しない |
| トースト通知 | 表示しない |
| 自動起動の登録 | 起動時に古い登録を削除しない。設定ウィンドウでの切り替えは実際のレジストリに書き込むため、テストでは操作しない |

トレイアイコンだけは、テストごとに一時的に現れる。

テストごとに設定ディレクトリ・CDP ポート・WebView2 のデータも分けているため、`playwright.config.ts` の `workers` の数だけ並列に実行する。並列数は `pnpm run test:e2e --workers=1` のように変えられる。

## プロパティテスト (`proptest`)

`refine_modes.rs` は各モード 1 つの代表入力しか見ないため、境界ケース (空行・単独の CR・大きな数値・記号だけのセル・区切り文字と camelCase の混在など) は `property_transforms.rs` で任意入力から検出する。変換モードを追加・変更したら、次のどの性質が成り立つかを考えて該当する節へ追加する。

| 性質 | 例 |
| :--- | :--- |
| 件数・内容の保存 | 並べ替えは行数と行の集合を変えない。Markdown 表→Excel は行とセルを保つ。重複行削除・空行削除は残すべき行を残す |
| 往復 | JSON→YAML→JSON (128 bit 整数・浮動小数点・任意のキー)、半角⇄全角、TSV⇄Markdown 表、URL・エスケープ |
| 冪等性 (`f(f(x)) == f(x)`) | トリム・行操作・JSON 整形・全角半角・パス区切り・カンマ除去・ケース変換 |
| パニックしない | 任意の文字列と、生成した JSON / Markdown 表 / TSV / CSV で全モードが結果を返す |

性質が成り立たない入力を意図して除く場合 (camelCase で境界が消える 1 文字の単語など) は、生成器のコメントに理由を書く。ケース数は `PROPTEST_CASES` で増やせる (既定 256)。失敗した入力は `tests/*.proptest-regressions` に保存され、次回以降も先に再実行される。

```powershell
cargo test -p clip-refiner-core --test property_transforms
$env:PROPTEST_CASES = '5000'; cargo test -p clip-refiner-core --test property_transforms
```

## ファジング (`cargo-fuzz`)

CSV・Markdown 表・JSON・YAML・HTML のパーサ系変換は `fuzz/` の cargo-fuzz (libFuzzer) ターゲットで検証する。nightly が必要なためルートのワークスペースには含めず、`check.ps1` にも組み込まない。変換やパーサ依存を変えたときや、リリース前などにローカルで不定期に実行する。

前提:

```powershell
rustup toolchain install nightly --profile minimal
cargo +nightly install cargo-fuzz --locked
```

Visual Studio の「C++ によるデスクトップ開発」(AddressSanitizer を含む) も必要。Windows の cargo-fuzz は ASan を有効にしてビルドし、実行時に `clang_rt.asan_dynamic-x86_64.dll` を読み込む。`fuzz.ps1` が `vswhere` で MSVC のフォルダを探して `PATH` へ追加する。

```powershell
# 全ターゲットを 60 秒ずつ実行
./scripts/windows/fuzz.ps1

# ターゲットと時間を指定
./scripts/windows/fuzz.ps1 -Target line_sort -Seconds 600

# 失敗した入力を再実行
./scripts/windows/fuzz.ps1 -Target line_sort -Reproduce fuzz/artifacts/line_sort/crash-0123456789abcdef
```

| ターゲット | 検証内容 |
| :--- | :--- |
| `all_modes` | 全モードがパニックしない (正規表現は既定と置換設定ありの 2 通り) |
| `line_sort` | 並べ替えがパニックせず、行数と行の集合を変えない (CSV レコード単位の経路を含む) |
| `markdown_table` | Markdown 表⇄Excel がパニックしない (互いの出力を入力にした経路を含む) |
| `json` | JSON 整形が値を変えない。JSON→YAML の結果を YAML→JSON で読み戻せる |
| `yaml` | YAML→JSON がパニックせず、出力が JSON として解釈できる |
| `html` | HTML⇄Markdown がパニックしない (深い入れ子によるスタックあふれを含む) |

生成した入力は `fuzz/corpus/<ターゲット>/` に蓄積し、次回の実行で再利用する。失敗した入力は `fuzz/artifacts/<ターゲット>/` に保存する (どちらも Git 管理外)。Windows ではパニック時の `abort` を libFuzzer が捕捉できないため、`fuzz/src/lib.rs` のパニックフックが実行中の入力を `crash-<ハッシュ>` として保存する。見つかった不具合は、修正と同じ変更で `property_transforms.rs` かモジュール内ユニットテストに回帰ケースとして追加する。

## 性能計測

変換の処理時間は criterion のベンチマークで、WebView の表示時間はアプリの debug ログで測る。どちらも計測値がマシン負荷でぶれるため `check.ps1` には含めず、変更前後を同じ環境で比べる。

### ベンチマーク (`criterion`)

fuzz とは別の観点で、巨大入力での処理時間の悪化を検知する。`crates/clip-refiner-core/benches/transforms.rs` が、パーサ入力上限 (1 MiB) の手前までの入力で次のモードを計測する。

| 計測対象 | モード |
| :--- | :--- |
| JSON・YAML | JSON 整形 (順序保持の有無) / JSON→YAML / YAML→JSON |
| Markdown・HTML・表 | Markdown→HTML / Markdown 表→Excel / HTML→Markdown |
| 行・文字列 | 昇順ソート / URL エンコード / 半角→全角 |
| 正規表現 | 置換 (マッチタイムアウト付きの実行パス) |

入力サイズは 64 KiB と 960 KiB の 2 通り。サイズ比に対して処理時間が線形から外れていないか (入力 15 倍で 15 倍前後か) を見る。計測前に各入力が実際に加工されること (上限超過や変換失敗で素通りしていないこと) を検証するため、入力生成や上限を変えて素通りすると失敗する。この検証は `cargo test --all-targets` でも各ベンチを 1 回ずつ実行して行うため、`check.ps1` でベンチのコードが壊れていないことは確認できる。計測はローカルで不定期に行い、変換やパーサ依存を変えたとき、リリース前などに、変更前の基準と比較する。

```powershell
# 変更前のコミットで基準を保存する
./scripts/windows/bench.ps1 -Save before

# 変更後に基準と比較する (悪化したベンチを一覧する。終了コードには反映しない)
./scripts/windows/bench.ps1 -Compare before

# ベンチ名の一部で絞る
./scripts/windows/bench.ps1 -Filter json_format
```

基準は `target/criterion/` に保存する (Git 管理外)。ぶれの範囲に収まる差は「有意な変化なし」と表示される。悪化を示した場合は再計測して再現を確かめる。HTML レポートは `target/criterion/report/index.html` に出力する。モードを追加・変更して性能が気になる場合は、`transforms.rs` の `bench_transforms` にケースを足す。

### WebView の表示時間

各 `WebView` (クイックセレクター・登録クリップセレクター・設定ウィンドウ) は、表示時のデータ反映を描画し終えた時点で `__shown` を IPC で送る (`ui/shared/shown_ipc.ts`)。アプリは表示要求からの経過時間を debug ログに出す (`tray/selector/show_timing.rs`)。初回 (`cold`) は `WebView` の構築開始から、2 回目以降 (`warm`) は表示要求からの時間になる。E2E の `E2E_READY` も同じ時点で出す。

```powershell
# debug ログを有効にして起動し、各画面を数回ずつ開く
$env:RUST_LOG = 'clip_refiner=debug'; & target/release/ClipRefiner.exe

# ログから表示時間を抜き出す (例: "WebView 表示時間: ClipRefiner Quick Selector cold 812 ms")
Select-String -Path "$env:APPDATA/ClipRefiner/logs/clip-refiner.log.*" -Pattern 'WebView 表示時間'
```

ポータブル版のログは `<実行ファイルのフォルダ>/data/logs/` にある。表示まわりを変えたときは、変更前後でそれぞれ初回と 2 回目以降を比べる。

## 静的検査と監査

`check.ps1` が実行する静的検査 (TypeScript・Markdown) と依存関係の監査 (npm・Rust) の設定と運用をまとめる。

### TypeScript リンター (ESLint / Prettier)

UI (`crates/clip-refiner/src/ui/`)・UI ロジックテスト (`crates/clip-refiner/tests/ui/`)・scripts (`scripts/`)・E2E (`e2e/`) の TypeScript は ESLint と Prettier で検証し、`tsc` で型チェックし、未使用の `export` と循環 import は knip で検出する。`check.ps1` / `format.ps1` は `scripts/common/pnpm.ps1` 経由で実行する。

| ツール | 役割 |
| :--- | :--- |
| [ESLint](https://eslint.org/) | ESLint と `typescript-eslint` の推奨ルール + `eslint-plugin-no-unsanitized` (`innerHTML` 等の XSS リスク検出)。E2E は `typescript-eslint` の型情報つき推奨ルールも有効。設定ファイルが TypeScript のため、読み込みに `jiti` を使う。E2E・UI・Node ロジックテストは型情報を使う `no-floating-promises` / `no-misused-promises` も有効 (トップレベルの `test()` は除外し、`t.test()` の await 漏れは `no-restricted-syntax` で検出)。設定 / セレクター UI と Node ロジックテストは ESM (`import`/`export`)。ルート `package.json` は `"type": "module"` |
| [Prettier](https://prettier.io/) | TypeScript / CSS / HTML の整形 (タブ幅 4、シングルクォート)。対象はリポジトリ全体で、除外は `.prettierignore` で管理する |
| [TypeScript](https://www.typescriptlang.org/) (`tsc -b`) | 全プロジェクトを `strict` で検証する。UI ロジックテストと scripts の `.ts` は Node.js が型を取り除いて直接実行するため、`erasableSyntaxOnly` で除去できない構文を禁止する。Rust と受け渡す JSON の形は `src/ui/ipc.ts` に宣言し、Rust の型とのずれは `cargo test` (`tray/settings/webview_contract_tests.rs`) が検出する。共通設定は `tsconfig.base.json` で、`noUncheckedIndexedAccess` により配列の添字アクセスは `T \| undefined` として扱い、`exactOptionalPropertyTypes` により省略可能なプロパティへ `undefined` を代入できない。`noUnusedLocals` / `noUnusedParameters` / `noImplicitOverride` / `noUncheckedSideEffectImports` も有効にしている。ルートの `tsconfig.json` が 4 プロジェクト (UI・UI ロジックテスト・scripts・E2E) を project references で束ね、`tsc -b` は変更のあったプロジェクトだけを再検査する (ビルド情報は `node_modules/.cache/tsc/`。宣言ファイルのみ出力しソースの隣には出さない) |
| [knip](https://knip.dev/) | 未使用の `export` (型を含む) と循環 import を検出する (`knip.json`。エントリは UI の 3 つのバンドル入口・Node ロジックテスト・scripts・E2E)。モジュール内でしか使わない関数や型に `export` を付けたままにしない |
| [esbuild](https://esbuild.github.io/) | 設定 UI とセレクターの ESM を IIFE バンドル (`*.bundle.js`) にまとめる |

初回または `package.json` 更新後:

```powershell
pnpm install --frozen-lockfile
```

個別実行:

```powershell
pnpm run build:ui           # 設定 / セレクター UI バンドル再生成
pnpm run build:ui:check     # 設定 / セレクター UI バンドルが最新か検証 (書き込みなし)
pnpm run lint               # ESLint
pnpm run lint:fix           # ESLint (自動修正)
pnpm run format:check       # Prettier 整形チェック
pnpm run format             # Prettier 整形適用
pnpm run typecheck          # TypeScript 型チェック (UI・UI ロジックテスト・scripts・E2E。`tsc -b` で差分のみ再検査)
pnpm run knip               # 未使用の export・循環 import の検出
pnpm run audit:deps         # npm 依存の脆弱性監査 (pnpm audit --audit-level high)
pnpm run test:ui            # UI ロジックテストだけを Node で実行 (node:test)
pnpm run test:ui:coverage   # 同上 + UI のカバレッジ計測とファイルごとの下限の強制
```

設定ファイル: [`package.json`](../../package.json), [`eslint.config.ts`](../../eslint.config.ts), [`.prettierrc.json`](../../.prettierrc.json), [`tsconfig.base.json`](../../tsconfig.base.json)

### Markdown リンター (markdownlint)

リポジトリ内の Markdown (`docs/`・README・CHANGELOG・`.claude/` など) は [markdownlint-cli2](https://github.com/DavidAnson/markdownlint-cli2) で検証する。文体などの規約は [.claude/rules/docs.md](../../.claude/rules/docs.md) に置き、機械的に判定できる書式だけをここで検出する。

- 標準ルールを有効にし、日本語の文に合わない行の長さ (MD013) や、README・mdBook で使う HTML (MD033) など一部を外す。外したルールと理由は [`.markdownlint-cli2.jsonc`](../../.markdownlint-cli2.jsonc) にコメントで書く
- 表はセルを空白で埋めない (MD060 `compact`)。区切り行が `| :--- | :--- |` の形かは、カスタムルール `scripts/common/markdownlint-table-delimiter.ts` が検証する
- Prettier は表の列を空白でそろえ、区切り行も列幅まで伸ばして規約と合わないため、Markdown には使わない
- 意図して規約から外れる箇所 (前後の空白を見せるコードなど) は、`<!-- markdownlint-disable MD038 -->` / `<!-- markdownlint-enable MD038 -->` で範囲を囲み、直前のコメントに理由を書く

```powershell
pnpm run lint:md            # markdownlint
pnpm run lint:md:fix        # markdownlint (自動修正。format.ps1 も実行する)
```

自動修正は表の空白などを機械的に直す。コード内の空白のように意味のある違反も書き換えることがあるため、修正後は差分を確認する。

### 依存パッケージの脆弱性監査 (`pnpm audit`)

`check.ps1` は `pnpm run audit:deps` (`pnpm audit --audit-level high`) を含み、high 以上の脆弱性があると失敗する。npm パッケージは開発・ビルド用で本番バイナリには同梱しないため、low / moderate は失敗にしない (現状の low は `markdownlint-cli2` 経由の `katex`)。`pnpm audit --fix` は `markdownlint-cli2` を旧版へ戻すため使わず、上流の更新を待つか `package.json` の版を見直す。

### サプライチェーン監査 (`cargo-deny`)

[`deny.toml`](../../deny.toml) で依存関係の脆弱性・ライセンス・取得元を検証する。`check.ps1` は `cargo deny check` を含む。

| チェック | 内容 |
| :--- | :--- |
| **advisories** | RustSec 公表の脆弱性・yanked crate。`unmaintained` はワークスペース直接依存のみ失敗 |
| **licenses** | 商用利用可能なパーミッシブライセンス (MIT / Apache-2.0 / BSD 等) のみ許可。GPL / LGPL / MPL 等のコピーレフトは拒否 |
| **bans** | 同一 crate の多重バージョンなど。上流の版が揃うまで解消できないものだけ `skip` に理由付きで置く |
| **sources** | crates.io 以外のレジストリ / git 依存の拒否 |

`graph.all-features` と Windows ターゲット (`x86_64-pc-windows-msvc`) を対象に、feature `app` 有効時の依存グラフを検査する。配布物に入らない dev-dependencies は `exclude-dev` で対象外にする。`skip` した版が解消されると `unmatched-skip` の警告が出るので、その項目を削除する。

## カバレッジ

Rust は `cargo-llvm-cov`、UI の TypeScript は Node.js のカバレッジで計測する。Rust は合計、UI はファイルごとに下限を持つ。

### Rust カバレッジ (`cargo-llvm-cov`)

ローカルで本番コードのテスト厚みを確認する。CI には組み込まず、`check.ps1 -Coverage` か `coverage.ps1` で実行する。

前提:

```powershell
rustup component add llvm-tools-preview
cargo install cargo-llvm-cov --locked
```

```powershell
# 端末にファイル別の行 / 領域カバレッジ要約を出す
./scripts/windows/coverage.ps1

# HTML レポートを target/llvm-cov/html/ に出力
./scripts/windows/coverage.ps1 -Html

# HTML を生成して既定ブラウザで開く
./scripts/windows/coverage.ps1 -Open
```

挙動の要点:

- `cargo test --all-targets --features test-helpers` 相当を LLVM 計測付きで実行する
- 集計から `tests/`・`test_helpers/`・`*_tests.rs` / `tests.rs` を除外し、本番ソースの厚みを見やすくする
- doctests は `cargo-llvm-cov` では不安定なためカバレッジ対象外とし、スクリプト末尾で通常の `cargo test --doc` を別実行する
- UI ロジックテストは `CLIP_REFINER_REQUIRE_NODE=1` で必須化する (`test.ps1` と同様)
- HTML 出力先は `target/llvm-cov/html/index.html` (出力先を変更している場合はその配下。Git 管理外)

薄いモジュールを探すときは、要約の低いファイルから HTML の行ハイライトへ進むとよい。

合計が下限 (行 80% / 関数 82% / 領域 80%) を下回ると失敗する (`--fail-under-lines` / `--fail-under-functions` / `--fail-under-regions`)。CI が無いため、テストの逆行にローカルで気付く仕組みとして、実測より約 5 ポイント緩く置いている。`cargo-llvm-cov` はファイルごとの下限を持たないため、判定は合計だけである。値は `scripts/common/cargo.ps1` の `$script:CoverageFailUnder*` で、実測が上がったら引き上げる。

### UI カバレッジ

`pnpm run test:ui:coverage` (`scripts/common/check-ui-coverage.ts`) は、`src/ui/` の `.ts` ごとにカバレッジの下限 (行 90% / 分岐 80% / 関数 90%) を強制する。全体の平均では判定しないため、一部のファイルだけ低い状態も失敗になる。次の場合も失敗する。

- どのテストからも import されない `.ts` がある。DOM や WebView の IPC を扱い E2E で検証するファイルと型宣言だけのファイルは、スクリプトの `unmeasuredFiles` に挙げて除外する。DOM に依存しないロジックは除外せず、`tests/ui/` にテストを書く
- `unmeasuredFiles` に挙げたファイルが存在しない、またはテストから import されている (一覧から外す)

## Git フック

コミット・プッシュ時に品質チェックを自動実行する Git フックをリポジトリ同梱している。クローン後に一度だけ有効化する:

```powershell
./scripts/windows/install-hooks.ps1
```

| フック | 実行内容 | 所要時間の目安 |
| :--- | :--- | :--- |
| `pre-commit` | `cargo fmt --check` + `pnpm run format:check` (`check-pre-commit.ps1`) | 数秒 |
| `pre-push` | `check.ps1 -SkipE2E` ([品質チェック](#品質チェック) の 10 以外) | 数分 |

無効化:

```powershell
./scripts/windows/uninstall-hooks.ps1
```

一時的なスキップ:

| 方法 | 用途 |
| :--- | :--- |
| `git commit --no-verify` | pre-commit のみスキップ |
| `git push --no-verify` | pre-push のみスキップ |
| `CLIP_REFINER_SKIP_HOOK=1` | 両フックをスキップ |

`core.hooksPath` はローカル Git 設定 (`git config core.hooksPath`) に保存される。フック本体は `scripts/git/hooks/` に置き、バージョン管理する。

手動でフックを試す場合:

```powershell
git hook run pre-commit
git hook run pre-push
```
