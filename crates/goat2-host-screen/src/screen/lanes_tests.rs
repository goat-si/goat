use super::*;

fn soon() -> tokio::time::Instant {
    tokio::time::Instant::now() + Duration::from_secs(60)
}

fn tab(id: &str) -> Surface {
    Surface::Tab(TabLane::of(id))
}

#[test]
fn only_input_takes_a_surface_and_stopping_never_does() {
    for (method, on_tab, surface) in [
        ("click", false, Some(Surface::Desktop)),
        ("launch_app", false, Some(Surface::Desktop)),
        ("bring_to_front", false, Some(Surface::Desktop)),
        ("click", true, Some(tab("tab-1"))),
        ("navigate_tab", true, Some(tab("tab-1"))),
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
        let named = || Some(TabLane::of("tab-1"));
        assert_eq!(
            input_surface(method, on_tab, named),
            surface,
            "{method} tab={on_tab}"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn surfaces_do_not_wait_for_each_other_and_a_cell_keeps_its_own() {
    let lanes = Arc::new(ScreenLanes::default());
    let one = CellLanes::new(lanes.clone(), SCREEN_WAIT);
    let two = CellLanes::new(lanes, SCREEN_WAIT);
    assert!(one.enter(Surface::Desktop, soon()).await);
    assert!(one.enter(Surface::Desktop, soon()).await, "already its own");
    assert!(two.enter(tab("tab-1"), soon()).await);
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
    assert!(two.enter(tab("tab-1"), soon()).await);
    let answers = tokio::join!(
        one.enter(tab("tab-1"), soon()),
        two.enter(Surface::Desktop, soon())
    );
    assert_eq!(answers, (false, false));
}

#[tokio::test(start_paused = true)]
async fn a_tab_has_one_cell_at_a_time_and_leaves_nothing_behind() {
    let lanes = Arc::new(ScreenLanes::default());
    let one = CellLanes::new(lanes.clone(), SCREEN_WAIT);
    let two = CellLanes::new(lanes.clone(), SCREEN_WAIT);
    assert!(one.enter(tab("chrome:work:42"), soon()).await);
    assert!(two.enter(tab("tab-1"), soon()).await, "another tab is free");

    // The same Chrome tab by its bare number: it waits, and gets the tab as soon as it is given up.
    {
        let mut waiting = std::pin::pin!(two.enter(tab("42"), soon()));
        assert!(futures_util::poll!(waiting.as_mut()).is_pending());
        one.leave(&tab("chrome:work:42"));
        assert!(waiting.await);
    }
    assert!(!one.enter(tab("chrome:42"), soon()).await);

    drop((one, two));
    let next = CellLanes::new(lanes.clone(), SCREEN_WAIT);
    assert!(next.enter(tab("tab-2"), soon()).await);
    assert_eq!(lanes.tabs.locked().len(), 1, "only the tab in use");
}

#[test]
fn two_threads_work_in_their_own_pages_of_an_app_at_once() {
    let tabs = Mutex::default();
    let claimed = |tab_id: &str, thread: &str| {
        let frame = json!({"method": "claim_external_tab", "args": [{"engine": "builtin", "tabId": tab_id}]});
        crate::screen::tabs::named_tab(&frame, thread, &tabs).expect("a tab")
    };
    let app = "app:goat-canvas";
    assert_ne!(claimed(app, "thr_1"), claimed(app, "thr_2"));
    assert_eq!(claimed(app, "thr_1"), claimed(app, "thr_1"));
    // The desktop answers with the long id, and a batch has one turn in the page by either.
    let long = json!(["env", "thr_1", null, app]).to_string();
    assert_eq!(claimed(&long, "thr_1"), claimed(app, "thr_1"));
    assert_eq!(claimed("tab-1", "thr_1"), claimed("tab-1", "thr_2"));
}
