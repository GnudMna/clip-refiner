//! E2E 用の、OS から切り離したクリップボード
//!
//! PC を使いながら E2E を実行しても利用者のクリップボードを書き換えないよう、
//! 書き込んだ内容をプロセス内だけに保持する

use crate::refiner::{ClipboardIoError, HtmlClipboard, ImageClipboard, TextClipboard};

// ======================================================================
// クリップボード
// ======================================================================
/// 最後に書き込まれたテキストだけを保持するクリップボード
///
/// 画像と HTML は保持せず、画像の読み取りは常に画像なしとして失敗する
#[derive(Default)]
pub(super) struct IsolatedClipboard {
    text: Option<String>,
}

impl TextClipboard for IsolatedClipboard {
    fn get_text(&mut self) -> Result<String, ClipboardIoError> {
        self.text.clone().ok_or(ClipboardIoError::TextUnavailable)
    }

    fn set_text(&mut self, text: String) -> Result<(), ClipboardIoError> {
        self.text = Some(text);
        Ok(())
    }
}

impl ImageClipboard for IsolatedClipboard {
    fn get_image(&mut self) -> Result<(u32, u32, Vec<u8>), ClipboardIoError> {
        Err(ClipboardIoError::ImageUnavailable)
    }

    fn set_image(
        &mut self,
        _width: u32,
        _height: u32,
        _rgba: Vec<u8>,
    ) -> Result<(), ClipboardIoError> {
        self.text = None;
        Ok(())
    }

    fn has_excel_format(&mut self) -> bool {
        false
    }
}

impl HtmlClipboard for IsolatedClipboard {
    fn get_html(&mut self) -> Result<Option<String>, ClipboardIoError> {
        Ok(None)
    }

    fn set_html(&mut self, _html: String, alt_text: String) -> Result<(), ClipboardIoError> {
        self.set_text(alt_text)
    }

    fn has_rich_format(&mut self) -> bool {
        false
    }
}

// ======================================================================
// テスト
// ======================================================================
#[cfg(test)]
mod tests {
    use super::*;

    /// 書き込んだテキストを読み戻し、画像を書き込むとテキストが無くなること
    #[test]
    fn keeps_only_last_written_text() {
        let mut clipboard = IsolatedClipboard::default();
        assert_eq!(clipboard.get_text(), Err(ClipboardIoError::TextUnavailable));

        clipboard.set_text("a".to_string()).unwrap();
        assert_eq!(clipboard.get_text(), Ok("a".to_string()));

        // HTML は代替テキストだけを残す
        clipboard
            .set_html("<b>b</b>".to_string(), "b".to_string())
            .unwrap();
        assert_eq!(clipboard.get_text(), Ok("b".to_string()));
        assert_eq!(clipboard.get_html(), Ok(None));

        clipboard.set_image(1, 1, vec![0; 4]).unwrap();
        assert_eq!(clipboard.get_text(), Err(ClipboardIoError::TextUnavailable));
        assert_eq!(
            clipboard.get_image(),
            Err(ClipboardIoError::ImageUnavailable)
        );
    }
}
