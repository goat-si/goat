use super::*;

#[tokio::test]
async fn physical_tap_uses_contact_id_1_dwells_and_lifts_even_on_caller_cancel() {
    let driver = ContractPhoneDriver::new(NATIVE_UDID);
    let backend = Arc::new(
        NativeRustIosBackend::with_driver(driver.descriptor.clone(), driver.clone()).await,
    );
    let unobserved = backend
        .send_input(
            NATIVE_UDID,
            PhysicalInputCommand::Tap { x: 0.5, y: 0.5 },
            1,
            Orientation::Portrait,
        )
        .await;
    assert_eq!(unobserved.err().map(|e| e.code()), Some("forbidden"));
    assert!(
        driver.live_events().is_empty(),
        "nothing reached the device"
    );
    backend
        .observe(NATIVE_UDID, ObserveOptions::default())
        .await
        .unwrap();

    let started = std::time::Instant::now();
    backend
        .send_input(
            NATIVE_UDID,
            PhysicalInputCommand::Tap { x: 0.5, y: 0.5 },
            1,
            Orientation::Portrait,
        )
        .await
        .unwrap();
    let elapsed = started.elapsed();
    assert!(
        elapsed >= std::time::Duration::from_millis(75),
        "physical tap must dwell before lifting (elapsed={elapsed:?})"
    );
    let events = driver.live_events();
    assert_eq!(events.len(), 2, "touch begin + touch end");
    assert!(matches!(
        events[0],
        LiveInputEvent::TouchBegin { contact_id: 1, .. }
    ));
    assert!(matches!(
        events[1],
        LiveInputEvent::TouchEnd { contact_id: 1, .. }
    ));

    let cancel_backend = Arc::clone(&backend);
    let tap_handle = tokio::spawn(async move {
        cancel_backend
            .send_input(
                NATIVE_UDID,
                PhysicalInputCommand::Tap { x: 0.25, y: 0.25 },
                1,
                Orientation::Portrait,
            )
            .await
    });
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    tap_handle.abort();
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(1);
    while driver.live_events().len() < 4 && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let after_cancel = driver.live_events();
    assert_eq!(
        after_cancel.len(),
        4,
        "spawned lift task must still deliver TouchEnd after caller cancellation"
    );
    assert!(matches!(
        after_cancel[2],
        LiveInputEvent::TouchBegin { contact_id: 1, .. }
    ));
    assert!(matches!(
        after_cancel[3],
        LiveInputEvent::TouchEnd { contact_id: 1, .. }
    ));
}
