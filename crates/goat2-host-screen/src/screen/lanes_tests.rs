use super::*;

fn soon() -> tokio::time::Instant {
    tokio::time::Instant::now() + Duration::from_secs(60)
}

#[test]
fn only_input_takes_a_surface_and_stopping_never_does() {
    for (method, tab, surface) in [
        ("click", false, Some(Surface::Desktop)),
        ("launch_app", false, Some(Surface::Desktop)),
        ("bring_to_front", false, Some(Surface::Desktop)),
        ("click", true, Some(Surface::Browser)),
        ("navigate_tab", true, Some(Surface::Browser)),
        ("phone_tap", false, Some(Surface::Phone)),
        ("list_apps", false, None),
        ("get_window_state", false, None),
        ("screenshot", false, None),
        ("screenshot", true, None),
        ("phone_observe", false, None),
        ("end_foreground", false, None),
        ("phone_emergency_stop", false, None),
        ("phone_release_control", false, None),
        ("phone_release_hid", false, None),
        ("cursor_state", false, None),
    ] {
        assert_eq!(input_surface(method, tab), surface, "{method} tab={tab}");
    }
}

#[tokio::test(start_paused = true)]
async fn surfaces_do_not_wait_for_each_other_and_a_cell_keeps_its_own() {
    let lanes = Arc::new(ScreenLanes::default());
    let one = CellLanes::new(lanes.clone(), SCREEN_WAIT);
    let two = CellLanes::new(lanes, SCREEN_WAIT);
    assert!(one.enter(Surface::Desktop, soon()).await);
    assert!(one.enter(Surface::Desktop, soon()).await, "already its own");
    assert!(two.enter(Surface::Browser, soon()).await);
    assert!(two.enter(Surface::Phone, soon()).await);
    assert_eq!((one.waited_ms(), two.waited_ms()), (0, 0));
    drop(one);
    assert!(two.enter(Surface::Desktop, soon()).await, "free again");
}

#[tokio::test(start_paused = true)]
async fn a_wait_ends_after_ten_seconds_or_at_the_cells_deadline() {
    let lanes = Arc::new(ScreenLanes::default());
    let holder = CellLanes::new(lanes.clone(), SCREEN_WAIT);
    assert!(holder.enter(Surface::Desktop, soon()).await);
    let waiter = CellLanes::new(lanes.clone(), SCREEN_WAIT);
    let began = tokio::time::Instant::now();
    assert!(!waiter.enter(Surface::Desktop, soon()).await);
    assert_eq!(began.elapsed().as_secs(), 10);
    assert!((10_000..10_100).contains(&waiter.waited_ms()));

    let late = CellLanes::new(lanes, SCREEN_WAIT);
    let began = tokio::time::Instant::now();
    let deadline = began + Duration::from_secs(2);
    assert!(!late.enter(Surface::Desktop, deadline).await);
    assert_eq!(began.elapsed().as_secs(), 2);
}

#[tokio::test(start_paused = true)]
async fn two_cells_that_want_each_others_surface_both_end() {
    let lanes = Arc::new(ScreenLanes::default());
    let one = CellLanes::new(lanes.clone(), SCREEN_WAIT);
    let two = CellLanes::new(lanes, SCREEN_WAIT);
    assert!(one.enter(Surface::Desktop, soon()).await);
    assert!(two.enter(Surface::Browser, soon()).await);
    let answers = tokio::join!(
        one.enter(Surface::Browser, soon()),
        two.enter(Surface::Desktop, soon())
    );
    assert_eq!(answers, (false, false));
}
