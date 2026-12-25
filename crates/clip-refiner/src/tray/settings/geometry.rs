use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use tao::dpi::{LogicalPosition, LogicalSize, PhysicalPosition};
use tao::window::{Window, WindowBuilder};

use crate::config::{get_config_dir, write_text_atomically};

// ======================================================================
// 定数
// ======================================================================
const GEOMETRY_FILE: &str = "settings-window.json";

/// 既定の幅 (登録クリップ一覧のプレビュー最大幅と操作ボタンが収まる幅)
const DEFAULT_WIDTH: f64 = 960.0;
const DEFAULT_HEIGHT: f64 = 600.0;
const MIN_WIDTH: f64 = 640.0;
const MIN_HEIGHT: f64 = 480.0;
const MAX_WIDTH: f64 = 3840.0;
const MAX_HEIGHT: f64 = 2160.0;

/// 復元時にモニターと重なっているべき最小の幅 (物理ピクセル)
const MIN_VISIBLE_WIDTH: i64 = 100;
/// 復元時にモニターと重なっているべき最小の高さ (物理ピクセル、タイトルバーを掴める高さ)
const MIN_VISIBLE_HEIGHT: i64 = 40;

// ======================================================================
// ウィンドウ幾何
// ======================================================================
/// 設定ウィンドウの論理サイズと位置
///
/// 位置は仮想デスクトップ上の物理ピクセルで持つ。論理ピクセルはモニターの拡大率に依存し、
/// 保存時と復元時でモニターが違うと位置がずれる
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SettingsWindowGeometry {
    /// 内側幅 (論理ピクセル)
    pub width: f64,
    /// 内側高さ (論理ピクセル)
    pub height: f64,
    /// 外枠左上 X (物理ピクセル、未保存時は `None`)
    pub physical_x: Option<i32>,
    /// 外枠左上 Y (物理ピクセル、未保存時は `None`)
    pub physical_y: Option<i32>,
    /// 旧形式の外枠左上 X (論理ピクセル)。読込専用
    #[serde(skip_serializing)]
    pub x: Option<f64>,
    /// 旧形式の外枠左上 Y (論理ピクセル)。読込専用
    #[serde(skip_serializing)]
    pub y: Option<f64>,
}

impl Default for SettingsWindowGeometry {
    fn default() -> Self {
        Self {
            width: DEFAULT_WIDTH,
            height: DEFAULT_HEIGHT,
            physical_x: None,
            physical_y: None,
            x: None,
            y: None,
        }
    }
}

impl SettingsWindowGeometry {
    /// 許容範囲内にクランプする
    fn clamped(self) -> Self {
        Self {
            width: self.width.clamp(MIN_WIDTH, MAX_WIDTH),
            height: self.height.clamp(MIN_HEIGHT, MAX_HEIGHT),
            ..self
        }
    }

    /// 復元先の位置を物理ピクセルで返す
    ///
    /// 旧形式は保存時の拡大率が分からないため、`scale_factor` で換算する
    fn saved_position(self, scale_factor: f64) -> Option<PhysicalPosition<i32>> {
        if let (Some(x), Some(y)) = (self.physical_x, self.physical_y) {
            return Some(PhysicalPosition::new(x, y));
        }
        let (x, y) = (self.x?, self.y?);
        Some(LogicalPosition::new(x, y).to_physical(scale_factor))
    }
}

/// 保存済みの設定ウィンドウ幾何を読み込む
pub(crate) fn load_settings_window_geometry() -> SettingsWindowGeometry {
    let Ok(path) = geometry_file_path() else {
        return SettingsWindowGeometry::default();
    };
    let Ok(contents) = std::fs::read_to_string(path) else {
        return SettingsWindowGeometry::default();
    };
    serde_json::from_str(&contents)
        .ok()
        .map_or_default(SettingsWindowGeometry::clamped)
}

/// 現在の設定ウィンドウ幾何を保存する
///
/// 最小化中は位置が (-32000, -32000)、サイズが 0 になるため、保存済みの幾何を維持する
pub(crate) fn save_settings_window_geometry(window: &Window) {
    if window.is_minimized() {
        return;
    }
    let Ok(path) = geometry_file_path() else {
        return;
    };
    if let Some(parent) = path.parent()
        && let Err(err) = std::fs::create_dir_all(parent)
    {
        crate::log_warn!("設定ディレクトリの作成に失敗: {err}");
        return;
    }

    let size = window.inner_size().to_logical::<f64>(window.scale_factor());
    let position = window.outer_position().ok();
    let geometry = SettingsWindowGeometry {
        width: size.width,
        height: size.height,
        physical_x: position.map(|position| position.x),
        physical_y: position.map(|position| position.y),
        x: None,
        y: None,
    }
    .clamped();

    let json = match serde_json::to_string_pretty(&geometry) {
        Ok(json) => json,
        Err(err) => {
            crate::log_warn!("設定ウィンドウ幾何のシリアライズに失敗: {err}");
            return;
        }
    };
    if let Err(err) = write_text_atomically(&path, &json) {
        crate::log_warn!("設定ウィンドウ幾何の保存に失敗: {err}");
    }
}

/// 保存済み幾何のサイズをクランプして `WindowBuilder` へ適用する
///
/// 位置は生成後に `apply_saved_position` で適用する
pub(crate) fn apply_geometry_to_builder(
    mut builder: WindowBuilder,
    geometry: SettingsWindowGeometry,
) -> WindowBuilder {
    let geometry = geometry.clamped();
    builder = builder.with_inner_size(LogicalSize::new(geometry.width, geometry.height));
    builder
}

/// 生成済みウィンドウへ保存済み位置を適用する
///
/// 位置が未保存の場合や、保存位置がどのモニターにも十分に重ならない場合
/// (モニター構成の変更など) はモニター中央へ配置する
pub(crate) fn apply_saved_position(window: &Window, geometry: SettingsWindowGeometry) {
    if let Some(position) = geometry.saved_position(window.scale_factor()) {
        let size = window.outer_size();
        let window_rect = Rect {
            x: i64::from(position.x),
            y: i64::from(position.y),
            width: i64::from(size.width),
            height: i64::from(size.height),
        };
        let monitor_rects: Vec<Rect> = window
            .available_monitors()
            .map(|monitor| {
                let origin = monitor.position();
                let extent = monitor.size();
                Rect {
                    x: i64::from(origin.x),
                    y: i64::from(origin.y),
                    width: i64::from(extent.width),
                    height: i64::from(extent.height),
                }
            })
            .collect();
        if is_visible_on_any_monitor(window_rect, &monitor_rects) {
            window.set_outer_position(position);
            // 拡大率の異なるモニターへ移ると OS が位置を調整するため、移動後に指定し直す
            window.set_outer_position(position);
            return;
        }
    }
    crate::tray::selector::position_window_on_monitor(
        window,
        crate::tray::selector::WindowVerticalAlign::Center,
    );
}

/// 物理ピクセル単位の矩形
#[derive(Debug, Clone, Copy)]
struct Rect {
    x: i64,
    y: i64,
    width: i64,
    height: i64,
}

/// ウィンドウがいずれかのモニターと操作可能な広さで重なっているかを返す
fn is_visible_on_any_monitor(window: Rect, monitors: &[Rect]) -> bool {
    monitors.iter().any(|monitor| {
        let overlap_width =
            (window.x + window.width).min(monitor.x + monitor.width) - window.x.max(monitor.x);
        let overlap_height =
            (window.y + window.height).min(monitor.y + monitor.height) - window.y.max(monitor.y);
        overlap_width >= MIN_VISIBLE_WIDTH && overlap_height >= MIN_VISIBLE_HEIGHT
    })
}

/// 設定ウィンドウ幾何ファイルのパスを返す
fn geometry_file_path() -> Result<PathBuf, crate::config::ConfigError> {
    Ok(get_config_dir()?.join(GEOMETRY_FILE))
}

// ======================================================================
// テスト
// ======================================================================
#[cfg(test)]
mod tests {
    use super::*;

    /// 範囲外のサイズがクランプされるようにすること
    #[test]
    fn geometry_clamps_size() {
        let geometry = SettingsWindowGeometry {
            width: 10_000.0,
            height: 100.0,
            ..SettingsWindowGeometry::default()
        }
        .clamped();
        assert!((geometry.width - MAX_WIDTH).abs() < f64::EPSILON);
        assert!((geometry.height - MIN_HEIGHT).abs() < f64::EPSILON);
    }

    /// デフォルト幾何が既定サイズとなるようにすること
    #[test]
    fn default_geometry_matches_initial_window_size() {
        let geometry = SettingsWindowGeometry::default();
        assert!((geometry.width - DEFAULT_WIDTH).abs() < f64::EPSILON);
        assert!((geometry.height - DEFAULT_HEIGHT).abs() < f64::EPSILON);
        assert!(geometry.saved_position(1.0).is_none());
    }

    /// 物理座標の保存位置は拡大率に関係なく同じ位置へ復元すること
    #[test]
    fn physical_position_is_independent_of_scale_factor() {
        let geometry = SettingsWindowGeometry {
            physical_x: Some(-1500),
            physical_y: Some(200),
            ..SettingsWindowGeometry::default()
        };
        for scale_factor in [1.0, 1.5, 2.0] {
            assert_eq!(
                geometry.saved_position(scale_factor),
                Some(PhysicalPosition::new(-1500, 200))
            );
        }
    }

    /// 旧形式の論理座標は指定の拡大率で換算し、再保存しないこと
    #[test]
    fn legacy_logical_position_is_converted_and_not_serialized() {
        let geometry: SettingsWindowGeometry =
            serde_json::from_str(r#"{"width":900.0,"height":700.0,"x":100.0,"y":40.0}"#)
                .expect("旧形式 JSON の読込");
        assert_eq!(
            geometry.saved_position(1.5),
            Some(PhysicalPosition::new(150, 60))
        );

        let json = serde_json::to_string(&geometry).expect("幾何 JSON のシリアライズ");
        assert!(!json.contains(r#""x""#) && !json.contains(r#""y""#));
    }

    /// 幾何 JSON を保存して再読込できるようにすること
    #[test]
    fn geometry_round_trips_through_settings_window_json() {
        use crate::config::get_config_dir;
        use crate::test_helpers::with_temp_config_dir;

        with_temp_config_dir(|| {
            let path = get_config_dir()
                .expect("テスト用設定ディレクトリ")
                .join(GEOMETRY_FILE);
            let geometry = SettingsWindowGeometry {
                width: 900.0,
                height: 700.0,
                physical_x: Some(12),
                physical_y: Some(34),
                x: None,
                y: None,
            };
            let json = serde_json::to_string_pretty(&geometry).expect("幾何 JSON のシリアライズ");
            std::fs::write(&path, json).expect("幾何 JSON の書き込み");

            let loaded = load_settings_window_geometry();
            assert_eq!(loaded, geometry);
        });
    }

    /// 下限未満のサイズがクランプされるようにすること
    #[test]
    fn geometry_clamps_below_minimum_size() {
        let geometry = SettingsWindowGeometry {
            width: 1.0,
            height: 1.0,
            ..SettingsWindowGeometry::default()
        }
        .clamped();
        assert!((geometry.width - MIN_WIDTH).abs() < f64::EPSILON);
        assert!((geometry.height - MIN_HEIGHT).abs() < f64::EPSILON);
    }

    /// ファイル欠落時は既定幾何へフォールバックすること
    #[test]
    fn load_geometry_falls_back_when_file_missing() {
        use crate::test_helpers::with_temp_config_dir;

        with_temp_config_dir(|| {
            let loaded = load_settings_window_geometry();
            assert_eq!(loaded, SettingsWindowGeometry::default());
        });
    }

    /// 不正 JSON は既定幾何へフォールバックすること
    #[test]
    fn load_geometry_falls_back_on_invalid_json() {
        use crate::config::get_config_dir;
        use crate::test_helpers::with_temp_config_dir;

        with_temp_config_dir(|| {
            let path = get_config_dir()
                .expect("テスト用設定ディレクトリ")
                .join(GEOMETRY_FILE);
            std::fs::write(&path, "{not-json").expect("不正 JSON の書き込み");

            let loaded = load_settings_window_geometry();
            assert_eq!(loaded, SettingsWindowGeometry::default());
        });
    }

    /// 読込時に範囲外サイズをクランプすること
    #[test]
    fn load_geometry_clamps_out_of_range_size() {
        use crate::config::get_config_dir;
        use crate::test_helpers::with_temp_config_dir;

        with_temp_config_dir(|| {
            let path = get_config_dir()
                .expect("テスト用設定ディレクトリ")
                .join(GEOMETRY_FILE);
            let geometry = SettingsWindowGeometry {
                width: 10_000.0,
                height: 10.0,
                physical_x: Some(1),
                physical_y: Some(2),
                ..SettingsWindowGeometry::default()
            };
            let json = serde_json::to_string_pretty(&geometry).expect("幾何 JSON のシリアライズ");
            std::fs::write(&path, json).expect("幾何 JSON の書き込み");

            let loaded = load_settings_window_geometry();
            assert!((loaded.width - MAX_WIDTH).abs() < f64::EPSILON);
            assert!((loaded.height - MIN_HEIGHT).abs() < f64::EPSILON);
            assert_eq!(loaded.physical_x, Some(1));
            assert_eq!(loaded.physical_y, Some(2));
        });
    }

    const MONITOR: Rect = Rect {
        x: 0,
        y: 0,
        width: 1920,
        height: 1080,
    };

    /// モニター内に収まる位置は表示可能と判定すること
    #[test]
    fn window_inside_monitor_is_visible() {
        let window = Rect {
            x: 100,
            y: 100,
            width: 960,
            height: 600,
        };
        assert!(is_visible_on_any_monitor(window, &[MONITOR]));
    }

    /// 最小化中の座標 (-32000, -32000) は表示不可と判定すること
    #[test]
    fn minimized_position_is_not_visible() {
        let window = Rect {
            x: -32000,
            y: -32000,
            width: 960,
            height: 600,
        };
        assert!(!is_visible_on_any_monitor(window, &[MONITOR]));
    }

    /// 外したモニター上の位置は残りのモニターと重ならなければ表示不可と判定すること
    #[test]
    fn window_on_removed_monitor_is_not_visible() {
        let window = Rect {
            x: 2000,
            y: 100,
            width: 960,
            height: 600,
        };
        assert!(!is_visible_on_any_monitor(window, &[MONITOR]));
    }

    /// 一部がはみ出していても十分に重なっていれば表示可能と判定すること
    #[test]
    fn partially_offscreen_window_is_visible_when_overlap_is_large() {
        let window = Rect {
            x: 1500,
            y: -50,
            width: 960,
            height: 600,
        };
        assert!(is_visible_on_any_monitor(window, &[MONITOR]));
    }

    /// 重なりが掴めない程度に小さい場合は表示不可と判定すること
    #[test]
    fn tiny_overlap_is_not_visible() {
        let window = Rect {
            x: 1900,
            y: 100,
            width: 960,
            height: 600,
        };
        assert!(!is_visible_on_any_monitor(window, &[MONITOR]));
    }

    /// 複数モニターのいずれかに収まっていれば表示可能と判定すること
    #[test]
    fn window_on_secondary_monitor_is_visible() {
        let secondary = Rect {
            x: 1920,
            y: 0,
            width: 1920,
            height: 1080,
        };
        let window = Rect {
            x: 2100,
            y: 100,
            width: 960,
            height: 600,
        };
        assert!(is_visible_on_any_monitor(window, &[MONITOR, secondary]));
    }
}
