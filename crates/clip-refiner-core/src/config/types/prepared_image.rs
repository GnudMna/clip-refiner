use super::super::registered_images::{
    delete_registered_image, format_registered_image_label, save_registered_image,
    validate_rgba_buffer,
};
use super::registered_clip::AddRegisteredClipError;
use crate::error::ConfigError;

// ======================================================================
// 追加前の登録画像
// ======================================================================
/// ファイルへ保存済みで、まだ設定へ追加していない登録画像
///
/// PNG 変換と暗号化は画像が大きいと時間がかかるため、設定をロックせずに済ませてから
/// `AppConfig::add_prepared_registered_image` へ渡す。追加せずに破棄した場合はファイルを削除する
#[derive(Debug)]
pub struct PreparedRegisteredImage {
    image_file: Option<String>,
    label: String,
}

impl PreparedRegisteredImage {
    /// 画素を検証し、暗号化 PNG として保存する
    ///
    /// # Arguments
    /// * `width` - 画像幅 (ピクセル)
    /// * `height` - 画像高さ (ピクセル)
    /// * `rgba` - RGBA ピクセル列
    ///
    /// # Returns
    /// * `Result<Self, AddRegisteredClipError>` - 保存に成功した場合は追加前の登録画像
    ///
    /// # Errors
    /// 画像サイズ超過、形式不正、保存失敗のいずれか
    pub fn save(width: u32, height: u32, rgba: &[u8]) -> Result<Self, AddRegisteredClipError> {
        // 画素の検証と保存を分け、書き込みや鍵の失敗を形式不正と扱わない
        let classify = |err: ConfigError, otherwise: AddRegisteredClipError| {
            tracing::error!("登録画像の保存に失敗: {:?}", err);
            if err.to_string().contains("上限") {
                AddRegisteredClipError::ImageTooLarge
            } else {
                otherwise
            }
        };
        validate_rgba_buffer(width, height, rgba)
            .map_err(|err| classify(err, AddRegisteredClipError::ImageInvalid))?;
        let image_file = save_registered_image(width, height, rgba)
            .map_err(|err| classify(err, AddRegisteredClipError::ImageSaveFailed))?;

        Ok(Self {
            image_file: Some(image_file),
            label: format_registered_image_label(width, height),
        })
    }

    /// 保存したファイル名と表示ラベルを引き渡し、破棄時の削除を解除する
    pub(super) fn into_parts(mut self) -> (Option<String>, String) {
        (self.image_file.take(), std::mem::take(&mut self.label))
    }
}

impl Drop for PreparedRegisteredImage {
    fn drop(&mut self) {
        if let Some(image_file) = self.image_file.take() {
            delete_registered_image(&image_file);
        }
    }
}
