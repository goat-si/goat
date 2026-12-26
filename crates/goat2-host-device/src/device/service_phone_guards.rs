//! The person's opt-in Phone Use guards (Settings > Devices, owner 2026-12-19): sensitive-app
//! blocking and the Android `FLAG_SECURE` privacy curtain. Both are off by default. The service keeps
//! the persisted choice and hands every change to the phone engine and the shared sidecar daemon.

use super::*;

/// Receives the person's guard choices now and after every change.
pub type PhoneGuardSink = Arc<dyn Fn(&PhoneGuardChoice) + Send + Sync>;

/// The guards as the settings contract names them.
type PhoneGuardChoice = goat2_contracts::DeviceSettings;

/// Applies a configure request's guard choices to the config it will save. A list of protected
/// apps that can not be kept as it was sent is refused, and nothing is saved.
pub(super) fn apply_guard_input(
    cfg: &mut PersistedDeviceConfig,
    input: &DeviceConfigureInput,
) -> Result<(), DeviceError> {
    if let Some(apps) = &input.protected_apps {
        cfg.protected_apps = checked_protected_apps(apps)?;
    }
    if let Some(v) = input.block_sensitive_apps {
        cfg.block_sensitive_apps = v;
    }
    if let Some(v) = input.phone_secure_screen_curtain {
        cfg.phone_secure_screen_curtain = v;
    }
    Ok(())
}

/// The list in the form it is kept in. Leaving out an entry silently would let a person believe
/// that an app is protected, so every entry has to count as it was sent.
#[cfg(feature = "native-rust-ios")]
fn checked_protected_apps(
    apps: &goat2_contracts::PhoneProtectedApps,
) -> Result<goat2_contracts::PhoneProtectedApps, DeviceError> {
    let refuse = |why: String| Err(DeviceError::invalid_input(why));
    let mut kept = goat2_contracts::PhoneProtectedApps::default();
    for (from, to) in [
        (&apps.added, &mut kept.added),
        (&apps.excluded, &mut kept.excluded),
    ] {
        for id in from {
            let Some(id) = goat2_phone::normalize_bundle_id(id) else {
                return refuse(
                    "A protected app needs its bundle or package identifier, such as com.example.app."
                        .to_owned(),
                );
            };
            to.insert(id);
        }
        if to.len() > goat2_phone::MAX_CUSTOM_PROTECTED_APP_ENTRIES {
            return refuse(format!(
                "At most {} apps fit in each list.",
                goat2_phone::MAX_CUSTOM_PROTECTED_APP_ENTRIES
            ));
        }
    }
    if let Some(id) = kept.excluded.intersection(&kept.added).next() {
        return refuse(format!("{id} is both protected and allowed."));
    }
    if let Some(id) = kept
        .excluded
        .iter()
        .find(|id| goat2_phone::is_immutable_protected(id))
    {
        return refuse(format!("{id} is always protected."));
    }
    Ok(kept)
}

#[cfg(not(feature = "native-rust-ios"))]
fn checked_protected_apps(
    _apps: &goat2_contracts::PhoneProtectedApps,
) -> Result<goat2_contracts::PhoneProtectedApps, DeviceError> {
    Err(DeviceError::invalid_input(
        "This build has no Phone Use guards that could follow protected apps.",
    ))
}

#[cfg(feature = "native-rust-ios")]
fn protected_apps_config(choice: &PhoneGuardChoice) -> goat2_phone::ProtectedAppsConfig {
    goat2_phone::ProtectedAppsConfig {
        added: choice.protected_apps.added.clone(),
        excluded: choice.protected_apps.excluded.clone(),
        ..Default::default()
    }
}

/// Whether a configure request can be kept as it was sent.
pub(super) fn check_guard_input(input: &DeviceConfigureInput) -> Result<(), DeviceError> {
    let apps = input.protected_apps.as_ref();
    apps.map_or(Ok(()), |apps| checked_protected_apps(apps).map(drop))
}

/// The saved choices.
pub(super) fn choice_of(cfg: &PersistedDeviceConfig) -> PhoneGuardChoice {
    PhoneGuardChoice {
        block_sensitive_apps: cfg.block_sensitive_apps,
        phone_secure_screen_curtain: cfg.phone_secure_screen_curtain,
        protected_apps: cfg.protected_apps.clone(),
    }
}

/// The list for the device state, which leaves an empty one out.
pub(super) fn shown(
    apps: &goat2_contracts::PhoneProtectedApps,
) -> Option<goat2_contracts::PhoneProtectedApps> {
    (!apps.is_empty()).then(|| apps.clone())
}

/// The current choice and who follows it.
#[derive(Default)]
pub(super) struct PhoneGuardState {
    /// Held while the followers are told, so they see every change in order.
    sinks: StdMutex<Vec<PhoneGuardSink>>,
    choice: StdRwLock<PhoneGuardChoice>,
}

impl PhoneGuardState {
    pub(super) fn new(choice: PhoneGuardChoice) -> Self {
        Self {
            sinks: StdMutex::default(),
            choice: StdRwLock::new(choice),
        }
    }

    fn load(&self) -> PhoneGuardChoice {
        self.choice
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    /// Whether there is any app that agents have to stay out of.
    pub(super) fn has_app_rules(&self) -> bool {
        let choice = self.load();
        choice.block_sensitive_apps || !choice.protected_apps.added.is_empty()
    }

    /// Whether agents have to stay out of this app.
    #[cfg(feature = "native-rust-ios")]
    pub(super) fn denies(&self, app: &str) -> bool {
        let choice = self.load();
        let toggles = goat2_phone::PhoneGuardToggles::new(choice.block_sensitive_apps, false);
        toggles.set_protected_apps(protected_apps_config(&choice));
        goat2_phone::DenylistPolicyGuard::default_sensitive()
            .gated_by(Arc::new(toggles))
            .is_denied(app)
    }

    #[cfg(not(feature = "native-rust-ios"))]
    pub(super) fn denies(&self, app: &str) -> bool {
        self.load().block_sensitive_apps && crate::physical_ios::is_bundle_blocked(app, &[])
    }

    fn change(&self, edit: impl FnOnce(&mut PhoneGuardChoice)) {
        let sinks = self.sinks.lock().unwrap_or_else(|p| p.into_inner());
        let choice = {
            let mut choice = self.choice.write().unwrap_or_else(|p| p.into_inner());
            edit(&mut choice);
            choice.clone()
        };
        for sink in sinks.iter() {
            sink(&choice);
        }
    }
}

impl DeviceService {
    /// Hands a saved config's guard choices to their followers and returns them for the state.
    pub(super) fn apply_phone_guards(&self, cfg: &PersistedDeviceConfig) -> PhoneGuardChoice {
        let choice = choice_of(cfg);
        self.phone_guards.change(|now| *now = choice.clone());
        if let Some(phys) = self.built_physical_ios() {
            phys.set_block_sensitive_apps(choice.block_sensitive_apps);
            phys.set_protected_apps(choice.protected_apps.clone());
        }
        choice
    }

    fn built_physical_ios(&self) -> Option<Arc<crate::physical_ios::PhysicalIosService>> {
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .physical_ios
            .clone()
    }

    /// Whether a configure request can be kept, before any part of it is saved.
    pub fn check_configure(&self, input: &DeviceConfigureInput) -> Result<(), DeviceError> {
        check_guard_input(input)
    }

    pub fn block_sensitive_apps(&self) -> bool {
        self.phone_guards.load().block_sensitive_apps
    }

    pub fn set_block_sensitive_apps(&self, enabled: bool) {
        self.phone_guards
            .change(|choice| choice.block_sensitive_apps = enabled);
        if let Some(phys) = self.built_physical_ios() {
            phys.set_block_sensitive_apps(enabled);
        }
    }

    /// The person's own additions to and exclusions from the protected apps.
    pub fn protected_apps(&self) -> goat2_contracts::PhoneProtectedApps {
        self.phone_guards.load().protected_apps
    }

    /// Whether Phone Use keeps the privacy curtain on Android `FLAG_SECURE` screens (opt-in).
    pub fn phone_secure_screen_curtain(&self) -> bool {
        self.phone_guards.load().phone_secure_screen_curtain
    }

    pub fn set_phone_secure_screen_curtain(&self, enabled: bool) {
        self.phone_guards
            .change(|choice| choice.phone_secure_screen_curtain = enabled);
    }

    /// Adds a follower of the person's Phone Use guard choice; it gets the current values at once.
    pub fn attach_phone_guard_sink(&self, sink: PhoneGuardSink) {
        let mut sinks = self
            .phone_guards
            .sinks
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        sink(&self.phone_guards.load());
        sinks.push(sink);
    }

    /// Makes the phone adapter's (or shared sidecar daemon's) guard toggles follow the person.
    #[cfg(feature = "native-rust-ios")]
    pub fn follow_phone_guards(&self, toggles: Arc<goat2_phone::PhoneGuardToggles>) {
        self.attach_phone_guard_sink(Arc::new(move |choice| {
            toggles.set_block_sensitive_apps(choice.block_sensitive_apps);
            toggles.set_secure_screen_curtain(choice.phone_secure_screen_curtain);
            toggles.set_protected_apps(protected_apps_config(choice));
        }));
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    #[tokio::test]
    async fn guard_choices_default_off_reach_followers_and_persist() {
        let tmp = tempfile::tempdir().unwrap();
        let svc = DeviceService::new(tmp.path().to_path_buf(), "tok".to_owned());
        let seen: Arc<Mutex<Vec<(bool, bool)>>> = Arc::default();
        let sink_seen = Arc::clone(&seen);
        svc.attach_phone_guard_sink(Arc::new(move |g| {
            sink_seen
                .lock()
                .unwrap()
                .push((g.block_sensitive_apps, g.phone_secure_screen_curtain))
        }));
        assert!(!svc.block_sensitive_apps() && !svc.phone_secure_screen_curtain());
        assert!(!svc.state().await.phone_secure_screen_curtain);
        let opted_in = svc
            .configure(DeviceConfigureInput {
                phone_secure_screen_curtain: Some(true),
                block_sensitive_apps: Some(true),
                ..Default::default()
            })
            .await
            .unwrap();
        assert!(opted_in.phone_secure_screen_curtain && opted_in.block_sensitive_apps);
        assert_eq!(seen.lock().unwrap().first(), Some(&(false, false)));
        assert_eq!(seen.lock().unwrap().last(), Some(&(true, true)));

        // The choice survives a restart and a new follower gets it at once.
        let reloaded = DeviceService::new(tmp.path().to_path_buf(), "tok".to_owned());
        let again: Arc<Mutex<Vec<(bool, bool)>>> = Arc::default();
        let sink_again = Arc::clone(&again);
        reloaded.attach_phone_guard_sink(Arc::new(move |g| {
            sink_again
                .lock()
                .unwrap()
                .push((g.block_sensitive_apps, g.phone_secure_screen_curtain))
        }));
        assert_eq!(*again.lock().unwrap(), vec![(true, true)]);
        reloaded
            .configure(DeviceConfigureInput {
                phone_secure_screen_curtain: Some(false),
                ..Default::default()
            })
            .await
            .unwrap();
        assert_eq!(again.lock().unwrap().last(), Some(&(true, false)));
    }

    fn apps(added: &[&str], excluded: &[&str]) -> goat2_contracts::PhoneProtectedApps {
        let set = |ids: &[&str]| ids.iter().map(|id| (*id).to_owned()).collect();
        goat2_contracts::PhoneProtectedApps {
            added: set(added),
            excluded: set(excluded),
        }
    }

    #[cfg(feature = "native-rust-ios")]
    #[tokio::test]
    async fn protected_apps_are_saved_shown_and_followed_live() {
        let tmp = tempfile::tempdir().unwrap();
        let svc = DeviceService::new(tmp.path().to_path_buf(), "tok".to_owned());
        let toggles = Arc::new(goat2_phone::PhoneGuardToggles::default());
        svc.follow_phone_guards(Arc::clone(&toggles));
        let guard = goat2_phone::DenylistPolicyGuard::default_sensitive().gated_by(toggles);
        assert!(!guard.is_denied("com.example.diary"));
        assert!(svc.state().await.protected_apps.is_none());

        let state = svc
            .configure(DeviceConfigureInput {
                block_sensitive_apps: Some(true),
                protected_apps: Some(apps(&["Com.Example.Diary"], &["com.kakaobank.channel"])),
                ..Default::default()
            })
            .await
            .unwrap();
        let kept = apps(&["com.example.diary"], &["com.kakaobank.channel"]);
        assert_eq!(state.protected_apps, Some(kept.clone()));
        assert!(guard.is_denied("com.example.diary"));
        assert!(
            !guard.is_denied("com.kakaobank.channel"),
            "allowed by the person"
        );
        assert!(guard.is_denied("com.1password.1password"), "never allowed");

        // A request about something else keeps the list, and it survives a restart.
        svc.configure(DeviceConfigureInput {
            block_sensitive_apps: Some(false),
            ..Default::default()
        })
        .await
        .unwrap();
        assert!(
            guard.is_denied("com.example.diary"),
            "added apps need no switch"
        );
        let reloaded = DeviceService::new(tmp.path().to_path_buf(), "tok".to_owned());
        assert_eq!(reloaded.protected_apps(), kept);
        assert_eq!(reloaded.state().await.protected_apps, Some(kept));

        svc.configure(DeviceConfigureInput {
            protected_apps: Some(apps(&[], &[])),
            ..Default::default()
        })
        .await
        .unwrap();
        assert!(!guard.is_denied("com.example.diary"));
    }

    /// Red before: the picture tool of an agent did not ask what an Android phone showed.
    #[cfg(feature = "native-rust-ios")]
    #[tokio::test]
    async fn an_agent_gets_no_picture_of_an_android_phone_that_does_not_name_its_app() {
        use super::super::test_support::{FakeDeviceHost, FakeHubDevice, enable_device_support};
        // Not "goat-dev": that becomes emulator-5554, which adb reaches where an emulator runs.
        let phone = FakeHubDevice::android("no-such-phone", "no-such-phone");
        let fake = FakeDeviceHost::with_android(vec![phone]);
        let tmp = tempfile::tempdir().unwrap();
        let svc =
            DeviceService::with_host(tmp.path().to_path_buf(), "ui-tok".to_owned(), fake.clone());
        enable_device_support(&svc, true).await;
        svc.open(DeviceOpenInput {
            thread_id: "t-guard".to_owned(),
            host_id: None,
            device_id: "no-such-phone".to_owned(),
            platform: DevicePlatform::Android,
            boot: Some(true),
        })
        .await
        .unwrap();
        let shot = svc.screenshot_for_agent(None, "no-such-phone").await;
        assert!(shot.is_ok(), "no rules, no check");
        svc.configure(DeviceConfigureInput {
            protected_apps: Some(apps(&["com.example.diary"], &[])),
            ..Default::default()
        })
        .await
        .unwrap();
        // The fake phone is not on adb, so nothing says what it shows.
        let refused = svc.screenshot_for_agent(None, "no-such-phone").await;
        let refused = refused.unwrap_err();
        assert!(
            format!("{refused:?}").contains("foreground_unknown"),
            "{refused:?}"
        );
        svc.screenshot(None, "no-such-phone").await.unwrap();
        assert!(svc.phone_guards.denies("com.example.diary"));
        assert!(!svc.phone_guards.denies("com.kakaobank.channel"));
        svc.set_block_sensitive_apps(true);
        assert!(svc.phone_guards.denies("com.kakaobank.channel"));
    }

    #[cfg(feature = "native-rust-ios")]
    #[tokio::test]
    async fn a_list_that_can_not_be_kept_as_sent_changes_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let svc = DeviceService::new(tmp.path().to_path_buf(), "tok".to_owned());
        let good = apps(&["com.example.diary"], &[]);
        svc.configure(DeviceConfigureInput {
            protected_apps: Some(good.clone()),
            ..Default::default()
        })
        .await
        .unwrap();
        let many: Vec<String> = (0..=goat2_phone::MAX_CUSTOM_PROTECTED_APP_ENTRIES)
            .map(|i| format!("com.example.app{i}"))
            .collect();
        let many: Vec<&str> = many.iter().map(String::as_str).collect();
        for bad in [
            apps(&["KakaoTalk"], &[]),
            apps(&[""], &[]),
            apps(&[], &["com.1password.1password"]),
            apps(&["com.example.a"], &["COM.example.A"]),
            apps(&many, &[]),
        ] {
            let err = svc
                .configure(DeviceConfigureInput {
                    block_sensitive_apps: Some(true),
                    protected_apps: Some(bad),
                    ..Default::default()
                })
                .await
                .unwrap_err();
            assert_eq!(err.code, "invalid_input", "{}", err.message);
            assert_eq!(svc.protected_apps(), good);
            assert!(
                !svc.block_sensitive_apps(),
                "nothing of the request is saved"
            );
        }
    }

    #[cfg(feature = "native-rust-ios")]
    #[test]
    fn follow_phone_guards_drives_the_sidecar_toggles() {
        let tmp = tempfile::tempdir().unwrap();
        let svc = DeviceService::new(tmp.path().to_path_buf(), "tok".to_owned());
        let toggles = Arc::new(goat2_phone::PhoneGuardToggles::new(true, true));
        svc.follow_phone_guards(Arc::clone(&toggles));
        assert!(!toggles.block_sensitive_apps() && !toggles.secure_screen_curtain());
        assert_eq!(
            toggles.serve_args(),
            vec![
                goat2_phone::ALLOW_SENSITIVE_APPS_ARG,
                goat2_phone::ALLOW_FLAG_SECURE_ARG
            ]
        );
        svc.set_block_sensitive_apps(true);
        assert!(toggles.block_sensitive_apps());
        assert_eq!(
            toggles.serve_args(),
            vec![goat2_phone::ALLOW_FLAG_SECURE_ARG]
        );
        svc.set_phone_secure_screen_curtain(true);
        assert!(toggles.secure_screen_curtain() && toggles.serve_args().is_empty());
    }
}
