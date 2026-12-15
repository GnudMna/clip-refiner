//! セッション限定の暗号化クリップボード履歴をメモリ上で保持する
//!
//! 起動時に生成した鍵で履歴を暗号化し、プロセス終了時に鍵とデータを破棄する

use anyhow::Result;
use thiserror::Error;

use crate::security::{
    CIPHER_KEY_LEN, ContentFingerprint, SecretString, decrypt_bytes, encrypt_bytes,
    generate_cipher_key, zeroize_cipher_key,
};
use crate::tray::menu::format_menu_snippet;

// ======================================================================
// エラー
// ======================================================================
/// 暗号化履歴エントリの復号失敗
#[derive(Debug, Error)]
enum HistoryDecryptError {
    /// AEAD 復号失敗
    #[error("履歴の復号に失敗: {0}")]
    Decrypt(String),
    /// 復号結果が UTF-8 でない
    #[error("履歴の UTF-8 変換に失敗: {0}")]
    Utf8(String),
}

// ======================================================================
// 暗号化エントリ
// ======================================================================
/// メモリ上に保持する暗号化済み履歴エントリ
struct EncryptedEntry {
    /// 重複判定用のコンテンツ指紋 (平文は保持しない)
    fingerprint: ContentFingerprint,
    /// `encrypt_bytes` 形式の暗号文 (`nonce || ciphertext`)
    ciphertext: Vec<u8>,
    /// メニュー表示用スニペット (`format_menu_snippet`) の暗号文
    ///
    /// メニューの再構築で本文全体を復号・走査しないよう、追加時に 1 回だけ作る
    snippet_ciphertext: Vec<u8>,
}

// ======================================================================
// 履歴ストア
// ======================================================================
/// セッション限定の暗号化クリップボード履歴ストア
///
/// 起動時に生成した鍵でメモリ内の履歴を暗号化して保持する
/// プロセス終了とともに鍵・履歴は破棄される (ディスクへは書き込まない)
pub struct EncryptedHistoryStore {
    key: [u8; CIPHER_KEY_LEN],
    entries: Vec<EncryptedEntry>,
}

// ======================================================================
// 初期化
// ======================================================================
impl EncryptedHistoryStore {
    /// ランダム鍵で空のストアを生成する
    ///
    /// # Returns
    /// * `Result<Self>` - 空の暗号化履歴ストア。鍵生成に失敗した場合は `Err`
    pub fn new() -> Result<Self> {
        Ok(Self {
            key: generate_cipher_key()?,
            entries: Vec::new(),
        })
    }
}

// ======================================================================
// 履歴の読み取り
// ======================================================================
impl EncryptedHistoryStore {
    /// 保持している履歴件数を返す
    ///
    /// # Arguments
    /// * `self` - この `EncryptedHistoryStore`
    ///
    /// # Returns
    /// * `usize` - 保持している履歴件数
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// 指定インデックスの履歴を復号して返す
    ///
    /// # Arguments
    /// * `index` - ストア内のインデックス (`add` で積んだ履歴では 0 が最新、`enqueue` で積んだキューでは 0 が最も古い)
    ///
    /// # Returns
    /// * `Option<SecretString>` - 復号成功時は `Some(本文)`、範囲外や復号失敗時は `None`
    pub fn entry_at(&self, index: usize) -> Option<SecretString> {
        let entry = self.entries.get(index)?;
        self.decrypt_entry(entry)
            .inspect_err(|e| {
                crate::log_error!("{e}");
            })
            .ok()
    }

    /// 指定インデックスのメニュー表示用スニペットを復号して返す
    ///
    /// 本文全体ではなく、追加時に作った短いスニペットだけを復号する
    ///
    /// # Arguments
    /// * `index` - ストア内のインデックス (`entry_at` と同じ並び)
    ///
    /// # Returns
    /// * `Option<SecretString>` - 復号成功時は `Some(スニペット)`、範囲外や復号失敗時は `None`
    pub fn snippet_at(&self, index: usize) -> Option<SecretString> {
        let entry = self.entries.get(index)?;
        self.decrypt(&entry.snippet_ciphertext)
            .inspect_err(|e| {
                crate::log_error!("{e}");
            })
            .ok()
    }
}

// ======================================================================
// 履歴の書き込み
// ======================================================================
impl EncryptedHistoryStore {
    /// 履歴を追加する
    ///
    /// 空白のみの文字列は無視し、同一内容 (指紋一致) は先頭へ移動する
    ///
    /// # Arguments
    /// * `text` - 追加する履歴テキスト
    /// * `limit` - 履歴の最大保持数
    pub fn add(&mut self, text: &str, limit: usize) {
        if text.trim().is_empty() {
            return;
        }

        // 暗号化に失敗した場合に既存エントリを失わないよう、重複の削除は暗号化後に行う
        let Some(entry) = self.seal(text) else {
            return;
        };

        if let Some(pos) = self
            .entries
            .iter()
            .position(|existing| existing.fingerprint == entry.fingerprint)
        {
            self.entries.remove(pos);
        }

        self.entries.insert(0, entry);

        if self.entries.len() > limit {
            self.entries.truncate(limit);
        }
    }

    /// FIFO キューへ末尾に積む (重複許可)
    ///
    /// インデックス 0 が先頭 (最も古いエントリ)
    ///
    /// # Arguments
    /// * `text` - 追加するテキスト
    /// * `limit` - 最大保持数
    pub fn enqueue(&mut self, text: &str, limit: usize) {
        if text.trim().is_empty() {
            return;
        }

        let Some(entry) = self.seal(text) else {
            return;
        };

        self.entries.push(entry);

        if self.entries.len() > limit {
            let overflow = self.entries.len() - limit;
            self.entries.drain(0..overflow);
        }
    }

    /// キュー先頭を取り出して返す
    ///
    /// # Arguments
    /// * `self` - この `EncryptedHistoryStore`
    ///
    /// # Returns
    /// * `Option<SecretString>` - 先頭エントリ。空の場合や復号失敗時は `None`
    ///   (復号失敗時はエントリを残す)
    pub fn discharge_front(&mut self) -> Option<SecretString> {
        self.discharge_at(0)
    }

    /// 指定インデックスのエントリを取り出す
    ///
    /// # Arguments
    /// * `index` - キュー内インデックス (0 が先頭)
    ///
    /// # Returns
    /// * `Option<SecretString>` - 排出した本文。範囲外や復号失敗時は `None`
    ///   (復号失敗時はエントリを残す)
    pub fn discharge_at(&mut self, index: usize) -> Option<SecretString> {
        let entry = self.entries.get(index)?;
        let text = self
            .decrypt_entry(entry)
            .inspect_err(|e| {
                crate::log_error!("{e}");
            })
            .ok()?;
        // 復号に成功してから削除する
        self.entries.remove(index);
        Some(text)
    }

    /// 取り出したエントリを元のインデックスへ戻す
    ///
    /// 範囲外のインデックスは末尾に積む。上限を超えた場合は最も古い先頭側から捨てる
    ///
    /// # Arguments
    /// * `index` - 戻す位置 (0 が先頭)
    /// * `text` - 戻すテキスト
    /// * `limit` - 最大保持数
    pub fn restore_at(&mut self, index: usize, text: &str, limit: usize) {
        if text.trim().is_empty() {
            return;
        }

        let Some(entry) = self.seal(text) else {
            return;
        };

        let index = index.min(self.entries.len());
        self.entries.insert(index, entry);

        if self.entries.len() > limit {
            let overflow = self.entries.len() - limit;
            self.entries.drain(0..overflow);
        }
    }

    /// キュー末尾 (最後に記録した項目) を取り除く
    ///
    /// # Arguments
    /// * `self` - この `EncryptedHistoryStore`
    ///
    /// # Returns
    /// * `Option<SecretString>` - 末尾エントリ。空の場合や復号失敗時は `None`
    ///   (復号失敗時はエントリを残す)
    pub fn pop_back(&mut self) -> Option<SecretString> {
        let index = self.entries.len().checked_sub(1)?;
        self.discharge_at(index)
    }

    /// 履歴をすべて削除する
    ///
    /// # Arguments
    /// * `self` - この `EncryptedHistoryStore`
    pub fn clear(&mut self) {
        self.entries.clear();
    }
}

// ======================================================================
// 暗号化ヘルパー
// ======================================================================
impl EncryptedHistoryStore {
    /// 平文を暗号化する
    ///
    /// # Arguments
    /// * `text` - 暗号化対象のテキスト
    ///
    /// # Returns
    /// * `Option<Vec<u8>>` - 成功時は `encrypt_bytes` 形式の暗号文、失敗時は `None`
    fn encrypt(&self, text: &str) -> Option<Vec<u8>> {
        encrypt_bytes(&self.key, text.as_bytes())
            .inspect_err(|e| {
                crate::log_error!("履歴の暗号化に失敗: {e:#}");
            })
            .ok()
    }

    /// 平文から指紋・本文・メニュー表示用スニペットを持つ暗号化エントリを作る
    ///
    /// # Arguments
    /// * `text` - 暗号化対象のテキスト
    ///
    /// # Returns
    /// * `Option<EncryptedEntry>` - 成功時はエントリ、暗号化に失敗した場合は `None`
    fn seal(&self, text: &str) -> Option<EncryptedEntry> {
        let ciphertext = self.encrypt(text)?;
        let snippet_ciphertext = self.encrypt(&format_menu_snippet(text))?;
        Some(EncryptedEntry {
            fingerprint: ContentFingerprint::from_text(text),
            ciphertext,
            snippet_ciphertext,
        })
    }

    /// 暗号化エントリを復号する
    ///
    /// # Arguments
    /// * `entry` - 復号対象の暗号化エントリ
    ///
    /// # Returns
    /// * `Result<SecretString, HistoryDecryptError>` - 成功時は復号済みテキスト
    fn decrypt_entry(&self, entry: &EncryptedEntry) -> Result<SecretString, HistoryDecryptError> {
        self.decrypt(&entry.ciphertext)
    }

    /// `encrypt_bytes` 形式の暗号文を復号する
    ///
    /// # Arguments
    /// * `ciphertext` - 復号対象の暗号文
    ///
    /// # Returns
    /// * `Result<SecretString, HistoryDecryptError>` - 成功時は復号済みテキスト
    fn decrypt(&self, ciphertext: &[u8]) -> Result<SecretString, HistoryDecryptError> {
        let plaintext = decrypt_bytes(&self.key, ciphertext)
            .map_err(|e| HistoryDecryptError::Decrypt(format!("{e:#}")))?;
        plaintext_to_secret(plaintext)
    }
}

// ======================================================================
// プライベート関数
// ======================================================================
/// 復号した bytes を UTF-8 として `SecretString` に変換する
///
/// 失敗時のエラーに平文を含めない (`FromUtf8Error` の Debug は元の bytes を含むため、
/// `utf8_error()` だけを出す)
///
/// # Arguments
/// * `plaintext` - 復号済みの bytes
///
/// # Returns
/// * `Result<SecretString, HistoryDecryptError>` - 成功時は復号済みテキスト
fn plaintext_to_secret(plaintext: Vec<u8>) -> Result<SecretString, HistoryDecryptError> {
    String::from_utf8(plaintext)
        .map(SecretString::from)
        .map_err(|e| HistoryDecryptError::Utf8(format!("{:?}", e.utf8_error())))
}

// ======================================================================
// リソース解放
// ======================================================================
impl Drop for EncryptedHistoryStore {
    fn drop(&mut self) {
        zeroize_cipher_key(&mut self.key);
        self.entries.clear();
    }
}

// ======================================================================
// テスト
// ======================================================================
#[cfg(test)]
mod tests {
    use super::*;

    /// 暗号化ストアに平文バイト列がそのまま残らないようにすること
    #[test]
    fn test_encrypted_entries_do_not_contain_plaintext() {
        let mut store = EncryptedHistoryStore::new().expect("テスト用履歴ストアの生成に失敗");
        let secret = "super-secret-password-12345";
        store.add(secret, 10);

        assert_eq!(store.entries.len(), 1);
        assert_ne!(store.entries[0].ciphertext.as_slice(), secret.as_bytes());
        assert_ne!(
            store.entries[0].snippet_ciphertext.as_slice(),
            secret.as_bytes()
        );
        assert_eq!(store.entry_at(0).as_ref().map(|s| s.as_str()), Some(secret));
    }

    /// 追加時に作ったメニュー表示用スニペットを本文と同じ並びで返すこと
    #[test]
    fn snippet_at_returns_menu_snippet_in_entry_order() {
        let mut store = EncryptedHistoryStore::new().expect("テスト用履歴ストアの生成に失敗");
        let long = "あ".repeat(100);
        store.add(&long, 10);
        store.add("password=hunter2", 10);
        store.add("short", 10);
        // 重複は先頭へ移動し、スニペットも一緒に移る
        store.add(&long, 10);

        let snippets: Vec<String> = (0..store.len())
            .filter_map(|i| store.snippet_at(i).map(|s| s.to_string()))
            .collect();
        assert_eq!(
            snippets,
            vec![
                format_menu_snippet(&long),
                "short".to_string(),
                format_menu_snippet("password=hunter2"),
            ]
        );
        assert!(store.snippet_at(3).is_none());
    }

    /// 復号に失敗したエントリは取り出しても削除されないこと
    ///
    /// 後続の正常なエントリには影響しない
    #[test]
    fn test_discharge_keeps_entry_when_decrypt_fails() {
        let mut store = EncryptedHistoryStore::new().expect("テスト用履歴ストアの生成に失敗");
        store.enqueue("broken", 10);
        store.enqueue("healthy", 10);

        // 先頭の暗号文を破損させる
        for byte in &mut store.entries[0].ciphertext {
            *byte ^= 0xff;
        }

        // 先頭・指定位置のどちらも None を返し、エントリ数は変わらない
        assert!(store.discharge_front().is_none());
        assert!(store.discharge_at(0).is_none());
        assert_eq!(store.len(), 2);

        // 正常なエントリは取り出せ、そのときだけ削除される
        assert_eq!(
            store.discharge_at(1).as_ref().map(|s| s.as_str()),
            Some("healthy")
        );
        assert_eq!(store.len(), 1);
    }

    /// 追加・復号・重複移動・上限が正しく動作すること
    #[test]
    fn test_add_dedup_limit_and_decrypt() {
        let mut store = EncryptedHistoryStore::new().expect("テスト用履歴ストアの生成に失敗");

        // 空白は無視
        store.add("   ", 10);
        assert_eq!(store.len(), 0);

        // 重複するエントリは先頭に移動する
        store.add("first", 10);
        store.add("second", 10);
        store.add("first", 10);

        assert_eq!(
            store.entry_at(0).as_ref().map(|s| s.as_str()),
            Some("first")
        );
        assert_eq!(
            store.entry_at(1).as_ref().map(|s| s.as_str()),
            Some("second")
        );

        // 上限を超えた分は切り捨てられる
        for i in 0..7 {
            store.add(&format!("item-{i}"), 5);
        }
        assert_eq!(store.len(), 5);
        assert_eq!(
            store.entry_at(0).as_ref().map(|s| s.as_str()),
            Some("item-6")
        );

        assert_eq!(
            store.entry_at(0).as_ref().map(|s| s.as_str()),
            Some("item-6")
        );
        assert_eq!(store.entry_at(99), None);

        // clear で履歴が空になること
        store.clear();
        assert_eq!(store.len(), 0);
    }

    /// FIFO キューで積み・排出が正しく動作すること
    #[test]
    fn test_enqueue_discharge_fifo_queue() {
        let mut store = EncryptedHistoryStore::new().expect("テスト用履歴ストアの生成に失敗");

        store.enqueue("first", 10);
        store.enqueue("second", 10);
        store.enqueue("first", 10);

        assert_eq!(store.len(), 3);
        assert_eq!(
            store.entry_at(0).as_ref().map(|s| s.as_str()),
            Some("first")
        );
        assert_eq!(
            store.entry_at(1).as_ref().map(|s| s.as_str()),
            Some("second")
        );
        assert_eq!(
            store.entry_at(2).as_ref().map(|s| s.as_str()),
            Some("first")
        );

        assert_eq!(
            store.discharge_at(1).as_ref().map(|s| s.as_str()),
            Some("second")
        );
        assert_eq!(store.len(), 2);
        assert_eq!(
            store.entry_at(0).as_ref().map(|s| s.as_str()),
            Some("first")
        );
        assert_eq!(
            store.entry_at(1).as_ref().map(|s| s.as_str()),
            Some("first")
        );

        assert_eq!(
            store.discharge_front().as_ref().map(|s| s.as_str()),
            Some("first")
        );
        assert_eq!(
            store.discharge_front().as_ref().map(|s| s.as_str()),
            Some("first")
        );
        assert!(store.discharge_front().is_none());

        store.enqueue("only", 10);
        assert_eq!(
            store.discharge_at(0).as_ref().map(|s| s.as_str()),
            Some("only")
        );
    }

    /// FIFO キュー末尾の取り消しが正しく動作すること
    #[test]
    fn test_enqueue_pop_back_undo_last() {
        let mut store = EncryptedHistoryStore::new().expect("テスト用履歴ストアの生成に失敗");

        assert!(store.pop_back().is_none());

        store.enqueue("first", 10);
        store.enqueue("second", 10);
        store.enqueue("third", 10);

        assert_eq!(store.pop_back().as_ref().map(|s| s.as_str()), Some("third"));
        assert_eq!(store.len(), 2);
        assert_eq!(
            store.entry_at(0).as_ref().map(|s| s.as_str()),
            Some("first")
        );
        assert_eq!(
            store.entry_at(1).as_ref().map(|s| s.as_str()),
            Some("second")
        );
    }

    /// 復号に失敗した場合は末尾エントリを残すこと
    #[test]
    fn pop_back_keeps_entry_on_decrypt_failure() {
        let mut store = EncryptedHistoryStore::new().expect("テスト用履歴ストアの生成に失敗");
        store.enqueue("first", 10);
        store.enqueue("second", 10);

        // 末尾の暗号文を破損させる
        if let Some(entry) = store.entries.last_mut() {
            for byte in &mut entry.ciphertext {
                *byte ^= 0xFF;
            }
        }

        assert!(store.pop_back().is_none());
        assert_eq!(store.len(), 2);
    }

    /// 復号エラーの `Display` が接頭辞付きになるようにすること
    #[test]
    fn history_decrypt_error_display() {
        let decrypt = HistoryDecryptError::Decrypt("aead".into());
        assert_eq!(decrypt.to_string(), "履歴の復号に失敗: aead");

        let utf8 = HistoryDecryptError::Utf8("invalid".into());
        assert_eq!(utf8.to_string(), "履歴の UTF-8 変換に失敗: invalid");
    }

    /// 不正な UTF-8 の復号結果でも、エラーに平文の bytes を含めないこと
    #[test]
    fn invalid_utf8_error_does_not_leak_plaintext() {
        // 平文の一部を含む不正なシーケンス (0xFF は UTF-8 で現れない)
        let plaintext = b"secret-token\xFF".to_vec();

        let Err(e) = plaintext_to_secret(plaintext) else {
            panic!("不正な UTF-8 は失敗すること");
        };
        let err = format!("{e} / {e:?}");

        assert!(
            err.contains("Utf8"),
            "エラーが UTF-8 変換失敗であること: {err}"
        );
        assert!(
            !err.contains("secret-token"),
            "平文が混ざっていないこと: {err}"
        );
        assert!(
            !err.contains("115, 101"),
            "bytes の数値列が混ざっていないこと: {err}"
        );
    }
}
