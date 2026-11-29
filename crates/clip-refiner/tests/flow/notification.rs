//! 通知設定の IPC の統合テスト

use clip_refiner::test_helpers::SettingsTestContext;

// ======================================================================
// テスト
// ======================================================================

/// 通知 IPC パッチが全カテゴリへ反映されるようにすること
#[test]
fn apply_ipc_updates_all_notification_settings() {
    let ctx = SettingsTestContext::new();

    assert!(ctx.apply_ipc(
        r#"{"type":"apply","patch":{"notificationSettings":{"enabled":true,"notifyProcess":false,"notifyAutoRefine":true,"notifyHistoryRestore":false,"notifyOcr":true,"notifyRegisteredClip":false,"notifyFavorites":true,"notifyContinuousRecord":false,"notifyResult":true}}}"#,
    ));

    let ns = ctx.state().with_config(|c| c.notification_settings.clone());
    assert!(ns.enabled);
    assert!(!ns.notify_process);
    assert!(ns.notify_auto_refine);
    assert!(!ns.notify_history_restore);
    assert!(ns.notify_ocr);
    assert!(!ns.notify_registered_clip);
    assert!(ns.notify_favorites);
    assert!(!ns.notify_continuous_record);
    assert!(ns.notify_result);
}

/// マスター OFF 時でも個別通知トグルを設定へ保存できるようにすること
#[test]
fn master_off_allows_persisting_sub_notification_toggles() {
    let ctx = SettingsTestContext::new();

    assert!(ctx.apply_ipc(
        r#"{"type":"apply","patch":{"notificationSettings":{"enabled":false,"notifyProcess":true,"notifyOcr":false,"notifyResult":true}}}"#,
    ));

    let ns = ctx.state().with_config(|c| c.notification_settings.clone());
    assert!(!ns.enabled);
    assert!(ns.notify_process);
    assert!(!ns.notify_ocr);
    assert!(ns.notify_result);
}

/// マスター OFF 時の部分パッチが他カテゴリを保持できるようにすること
#[test]
fn partial_notification_patch_preserves_sibling_categories_when_master_off() {
    let ctx = SettingsTestContext::new();

    assert!(ctx.apply_ipc(
        r#"{"type":"apply","patch":{"notificationSettings":{"enabled":false,"notifyProcess":true,"notifyAutoRefine":true,"notifyOcr":false}}}"#,
    ));
    assert!(
        ctx.apply_ipc(r#"{"type":"apply","patch":{"notificationSettings":{"notifyOcr":true}}}"#,)
    );

    let ns = ctx.state().with_config(|c| c.notification_settings.clone());
    assert!(!ns.enabled);
    assert!(ns.notify_process);
    assert!(ns.notify_auto_refine);
    assert!(ns.notify_ocr);
}

/// `snake_case` のキー (`notify_process`) を含む IPC パッチが解釈されるようにすること
#[test]
fn apply_ipc_accepts_snake_case_notification_fields() {
    let ctx = SettingsTestContext::new();

    assert!(ctx.apply_ipc(
        r#"{"type":"apply","patch":{"notificationSettings":{"enabled":true,"notify_process":false,"notify_ocr":true}}}"#,
    ));

    let ns = ctx.state().with_config(|c| c.notification_settings.clone());
    assert!(ns.enabled);
    assert!(!ns.notify_process);
    assert!(ns.notify_ocr);
}
