//! テストと E2E 用のインメモリ登録先
//!
//! OS のグローバルホットキーを占有しないため、常駐中の本体や並行して走る
//! 別 worktree のテストと衝突しない

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use global_hotkey::hotkey::HotKey;

use super::register::HotkeyRegistrar;

// ======================================================================
// インメモリ登録先
// ======================================================================
/// OS の代わりに登録済み ID を保持する登録先
///
/// `clone` した複数の登録先は同じ「OS」を共有し、同じキーの二重登録は失敗する
#[derive(Clone, Default)]
pub(crate) struct FakeRegistrar {
    registered: Rc<RefCell<HashSet<u32>>>,
}

impl FakeRegistrar {
    /// 空の登録先を作る
    pub(crate) fn new() -> Self {
        Self::default()
    }
}

impl HotkeyRegistrar for FakeRegistrar {
    fn register(&self, hotkey: HotKey) -> Result<(), String> {
        if self.registered.borrow_mut().insert(hotkey.id()) {
            Ok(())
        } else {
            Err("HotKey already registered".to_string())
        }
    }

    fn unregister(&self, hotkey: HotKey) -> Result<(), String> {
        if self.registered.borrow_mut().remove(&hotkey.id()) {
            Ok(())
        } else {
            Err("HotKey not registered".to_string())
        }
    }
}
