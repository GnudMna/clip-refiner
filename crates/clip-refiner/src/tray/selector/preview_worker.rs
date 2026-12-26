//! 登録画像のプレビューを別スレッドで作る
//!
//! 画像の復号と縮小は時間がかかるため、UI スレッドと設定のロック中を避け、完了をイベントで知らせる

use std::collections::HashSet;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use super::view_model::{
    clips_without_thumbnail, generate_hover_preview, generate_thumbnail, has_clip_hover_preview,
};
use crate::config::RegisteredClip;
use crate::tray::dispatch;
use crate::tray::state::{AppState, ClipsEvent};

/// 作成中の処理 (同じ画像の作成を重ねて始めない)
static IN_PROGRESS: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Mutex::default);

// ======================================================================
// パブリック関数
// ======================================================================
/// 未作成のサムネイルを別スレッドで作る
///
/// 1 件でも作れた場合は `ClipsEvent::ThumbnailsReady` を送る。一覧の表示を更新する側が呼ぶ
///
/// # Arguments
/// * `state` - アプリケーションの共有状態
pub(crate) fn request_clip_thumbnails(state: &Arc<AppState>) {
    let targets: Vec<_> = state
        .with_config(clips_without_thumbnail)
        .into_iter()
        .filter(|clip| clip.image_file.as_deref().is_some_and(claim_thumbnail))
        .collect();
    if targets.is_empty() {
        return;
    }

    let proxy = state.proxy.clone();
    run_in_background(move || {
        generate_thumbnails(&targets, || {
            dispatch::send_app_event(&proxy, ClipsEvent::ThumbnailsReady.into());
        });
    });
}

/// ホバー表示用プレビューが未作成なら別スレッドで作る
///
/// 作れた場合は `ClipsEvent::ImagePreviewReady` を送る
///
/// # Arguments
/// * `state` - アプリケーションの共有状態
/// * `index` - 登録クリップのインデックス
///
/// # Returns
/// * `bool` - 作成の完了を待つ場合は `true`。作成済み・画像でない場合は `false`
pub(crate) fn request_hover_preview(state: &Arc<AppState>, index: usize) -> bool {
    let Some(clip) = state.with_config(|c| c.clips.get(index).cloned()) else {
        return false;
    };
    let Some(file) = clip.image_file.as_deref() else {
        return false;
    };
    if has_clip_hover_preview(file) {
        return false;
    }
    let key = format!("hover:{file}");
    if !claim(key.clone()) {
        return true;
    }

    let proxy = state.proxy.clone();
    run_in_background(move || {
        let generated = generate_hover_preview(&clip);
        release(&key);
        if generated {
            dispatch::send_app_event(&proxy, ClipsEvent::ImagePreviewReady(index).into());
        }
    });
    true
}

// ======================================================================
// プライベート関数
// ======================================================================
/// サムネイルを順に作り、1 件でも作れた場合に `notify` を呼ぶ
///
/// 全件失敗したときに通知すると、表示の更新から作成を繰り返すため呼ばない
fn generate_thumbnails(targets: &[RegisteredClip], notify: impl FnOnce()) {
    let mut generated = false;
    for clip in targets {
        generated |= generate_thumbnail(clip);
        if let Some(file) = clip.image_file.as_deref() {
            release(&thumbnail_key(file));
        }
    }
    if generated {
        notify();
    }
}

fn thumbnail_key(file: &str) -> String {
    format!("thumbnail:{file}")
}

fn claim_thumbnail(file: &str) -> bool {
    claim(thumbnail_key(file))
}

fn claim(key: String) -> bool {
    IN_PROGRESS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(key)
}

fn release(key: &str) {
    IN_PROGRESS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(key);
}

#[cfg(not(test))]
fn run_in_background(job: impl FnOnce() + Send + 'static) {
    std::thread::spawn(job);
}

/// 単体テストの設定ディレクトリはスレッドごとの指定のため、呼び出し元のスレッドで実行する
#[cfg(test)]
fn run_in_background(job: impl FnOnce() + Send + 'static) {
    job();
}

// ======================================================================
// テスト
// ======================================================================
#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_helpers::with_temp_config_dir;
    use crate::tray::selector::{cached_clip_hover_preview, clip_selector_value};
    use crate::tray::state::test_app_state;

    /// 一覧の生成では画像を復号せず、作成を要求した後にサムネイルを含めること
    #[test]
    fn thumbnails_are_included_only_after_request() {
        with_temp_config_dir(|| {
            let state = Arc::new(test_app_state());
            state.with_config_mut(|c| {
                c.add_registered_image(1, 1, &[0, 0, 0, 255])
                    .expect("image");
            });

            let before = state.with_config(clip_selector_value);
            assert!(before[0].get("thumbnail").is_none());

            request_clip_thumbnails(&state);

            let after = state.with_config(clip_selector_value);
            assert!(after[0].get("thumbnail").is_some());
            assert_eq!(state.with_config(clips_without_thumbnail).len(), 0);
        });
    }

    /// 1 件でも作れた場合だけ通知し、全件が復号できない場合は通知しないこと
    #[test]
    fn thumbnails_notify_only_when_generated() {
        with_temp_config_dir(|| {
            let state = Arc::new(test_app_state());
            state.with_config_mut(|c| {
                for red in [1, 2] {
                    c.add_registered_image(1, 1, &[red, 0, 0, 255])
                        .expect("image");
                }
            });
            let clips = state.with_config(|c| c.clips.clone());
            let dir = crate::config::get_config_dir()
                .expect("dir")
                .join("registered-images");
            let broken = clips[0].image_file.as_deref().expect("file");
            std::fs::write(dir.join(broken), b"broken").expect("write");

            let notified = std::cell::Cell::new(0);
            let notify = || notified.set(notified.get() + 1);

            // 全件失敗
            generate_thumbnails(&clips[..1], notify);
            assert_eq!(notified.get(), 0);
            // 失敗が混じっていても 1 回だけ通知する
            generate_thumbnails(&clips, notify);
            assert_eq!(notified.get(), 1);
        });
    }

    /// ホバー表示用プレビューは未作成のときだけ作成を待ち、作成後はキャッシュを返すこと
    #[test]
    fn hover_preview_is_generated_once() {
        with_temp_config_dir(|| {
            let state = Arc::new(test_app_state());
            state.with_config_mut(|c| {
                c.add_registered_clip("text").expect("text");
                c.add_registered_image(1, 1, &[255, 0, 0, 255])
                    .expect("image");
            });

            // テキストと範囲外は対象外
            assert!(!request_hover_preview(&state, 0));
            assert!(!request_hover_preview(&state, 2));

            assert!(request_hover_preview(&state, 1));
            let file = state
                .with_config(|c| c.clips[1].image_file.clone())
                .expect("file");
            assert!(cached_clip_hover_preview(&file).is_some());
            assert!(!request_hover_preview(&state, 1));
        });
    }
}
