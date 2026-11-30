//! GDI デバイスコンテキストの RAII ガード
//!
//! `windows::core::Owned` が対応しない `HDC` を、取得 API ごとの解放関数に合わせて破棄時に解放する

use anyhow::{Result, bail};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Gdi::{CreateCompatibleDC, DeleteDC, GetDC, HDC, ReleaseDC};

// ======================================================================
// 画面 DC
// ======================================================================
/// `GetDC` で取得した画面 DC (破棄時に `ReleaseDC`)
pub(crate) struct ScreenDc(HDC);

impl ScreenDc {
    /// 画面全体の DC を取得する
    ///
    /// # Returns
    /// * `Result<Self>` - 取得した DC。失敗時は `Err`
    pub(crate) fn acquire() -> Result<Self> {
        // SAFETY: `HWND::default()` (NULL) は画面全体の DC を要求する指定で、ポインタを受け取らない
        let hdc = unsafe { GetDC(Some(HWND::default())) };
        if hdc.is_invalid() {
            bail!("画面 DC の取得に失敗");
        }
        Ok(Self(hdc))
    }

    /// 生の `HDC` を返す (所有権は移らない)
    pub(crate) fn raw(&self) -> HDC {
        self.0
    }
}

impl Drop for ScreenDc {
    fn drop(&mut self) {
        // SAFETY: `acquire` で取得した未解放の DC を、ここで 1 度だけ解放する
        unsafe {
            let _ = ReleaseDC(Some(HWND::default()), self.0);
        }
    }
}

// ======================================================================
// メモリ DC
// ======================================================================
/// `CreateCompatibleDC` で作成したメモリ DC (破棄時に `DeleteDC`)
pub(crate) struct MemoryDc(HDC);

impl MemoryDc {
    /// 指定 DC と互換のメモリ DC を作成する
    ///
    /// # Arguments
    /// * `reference` - 互換元の DC
    ///
    /// # Returns
    /// * `Result<Self>` - 作成した DC。失敗時は `Err`
    pub(crate) fn compatible_with(reference: &ScreenDc) -> Result<Self> {
        // SAFETY: `reference` は有効な画面 DC で、呼び出し中は生存する
        let hdc = unsafe { CreateCompatibleDC(Some(reference.raw())) };
        if hdc.is_invalid() {
            bail!("互換 DC の作成に失敗");
        }
        Ok(Self(hdc))
    }

    /// 生の `HDC` を返す (所有権は移らない)
    pub(crate) fn raw(&self) -> HDC {
        self.0
    }
}

impl Drop for MemoryDc {
    fn drop(&mut self) {
        // SAFETY: `compatible_with` で作成した未解放の DC を、ここで 1 度だけ削除する
        unsafe {
            let _ = DeleteDC(self.0);
        }
    }
}
