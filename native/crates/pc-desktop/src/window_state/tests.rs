use serde_json::json;

use super::*;

fn display(x: i32, y: i32, w: i32, h: i32, primary: bool) -> Display {
    Display {
        work_area: Rect::new(x, y, w, h),
        primary,
    }
}

fn state(x: f64, y: f64, w: f64, h: f64) -> WindowState {
    WindowState {
        x: Some(x),
        y: Some(y),
        width: Some(w),
        height: Some(h),
        ..WindowState::default()
    }
}

fn one() -> Vec<Display> {
    vec![display(0, 0, 1920, 1040, true)]
}

#[test]
fn no_saved_state_uses_defaults() {
    let p = main_window_placement(None, &one());
    assert_eq!((p.width, p.height, p.position), (1280, 800, None));
    assert_eq!((p.min_width, p.min_height), (800, 520));
    assert!(!p.maximize);
}

#[test]
fn state_without_numeric_size_is_ignored() {
    let s = WindowState {
        x: Some(10.0),
        y: Some(10.0),
        maximized: true,
        ..WindowState::default()
    };
    let p = main_window_placement(Some(&s), &one());
    assert_eq!(
        (p.width, p.height, p.position, p.maximize),
        (1280, 800, None, false)
    );
}

#[test]
fn visible_bounds_are_kept() {
    let p = main_window_placement(Some(&state(100.0, 50.0, 1000.0, 700.0)), &one());
    assert_eq!(p.position, Some((100, 50)));
    assert_eq!((p.width, p.height), (1000, 700));
}

#[test]
fn small_saved_sizes_are_raised_to_restore_minimum() {
    let b = clamp_to_displays(&state(10.0, 10.0, 100.0, 100.0), &one());
    assert_eq!((b.width, b.height), (900, 560));
    let zero = clamp_to_displays(&state(10.0, 10.0, 0.0, f64::NAN), &one());
    assert_eq!((zero.width, zero.height), (900, 560));
}

#[test]
fn partially_offscreen_windows_are_pulled_inside() {
    let b = clamp_to_displays(&state(1800.0, 900.0, 1000.0, 700.0), &one());
    assert_eq!(b.position, Some((920, 340)));
    let neg = clamp_to_displays(&state(-500.0, -40.0, 1000.0, 700.0), &one());
    assert_eq!(neg.position, Some((0, 0)));
}

#[test]
fn oversized_windows_shrink_to_work_area_and_snap_to_origin() {
    let displays = vec![display(0, 25, 1440, 875, true)];
    let b = clamp_to_displays(&state(300.0, 300.0, 3000.0, 2000.0), &displays);
    assert_eq!((b.width, b.height), (1440, 875));
    assert_eq!(b.position, Some((0, 25)));
}

#[test]
fn work_area_smaller_than_live_minimum_keeps_the_minimum() {
    let displays = vec![display(0, 0, 640, 400, true)];
    let b = clamp_to_displays(&state(0.0, 0.0, 1000.0, 700.0), &displays);
    assert_eq!((b.width, b.height), (800, 520));
}

#[test]
fn window_stays_on_the_second_monitor_when_present() {
    let displays = vec![
        display(0, 0, 1920, 1040, true),
        display(1920, 0, 2560, 1400, false),
    ];
    let b = clamp_to_displays(&state(2200.0, 100.0, 1200.0, 800.0), &displays);
    assert_eq!(b.position, Some((2200, 100)));
}

#[test]
fn removed_monitor_relocates_to_nearest_display() {
    // Saved on a monitor to the right that is no longer attached.
    let b = clamp_to_displays(&state(3000.0, 200.0, 1200.0, 800.0), &one());
    assert_eq!(b.position, Some((720, 200)));
    // Saved on a monitor to the left of the only display.
    let b = clamp_to_displays(&state(-2500.0, -300.0, 1200.0, 800.0), &one());
    assert_eq!(b.position, Some((0, 0)));
    // Two remaining displays: pick the closer one.
    let displays = vec![
        display(0, 0, 1920, 1040, true),
        display(1920, 0, 1920, 1040, false),
    ];
    let b = clamp_to_displays(&state(6000.0, 0.0, 1000.0, 700.0), &displays);
    assert_eq!(b.position, Some((2840, 0)));
}

#[test]
fn straddling_window_uses_the_display_with_most_overlap() {
    let displays = vec![
        display(0, 0, 1920, 1040, true),
        display(1920, 0, 1920, 1040, false),
    ];
    // 1500..2700 wide: 420px on the first display, 780px on the second.
    let b = clamp_to_displays(&state(1500.0, 0.0, 1200.0, 800.0), &displays);
    assert_eq!(b.position, Some((1920, 0)));
}

#[test]
fn missing_position_returns_size_only() {
    let s = WindowState {
        width: Some(1000.0),
        height: Some(700.0),
        ..WindowState::default()
    };
    let b = clamp_to_displays(&s, &one());
    assert_eq!((b.position, b.width, b.height), (None, 1000, 700));
    let inf = WindowState {
        x: Some(f64::INFINITY),
        y: Some(1.0),
        ..s
    };
    assert_eq!(clamp_to_displays(&inf, &one()).position, None);
}

#[test]
fn no_displays_returns_rounded_bounds_unchanged() {
    let b = clamp_to_displays(&state(10.4, 20.5, 1000.2, 700.0), &[]);
    assert_eq!(b.position, Some((10, 21)));
    assert_eq!((b.width, b.height), (1000, 700));
}

#[test]
fn maximized_flag_restores_and_fullscreen_is_not_restored() {
    let mut s = state(0.0, 0.0, 1920.0, 1040.0);
    s.maximized = true;
    s.fullscreen = true;
    let p = main_window_placement(Some(&s), &one());
    assert!(p.maximize);
}

#[test]
fn capture_floors_size_and_round_trips_through_json() {
    let s = WindowState::capture(Rect::new(5, 6, 300, 200), true, false);
    assert_eq!((s.width, s.height), (Some(800.0), Some(520.0)));
    let value = serde_json::to_value(&s).unwrap();
    assert_eq!(
        value,
        json!({"x":5.0,"y":6.0,"width":800.0,"height":520.0,"maximized":true,"fullscreen":false})
    );
    let back: WindowState = serde_json::from_value(value).unwrap();
    assert_eq!(back, s);
}

#[test]
fn stored_junk_never_panics() {
    assert_eq!(WindowState::from_value(&json!(null)), None);
    assert_eq!(WindowState::from_value(&json!("x")), None);
    let s = WindowState::from_value(&json!({"x":"a","width":900,"height":600,"maximized":"yes"}))
        .unwrap();
    assert_eq!((s.x, s.width, s.maximized), (None, Some(900.0), false));
    let huge = clamp_to_displays(&state(1e300, -1e300, 1e300, 1e300), &one());
    assert!(huge.width <= 1920 && huge.height <= 1040);
    let p = main_window_placement(Some(&WindowState::from_value(&json!({})).unwrap()), &one());
    assert_eq!(p.width, 1280);
}

#[test]
fn debouncer_only_lets_the_latest_revision_write() {
    let mut d = PersistDebouncer::new();
    let first = d.request("1", false);
    let second = d.request("1", false);
    let other = d.request("2", false);
    assert!(!d.is_current("1", first.revision));
    assert!(d.is_current("1", second.revision));
    assert!(d.is_current("2", other.revision));
    let now = d.request("1", true);
    assert!(now.immediate);
    assert!(!d.is_current("1", second.revision));
    d.forget("1");
    assert!(!d.is_current("1", now.revision));
}

#[test]
fn mini_chat_is_fixed_size() {
    let p = mini_chat_placement();
    assert_eq!(
        (p.width, p.height, p.min_width, p.min_height),
        (520, 760, 360, 480)
    );
}

#[test]
fn tray_behaviour_settings() {
    assert!(is_tray_window_behavior_supported("win32"));
    assert!(is_tray_window_behavior_supported("linux"));
    assert!(!is_tray_window_behavior_supported("darwin"));
    assert!(!minimize_to_tray_enabled(&json!({})));
    assert!(minimize_to_tray_enabled(
        &json!({"desktopMinimizeToTrayEnabled":true})
    ));
    assert!(!minimize_to_tray_enabled(
        &json!({"desktopMinimizeToTrayEnabled":"true"})
    ));
    assert!(close_to_tray_enabled(&json!({})));
    assert!(!close_to_tray_enabled(
        &json!({"desktopCloseToTrayEnabled":false})
    ));
    assert!(!close_to_tray_enabled(
        &json!({"desktopMinimizeToTrayEnabled":false})
    ));
    assert!(close_to_tray_enabled(
        &json!({"desktopCloseToTrayEnabled":true,"desktopMinimizeToTrayEnabled":false})
    ));
}
