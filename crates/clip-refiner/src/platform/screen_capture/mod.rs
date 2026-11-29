//! 画面上の矩形領域をキャプチャする

mod capture;
mod types;

pub(crate) use capture::{capture_screen_region, virtual_screen_bounds, wait_for_composition};
pub(crate) use types::{RgbaImage, ScreenRect};
