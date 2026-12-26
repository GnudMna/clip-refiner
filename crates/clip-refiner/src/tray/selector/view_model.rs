use std::collections::{HashMap, HashSet};
use std::io::Cursor;
use std::sync::{LazyLock, Mutex, PoisonError};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use image::{DynamicImage, ImageBuffer, ImageFormat};

use crate::config::{AppConfig, RegisteredClip, ResolvedClip};
use crate::consts;
use crate::refiner::RefineMode;
use crate::security::looks_sensitive;
use crate::tray::state::ClipRef;

// ======================================================================
// セレクター表示モデル
// ======================================================================

/// クイックセレクターで「自動変換中」として示す変換モードを返す
///
/// # Arguments
/// * `config` - 参照する設定
///
/// # Returns
/// * `Option<RefineMode>` - 自動変換が有効なら `mode`、無効なら `None`
pub(crate) fn quick_selector_current_mode(config: &AppConfig) -> Option<RefineMode> {
    config.auto_refine_enabled.then_some(config.mode)
}

/// クイックセレクター向けの変換モード JSON 配列を生成する
///
/// # Arguments
/// * `config` - 変換元の設定
///
/// # Returns
/// * `String` - お気に入り順を含む変換モードの JSON 配列文字列
pub(crate) fn quick_selector_json(config: &AppConfig) -> String {
    RefineMode::to_json_list(&config.favorite_modes)
}

/// クイックセレクター向けの変換モード一覧を JSON 値として生成する
///
/// # Arguments
/// * `config` - 変換元の設定
///
/// # Returns
/// * `serde_json::Value` - 変換モードの JSON 配列
pub(crate) fn quick_selector_value(config: &AppConfig) -> serde_json::Value {
    serde_json::from_str(&quick_selector_json(config)).unwrap_or_else(|_| serde_json::json!([]))
}

/// 登録クリップセレクター向けの JSON 配列を生成する
///
/// # Arguments
/// * `config` - 変換元の設定
///
/// # Returns
/// * `String` - 登録クリップの JSON 配列文字列
pub(crate) fn clip_selector_json(config: &AppConfig) -> String {
    clip_selector_value(config).to_string()
}

/// 登録クリップセレクター向けの一覧を JSON 値として生成する
///
/// テキスト件はキャッシュ済み `preview` のみを使い、本文は復号しない
/// 画像件のサムネイルは作成済みのものだけを含め、ここでは復号・縮小しない
///
/// # Arguments
/// * `config` - 変換元の設定
///
/// # Returns
/// * `serde_json::Value` - 登録クリップの JSON 配列
pub(crate) fn clip_selector_value(config: &AppConfig) -> serde_json::Value {
    let live_files: HashSet<&str> = config
        .clips
        .iter()
        .filter_map(|clip| clip.image_file.as_deref())
        .collect();
    PREVIEW_CACHE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .retain_files(&live_files);

    serde_json::Value::Array(
        config
            .clips
            .iter()
            .enumerate()
            .map(|(index, clip)| clip_selector_item(index, clip))
            .collect(),
    )
}

/// 登録クリップ本文をホバー表示用に整える
///
/// 機密情報らしい本文と空白のみの本文は表示しない。長い本文は
/// `REGISTERED_CLIP_HOVER_TEXT_MAX_CHARS` 文字で切り詰め、末尾に `...` を付ける
///
/// # Arguments
/// * `text` - 復号した本文
///
/// # Returns
/// * `Option<String>` - 表示できる場合は整形後の本文、表示しない場合は `None`
pub(crate) fn clip_hover_text(text: &str) -> Option<String> {
    if text.trim().is_empty() || looks_sensitive(text) {
        return None;
    }

    let max_chars = consts::REGISTERED_CLIP_HOVER_TEXT_MAX_CHARS;
    match text.char_indices().nth(max_chars) {
        Some((end, _)) => Some(format!("{}...", &text[..end])),
        None => Some(text.to_string()),
    }
}

// ======================================================================
// 画像プレビューのキャッシュ
// ======================================================================

/// 登録画像 1 枚分のセレクター一覧用プレビュー
///
/// サイズ上限を超えて作れなかったものは `None` のまま保持する。ホバー用の大きいプレビューは
/// 一覧に含めず、ホバー時に `generate_hover_preview` で作る
#[derive(Clone)]
struct ImagePreviews {
    thumbnail: Option<String>,
}

/// 登録画像ファイル名をキーとするプレビューのキャッシュ
///
/// ファイル名は暗号化済み内容のハッシュなので、同名なら画像内容も同一になる
/// 設定から外れた画像のエントリは `retain_files` で破棄する
#[derive(Default)]
struct PreviewCache {
    entries: HashMap<String, ImagePreviews>,
}

impl PreviewCache {
    fn get(&self, file: &str) -> Option<ImagePreviews> {
        self.entries.get(file).cloned()
    }

    fn insert(&mut self, file: String, previews: ImagePreviews) {
        self.entries.insert(file, previews);
    }

    fn retain_files(&mut self, live_files: &HashSet<&str>) {
        self.entries
            .retain(|file, _| live_files.contains(file.as_str()));
    }
}

static PREVIEW_CACHE: LazyLock<Mutex<PreviewCache>> = LazyLock::new(Mutex::default);

// ======================================================================
// プライベート関数
// ======================================================================

/// 登録クリップ1件をセレクター向け JSON オブジェクトへ変換する
fn clip_selector_item(index: usize, clip: &RegisteredClip) -> serde_json::Value {
    let preview = if clip.is_image() {
        clip.label.as_str()
    } else {
        clip.preview.as_str()
    };
    let mut value = serde_json::json!({
        "id": index.to_string(),
        "label": clip.label,
        "preview": preview,
        "kind": if clip.is_image() { "image" } else { "text" },
        "template": clip.template,
        "counter": clip.counter,
        "token": ClipRef::format_token(clip.identity_token()),
    });

    if let Some(file) = clip.image_file.as_deref()
        && let Some(thumbnail) = cached_previews(file).and_then(|p| p.thumbnail)
    {
        value["thumbnail"] = serde_json::Value::String(thumbnail);
    }

    value
}

/// 作成済みのプレビューをキャッシュから取得する
fn cached_previews(file: &str) -> Option<ImagePreviews> {
    PREVIEW_CACHE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(file)
}

/// サムネイルが未作成の登録画像を返す
///
/// # Arguments
/// * `config` - 参照する設定
///
/// # Returns
/// * `Vec<RegisteredClip>` - 設定をロックせずに `generate_thumbnail` へ渡せる登録画像の写し
pub(crate) fn clips_without_thumbnail(config: &AppConfig) -> Vec<RegisteredClip> {
    config
        .clips
        .iter()
        .filter(|clip| {
            clip.image_file
                .as_deref()
                .is_some_and(|file| cached_previews(file).is_none())
        })
        .cloned()
        .collect()
}

/// 登録画像を復号・縮小し、サムネイルをキャッシュへ登録する
///
/// 画像の大きさに応じて時間がかかるため、UI スレッドと設定のロック中では呼ばない
///
/// # Arguments
/// * `clip` - 対象の登録画像
///
/// # Returns
/// * `bool` - キャッシュへ登録した場合は `true`。復号できない場合はキャッシュせず `false`
pub(crate) fn generate_thumbnail(clip: &RegisteredClip) -> bool {
    let Some(file) = clip.image_file.as_deref() else {
        return false;
    };
    let Some(image) = registered_image(clip) else {
        return false;
    };
    let previews = ImagePreviews {
        thumbnail: encode_image_preview_data_url(
            &image,
            consts::SELECTOR_IMAGE_PREVIEW_MAX_DIMENSION,
            consts::MAX_SELECTOR_IMAGE_PREVIEW_BYTES,
        ),
    };
    PREVIEW_CACHE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(file.to_string(), previews);
    true
}

/// ホバー表示用プレビューのキャッシュ項目 (画像ファイル名と、作れなかった場合は `None` のプレビュー)
type HoverPreviewEntry = (String, Option<String>);

/// 直近にホバー表示した画像のプレビュー
///
/// 同じ画像へのホバーを繰り返したときに復号・縮小をやり直さない。全件分は保持しない
static HOVER_PREVIEW_CACHE: LazyLock<Mutex<Option<HoverPreviewEntry>>> =
    LazyLock::new(Mutex::default);

/// 作成済みのホバー表示用プレビューを返す
///
/// # Arguments
/// * `file` - 登録画像のファイル名
///
/// # Returns
/// * `Option<String>` - JPEG Data URL。直近に作った画像でない・サイズ上限を超えて作れなかった場合は `None`
pub(crate) fn cached_clip_hover_preview(file: &str) -> Option<String> {
    HOVER_PREVIEW_CACHE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .filter(|(cached_file, _)| cached_file == file)
        .and_then(|(_, preview)| preview.clone())
}

/// ホバー表示用プレビューの作成が済んでいるかを返す (作れなかった画像も済みとする)
///
/// # Arguments
/// * `file` - 登録画像のファイル名
///
/// # Returns
/// * `bool` - 直近に作成した画像の場合は `true`
pub(crate) fn has_clip_hover_preview(file: &str) -> bool {
    HOVER_PREVIEW_CACHE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .is_some_and(|(cached_file, _)| cached_file == file)
}

/// 登録画像のホバー表示用プレビューを作り、直近 1 件のキャッシュへ登録する
///
/// 一覧には含めず、ホバーされたときだけ作る。画像の大きさに応じて時間がかかるため、
/// UI スレッドと設定のロック中では呼ばない
///
/// # Arguments
/// * `clip` - 対象の登録画像
///
/// # Returns
/// * `bool` - 表示できるプレビューがある場合は `true`
pub(crate) fn generate_hover_preview(clip: &RegisteredClip) -> bool {
    let Some(file) = clip.image_file.as_deref() else {
        return false;
    };
    cached_hover_preview(&HOVER_PREVIEW_CACHE, file, || {
        let image = registered_image(clip)?;
        Some(encode_image_preview_data_url(
            &image,
            consts::SELECTOR_IMAGE_HOVER_PREVIEW_MAX_DIMENSION,
            consts::MAX_SELECTOR_IMAGE_HOVER_PREVIEW_BYTES,
        ))
    })
    .is_some()
}

/// 直近 1 件のキャッシュからホバー表示用プレビューを返し、別の画像なら作って入れ替える
///
/// # Arguments
/// * `cache` - 直近 1 件のキャッシュ
/// * `file` - 画像ファイル名
/// * `make` - プレビューを作る処理。画像を読めない場合は `None` を返し、キャッシュしない
///
/// # Returns
/// * `Option<String>` - JPEG Data URL。作れない場合は `None`
fn cached_hover_preview(
    cache: &Mutex<Option<HoverPreviewEntry>>,
    file: &str,
    make: impl FnOnce() -> Option<Option<String>>,
) -> Option<String> {
    if let Some((cached_file, preview)) = cache
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        && cached_file == file
    {
        return preview.clone();
    }

    // 復号と縮小は重いため、ロックを手放してから行う
    let preview = make()?;
    *cache.lock().unwrap_or_else(PoisonError::into_inner) =
        Some((file.to_string(), preview.clone()));
    preview
}

/// 登録画像を表示用画像へ変換する
fn registered_image(clip: &RegisteredClip) -> Option<DynamicImage> {
    let ResolvedClip::Image {
        width,
        height,
        rgba,
    } = clip.resolve()?
    else {
        return None;
    };
    ImageBuffer::from_raw(width, height, rgba).map(DynamicImage::ImageRgba8)
}

/// 画像を縮小して JPEG Data URL へ変換する
fn encode_image_preview_data_url(
    image: &DynamicImage,
    max_dimension: u32,
    max_bytes: usize,
) -> Option<String> {
    let thumbnail = image.thumbnail(max_dimension, max_dimension);
    let mut jpeg = Vec::new();
    thumbnail
        .write_to(&mut Cursor::new(&mut jpeg), ImageFormat::Jpeg)
        .ok()?;
    if jpeg.is_empty() || jpeg.len() > max_bytes {
        return None;
    }

    Some(format!("data:image/jpeg;base64,{}", STANDARD.encode(jpeg)))
}

// ======================================================================
// テスト
// ======================================================================

#[cfg(test)]
mod tests {
    use super::*;

    /// お気に入り順をクイックセレクターの JSON に反映すること
    #[test]
    fn quick_selector_value_contains_favorite_order() {
        let config = AppConfig {
            favorite_modes: vec![RefineMode::Trim, RefineMode::UrlDecode],
            ..AppConfig::default()
        };

        let items = quick_selector_value(&config);
        let trim = items
            .as_array()
            .and_then(|items| {
                items
                    .iter()
                    .find(|item| item["id"] == serde_json::json!("Trim"))
            })
            .expect("Trim");

        assert_eq!(trim["favoriteIndex"], 0);
    }

    /// 登録テキストの暗号文をセレクターの JSON に含めないようにすること
    #[test]
    fn clip_selector_value_excludes_ciphertext() {
        let config = AppConfig {
            clips: vec![RegisteredClip {
                label: "表示名".to_string(),
                preview: "プレビュー".to_string(),
                text_ciphertext: vec![1, 2, 3].into(),
                image_file: None,
                template: false,
                counter: 3,
            }],
            ..AppConfig::default()
        };

        let item = &clip_selector_value(&config)[0];

        assert_eq!(item["id"], "0");
        assert_eq!(item["label"], "表示名");
        assert_eq!(item["preview"], "プレビュー");
        assert_eq!(item["kind"], "text");
        assert_eq!(item["template"], false);
        assert_eq!(item["counter"], 3);
        assert!(item.get("text_ciphertext").is_none());
    }

    /// 登録画像はラベルをプレビューとして表示すること
    #[test]
    fn clip_selector_value_uses_image_label_as_preview() {
        let config = AppConfig {
            clips: vec![RegisteredClip {
                label: "[画像] 2×2".to_string(),
                preview: String::new(),
                text_ciphertext: std::sync::Arc::default(),
                image_file: Some("missing.enc".to_string()),
                template: false,
                counter: 0,
            }],
            ..AppConfig::default()
        };

        let item = &clip_selector_value(&config)[0];

        assert_eq!(item["preview"], "[画像] 2×2");
        assert_eq!(item["kind"], "image");
        assert!(item.get("thumbnail").is_none());
        assert!(item.get("hover_preview").is_none());
    }

    /// 通常の本文はそのままホバー表示用に返すようにすること
    #[test]
    fn clip_hover_text_keeps_plain_text() {
        let text = "1 行目\n2 行目 with  spaces";
        assert_eq!(clip_hover_text(text).as_deref(), Some(text));
    }

    /// 機密情報らしい本文と空白のみの本文はホバー表示しないようにすること
    #[test]
    fn clip_hover_text_hides_sensitive_and_blank() {
        assert_eq!(clip_hover_text("api_key=supersecret"), None);
        assert_eq!(clip_hover_text("  \n\t"), None);
    }

    /// 上限を超える本文は文字境界で切り詰めて `...` を付けるようにすること
    #[test]
    fn clip_hover_text_truncates_at_char_boundary() {
        let max = consts::REGISTERED_CLIP_HOVER_TEXT_MAX_CHARS;

        let exact = "あ".repeat(max);
        assert_eq!(clip_hover_text(&exact).as_deref(), Some(exact.as_str()));

        let over = "あ".repeat(max + 1);
        let truncated = clip_hover_text(&over).expect("truncated");
        assert_eq!(truncated, format!("{}...", "あ".repeat(max)));
    }

    /// 設定から外れた画像のキャッシュだけを破棄すること
    #[test]
    fn preview_cache_retains_only_live_files() {
        let previews = ImagePreviews {
            thumbnail: Some("t".to_string()),
        };
        let mut cache = PreviewCache::default();
        cache.insert("a.enc".to_string(), previews.clone());
        cache.insert("b.enc".to_string(), previews);

        cache.retain_files(&HashSet::from(["a.enc"]));

        assert!(cache.get("a.enc").is_some());
        assert!(cache.get("b.enc").is_none());
    }

    /// 画像プレビューを JPEG Data URL へ変換すること
    #[test]
    fn image_preview_starts_with_jpeg_data_url_prefix() {
        let rgba = vec![
            255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 0, 255,
        ];
        let image = ImageBuffer::from_raw(2, 2, rgba)
            .map(DynamicImage::ImageRgba8)
            .expect("image");

        let data_url =
            encode_image_preview_data_url(&image, 64, consts::MAX_SELECTOR_IMAGE_PREVIEW_BYTES)
                .expect("thumbnail");

        assert!(data_url.starts_with("data:image/jpeg;base64,"));
    }

    /// 同じ画像へのホバーはキャッシュを使い、別の画像では作り直して入れ替えること
    #[test]
    fn hover_preview_cache_keeps_only_latest_file() {
        let cache = Mutex::default();
        let calls = std::cell::Cell::new(0);
        let make = |url: &str| {
            calls.set(calls.get() + 1);
            Some(Some(url.to_string()))
        };

        // 初回は作り、同じ画像の再ホバーでは作らない
        assert_eq!(
            cached_hover_preview(&cache, "a.enc", || make("a")).as_deref(),
            Some("a")
        );
        assert_eq!(
            cached_hover_preview(&cache, "a.enc", || make("x")).as_deref(),
            Some("a")
        );
        assert_eq!(calls.get(), 1);

        // 別の画像で入れ替わり、元の画像は再び作り直す
        assert_eq!(
            cached_hover_preview(&cache, "b.enc", || make("b")).as_deref(),
            Some("b")
        );
        assert_eq!(
            cached_hover_preview(&cache, "a.enc", || make("a2")).as_deref(),
            Some("a2")
        );
        assert_eq!(calls.get(), 3);
    }

    /// 画像を読めない場合はキャッシュせず、次のホバーで作り直すこと
    #[test]
    fn hover_preview_cache_skips_unreadable_image() {
        let cache = Mutex::default();

        assert_eq!(cached_hover_preview(&cache, "a.enc", || None), None);
        assert_eq!(
            cached_hover_preview(&cache, "a.enc", || Some(Some("a".to_string()))).as_deref(),
            Some("a")
        );
    }
}
