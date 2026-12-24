//! Agents stay out of the apps a person protected, on every route of the physical iPhone service.

use goat2_contracts::PhoneProtectedApps;

use super::*;

fn apps(added: &[&str], excluded: &[&str]) -> PhoneProtectedApps {
    let set = |ids: &[&str]| ids.iter().map(|id| (*id).to_owned()).collect();
    PhoneProtectedApps {
        added: set(added),
        excluded: set(excluded),
    }
}

fn in_front(bundle: &str) -> ForegroundState {
    ForegroundState {
        bundle_id: Some(bundle.into()),
        locked: false,
        incoming_call_detected: false,
        top_banner_detected: false,
    }
}

const TAP: PhysicalInputCommand = PhysicalInputCommand::Tap { x: 0.5, y: 0.5 };

#[tokio::test]
async fn an_added_app_is_closed_to_agents_and_open_to_the_person() {
    let backend = FakePhysicalIosBackend::new();
    let service = PhysicalIosService::new(backend.clone());
    service.set_control_mode(UDID, true).await.unwrap();
    backend.set_foreground(in_front("com.example.Diary"));
    service.screenshot_png(UDID).await.unwrap();
    let looks = |b: &FakePhysicalIosBackend| {
        let is_look = |c: &&BackendCall| matches!(c, BackendCall::ForegroundState(_));
        b.calls().iter().filter(is_look).count()
    };
    assert_eq!(
        looks(&backend),
        0,
        "without rules a picture costs no extra read"
    );

    service.set_protected_apps(apps(&["com.example.diary"], &[]));
    assert!(!service.block_sensitive_apps());
    let blocked = PhysicalIosError::BlockedBundle;
    assert_eq!(service.screenshot_png(UDID).await.unwrap_err(), blocked);
    let options = ObserveOptions::default;
    assert_eq!(
        service
            .observe_for_agent(UDID, options())
            .await
            .unwrap_err(),
        blocked
    );
    assert_eq!(
        service.send_input(UDID, "agent", TAP).await.unwrap_err(),
        blocked
    );
    service.operator_screenshot(UDID).await.unwrap();
    service.observe(UDID, options()).await.unwrap();

    backend.set_foreground(in_front("com.apple.mobilesafari"));
    assert_eq!(
        service
            .launch_app(UDID, "agent", "COM.example.diary")
            .await
            .unwrap_err(),
        blocked
    );
    service.screenshot_png(UDID).await.unwrap();
    service.observe_for_agent(UDID, options()).await.unwrap();
}

#[tokio::test]
async fn an_app_that_comes_up_during_the_picture_is_not_shown() {
    let backend = FakePhysicalIosBackend::new();
    let service = PhysicalIosService::new(backend.clone());
    service.set_protected_apps(apps(&["com.example.diary"], &[]));
    backend.set_foreground(in_front("com.apple.mobilesafari"));
    let entered = Arc::new(tokio::sync::Notify::new());
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    {
        let mut s = backend.state.lock().unwrap();
        s.shot_entered = Some(entered.clone());
        s.shot_gate = Some(gate.clone());
    }
    let switch = async {
        entered.notified().await;
        backend.set_foreground(in_front("com.example.diary"));
        gate.add_permits(1);
    };
    let (shot, ()) = tokio::join!(service.screenshot_png(UDID), switch);
    assert_eq!(shot.unwrap_err(), PhysicalIosError::BlockedBundle);
}

#[tokio::test]
async fn an_excluded_default_app_opens_while_the_others_stay_closed() {
    let backend = FakePhysicalIosBackend::new();
    let service = PhysicalIosService::new(backend.clone());
    service.set_control_mode(UDID, true).await.unwrap();
    service.set_block_sensitive_apps(true);
    service.set_protected_apps(apps(&[], &["com.kakaobank.channel"]));
    backend.set_foreground(in_front("com.apple.mobilesafari"));
    service
        .launch_app(UDID, "agent", "com.kakaobank.channel")
        .await
        .unwrap();
    for closed in ["com.kakaobank.channel.widget", "com.apple.Passbook"] {
        assert_eq!(
            service.launch_app(UDID, "agent", closed).await.unwrap_err(),
            PhysicalIosError::BlockedBundle,
            "{closed}"
        );
    }
    backend.set_foreground(in_front("com.kakaobank.channel"));
    service.screenshot_png(UDID).await.unwrap();
}
