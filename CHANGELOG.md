# 変更履歴

[Keep a Changelog](https://keepachangelog.com/ja/1.1.0/) の形式で、バージョン番号は [Semantic Versioning](https://semver.org/lang/ja/) に準拠する。書き方は [開発規約の CHANGELOG の書き方](docs/dev/contributing.md#changelog-の書き方) に従う。

## Unreleased

### Added

- 変換モード「プレーンテキストへ変換」(`to-plain-text`) を追加。クリップボードの書式 (HTML 形式・RTF) を取り除き、テキストだけにする

### Fixed

- 応答を受け取らないクライアントが原因で、ワンショット IPC が以後の要求を受け付けなくなる不具合を修正
- 登録クリップを全件削除したとき、ファイルを削除できなくても保存成功として扱われ、再起動後にクリップが復活する不具合を修正
  - 削除に失敗した場合は保存エラーになり、設定の保存も行わない
- 初回起動時に登録クリップの暗号化鍵が競合して作られ、次回起動後に登録クリップを復号できなくなる場合がある不具合を修正

## 1.0.0 - 2026-11-29

### Added

- 初回リリース
