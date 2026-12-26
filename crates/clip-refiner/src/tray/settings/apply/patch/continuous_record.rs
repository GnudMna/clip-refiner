use std::sync::Arc;

use super::outcome::PatchApplyOutcome;
use crate::tray::event::set_continuous_record_enabled;
use crate::tray::menu::TrayMenu;
use crate::tray::settings::ipc::SettingsPatch;
use crate::tray::state::AppState;
use crate::tray::worker::ClipboardWorkerHandle;

// ======================================================================
// 連続記録パッチ
// ======================================================================
/// 連続記録設定のパッチを適用する
pub(super) fn apply_continuous_record_patch(
    patch: &SettingsPatch,
    state: &Arc<AppState>,
    menu: &TrayMenu,
    _clipboard_worker: &ClipboardWorkerHandle,
    _outcome: &mut PatchApplyOutcome,
    config_dirty: &mut bool,
) {
    if let Some(continuous_record_enabled) = patch.continuous_record_enabled
        && set_continuous_record_enabled(state, menu, continuous_record_enabled, None)
    {
        *config_dirty = true;
    }

    if let Some(continuous_record_limit) = patch.continuous_record_limit {
        state.with_config_mut(|c| {
            c.continuous_record_limit = continuous_record_limit;
            c.normalize();
        });
        *config_dirty = true;
    }
}

// ======================================================================
// テスト
// ======================================================================
#[cfg(test)]
mod tests {
    use super::*;
    use crate::consts;
    use crate::security::ContentFingerprint;
    use crate::test_helpers::TrayTestContext;

    /// 連続記録の有効化でメニューと `last_written` を更新すること
    #[test]
    fn continuous_record_enable_updates_menu_and_clears_last_written() {
        let ctx = TrayTestContext::new();
        ctx.state().clipboard_session().with_processed_state(|ps| {
            ps.last_written = Some(ContentFingerprint::from_text("previous"));
        });

        let patch = SettingsPatch {
            continuous_record_enabled: Some(true),
            ..SettingsPatch::default()
        };
        let mut outcome = PatchApplyOutcome::default();
        let mut config_dirty = false;

        apply_continuous_record_patch(
            &patch,
            ctx.state(),
            ctx.menu(),
            ctx.worker(),
            &mut outcome,
            &mut config_dirty,
        );

        assert!(ctx.state().with_config(|c| c.continuous_record_enabled));
        assert!(ctx.menu().continuous_record.enabled_item.is_checked());
        assert!(
            ctx.state()
                .clipboard_session()
                .with_processed_state(|ps| ps.last_written.is_none())
        );
        assert!(config_dirty);
    }

    /// 連続記録を無効にするパッチで記録済みのテキストを消去すること
    #[test]
    fn continuous_record_disable_patch_clears_records() {
        let ctx = TrayTestContext::with_config(|c| c.continuous_record_enabled = true);
        ctx.state().enqueue_continuous_record("secret");
        let patch = SettingsPatch {
            continuous_record_enabled: Some(false),
            ..SettingsPatch::default()
        };
        let mut outcome = PatchApplyOutcome::default();
        let mut config_dirty = false;

        apply_continuous_record_patch(
            &patch,
            ctx.state(),
            ctx.menu(),
            ctx.worker(),
            &mut outcome,
            &mut config_dirty,
        );

        assert_eq!(ctx.state().clipboard_session().continuous_record_len(), 0);
    }

    /// 同値の連続記録パッチは no-op となるようにすること
    #[test]
    fn continuous_record_enable_noop_when_unchanged() {
        let ctx = TrayTestContext::new();
        let current = ctx.state().with_config(|c| c.continuous_record_enabled);
        let patch = SettingsPatch {
            continuous_record_enabled: Some(current),
            ..SettingsPatch::default()
        };
        let mut outcome = PatchApplyOutcome::default();
        let mut config_dirty = false;

        apply_continuous_record_patch(
            &patch,
            ctx.state(),
            ctx.menu(),
            ctx.worker(),
            &mut outcome,
            &mut config_dirty,
        );

        assert!(!config_dirty);
    }

    /// 連続記録件数パッチが `normalize` でクランプされるようにすること
    #[test]
    fn continuous_record_limit_patch_clamps_to_max() {
        let ctx = TrayTestContext::new();
        let patch = SettingsPatch {
            continuous_record_limit: Some(999),
            ..SettingsPatch::default()
        };
        let mut outcome = PatchApplyOutcome::default();
        let mut config_dirty = false;

        apply_continuous_record_patch(
            &patch,
            ctx.state(),
            ctx.menu(),
            ctx.worker(),
            &mut outcome,
            &mut config_dirty,
        );

        assert_eq!(
            ctx.state().with_config(|c| c.continuous_record_limit),
            consts::MAX_CONTINUOUS_RECORD_LIMIT
        );
        assert!(config_dirty);
    }
}
