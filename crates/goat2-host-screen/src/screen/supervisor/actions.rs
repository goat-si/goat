//! Action and target summary accounting for [`super::CellActions`].

use super::*;

impl CellActions {
    fn push_step(&mut self, verb: &'static str) {
        self.action_count = self.action_count.saturating_add(1);
        if self.steps.len() < MAX_CELL_STEPS {
            self.steps.push(verb.to_owned());
        }
    }

    pub(crate) fn note_tab_open(&mut self) {
        self.open = true;
    }

    pub(in crate::screen) fn note_tab(&mut self, method: crate::screen::tabs::TabMethod) {
        use crate::screen::tabs::TabMethod::*;
        if matches!(method, FillSecret | FillLogin | FillCard | FillOneTimeCode) {
            self.secret_fill = true;
        }
        match method {
            Open | Navigate | Reload => self.open = true,
            Back | Forward | Click | RightClick | Hover | TypeText | PressKey | Scroll
            | SetValue | Drag | SelectText | Select | Dialog | Upload | Evaluate | FillSecret
            | FillLogin | FillCard | FillOneTimeCode | WriteSiteNote | Emulate | Route
            | Unroute | ClearStorage | ImportState | Batch => {
                self.input = true;
            }
            Close | Observe | Logs | Screenshot | VerifyState | WaitFor | ListTabs | SelectTab
            | Claim | ClaimExternalTab | Keep | Status | ReadPage | Fetch | ReadSiteNote
            | Network | WsFrames | Analyze | WaitForFunction | DomSettle | Pdf | ExportHar
            | ExportState => {}
        }
        let verb = match method {
            Open => "openTab",
            Navigate => "navigate",
            Back => "back",
            Forward => "forward",
            Close => "closeTab",
            Observe => "observe",
            Logs => "logs",
            ListTabs => "listTabs",
            SelectTab => "selectTab",
            Claim => "claim",
            ClaimExternalTab => "claimTab",
            Keep => "keep",
            Reload => "reload",
            Status => "status",
            ReadPage => "readPage",
            Select => "select",
            Evaluate => "evaluate",
            Dialog => "dialog",
            Upload => "upload",
            Screenshot => "screenshot",
            Click => "click",
            RightClick => "rightClick",
            Hover => "hover",
            TypeText => "typeText",
            PressKey => "pressKey",
            Scroll => "scroll",
            SetValue => "setValue",
            Drag => "drag",
            SelectText => "selectText",
            VerifyState => "verify",
            WaitFor => "waitFor",
            Fetch => "fetch",
            Emulate => "emulate",
            Network => "network",
            WsFrames => "wsFrames",
            Analyze => "analyze",
            WaitForFunction => "waitForFunction",
            DomSettle => "domSettle",
            Pdf => "pdf",
            ExportHar => "exportHar",
            Route => "route",
            Unroute => "unroute",
            ClearStorage => "clearStorage",
            ExportState => "exportState",
            ImportState => "importState",
            FillSecret => "fillSecret",
            FillLogin => "fillLogin",
            FillCard => "fillCard",
            FillOneTimeCode => "fillOneTimeCode",
            ReadSiteNote => "readSiteNote",
            WriteSiteNote => "writeSiteNote",
            Batch => "batch",
        };
        self.push_step(verb);
    }

    pub(crate) fn note_app(&mut self, method: crate::screen::app_port::AppMethod) {
        use crate::screen::app_port::AppMethod::*;
        if matches!(method, FillSecret | FillLogin) {
            self.secret_fill = true;
        }
        match method {
            LaunchApp => self.launch = true,
            Click | RightClick | Hover | Drag | Scroll | TypeText | FillSecret | FillLogin
            | PressKey | SetValue | SelectText | InvokeMenu | SelectOption => self.input = true,
            ListApps | ListWindows | ListMenuBarExtras | BindApp | BringToFront | EndForeground
            | GetWindowState | GetAccessibilityTree | VerifyState | Screenshot | FindText
            | WaitFor => {}
        }
        let verb = match method {
            ListApps => "listApps",
            ListWindows => "listWindows",
            ListMenuBarExtras => "listMenuBarExtras",
            BindApp => "bindApp",
            LaunchApp => "launchApp",
            BringToFront => "bringToFront",
            EndForeground => "endForeground",
            GetWindowState => "getWindowState",
            GetAccessibilityTree => "getAccessibilityTree",
            VerifyState => "verify",
            Screenshot => "screenshot",
            Click => "click",
            RightClick => "rightClick",
            Hover => "hover",
            Drag => "drag",
            Scroll => "scroll",
            TypeText => "typeText",
            FillSecret => "fillSecret",
            FillLogin => "fillLogin",
            PressKey => "pressKey",
            SetValue => "setValue",
            SelectText => "selectText",
            InvokeMenu => "invokeMenu",
            SelectOption => "selectOption",
            FindText => "findText",
            WaitFor => "waitFor",
        };
        self.push_step(verb);
    }

    pub(crate) fn note_phone(&mut self, method: crate::screen::phone_port::PhoneMethod) {
        use crate::screen::phone_port::PhoneMethod::*;
        if matches!(method, PhoneFillSecret | PhoneFillLogin) {
            self.secret_fill = true;
        }
        match method {
            PhoneOpenApp | PhoneOpenUrl => self.launch = true,
            PhoneTap
            | PhoneType
            | PhoneSwipe
            | PhoneScrollUntilVisible
            | PhonePinch
            | PhoneRotate
            | PhonePress
            | PhonePressKey
            | PhoneFillSecret
            | PhoneFillLogin
            | PhoneClipboard
            | PhoneDnd
            | PhoneVoiceover
            | PhoneFiles
            | PhoneBatch => self.input = true,
            PhoneBind | PhoneDescribe | PhoneObserve | PhoneClaimControl | PhoneReleaseControl
            | PhoneEmergencyStop | PhoneWaitFor | PhoneWaitGone | PhoneWaitStable
            | PhoneReleaseHid | PhoneWaitAuth | PhoneListApps | PhoneAssert | PhoneSyslog
            | PhoneRecord => {}
        }
        let verb = match method {
            PhoneBind => "phoneBind",
            PhoneDescribe => "phoneDescribe",
            PhoneObserve => "phoneObserve",
            PhoneTap => "phoneTap",
            PhoneType => "phoneType",
            PhoneSwipe => "phoneSwipe",
            PhoneScrollUntilVisible => "phoneScrollUntilVisible",
            PhonePinch => "phonePinch",
            PhoneRotate => "phoneRotate",
            PhonePress => "phonePress",
            PhoneOpenApp => "phoneOpenApp",
            PhoneOpenUrl => "phoneOpenUrl",
            PhoneClipboard => "phoneClipboard",
            PhoneFillSecret => "phoneFillSecret",
            PhoneFillLogin => "phoneFillLogin",
            PhoneClaimControl => "phoneClaimControl",
            PhoneReleaseControl => "phoneReleaseControl",
            PhoneEmergencyStop => "phoneEmergencyStop",
            PhonePressKey => "phonePressKey",
            PhoneWaitFor => "phoneWaitFor",
            PhoneWaitGone => "phoneWaitGone",
            PhoneWaitStable => "phoneWaitStable",
            PhoneReleaseHid => "phoneReleaseHid",
            PhoneWaitAuth => "phoneWaitAuth",
            PhoneBatch => "phoneBatch",
            PhoneListApps => "phoneListApps",
            PhoneAssert => "phoneAssert",
            PhoneSyslog => "phoneSyslog",
            PhoneRecord => "phoneRecord",
            PhoneDnd => "phoneDnd",
            PhoneVoiceover => "phoneVoiceover",
            PhoneFiles => "phoneFiles",
        };
        self.push_step(verb);
    }

    pub(crate) fn note_phone_launch(&mut self) {
        self.launch = true;
    }

    pub(crate) fn note_app_target(&mut self, app_name: Option<&str>, bundle_id: Option<&str>) {
        const APP_NAME_MAX: usize = 40;
        let bundle_id = clean_bundle_id(bundle_id);
        let Some(raw_label) = goat2_contracts::validate_safe_cell_title_str(app_name) else {
            return;
        };
        let label: String = raw_label.chars().take(APP_NAME_MAX).collect();
        let label = label.trim().to_owned();
        if label.is_empty() {
            return;
        }
        if self
            .targets
            .iter()
            .any(|t| t.kind == "app" && t.label == label && t.bundle_id == bundle_id)
        {
            return;
        }
        if self.targets.len() >= MAX_CELL_TARGETS {
            return;
        }
        self.targets.push(goat2_contracts::ScreenTargetLabel {
            kind: "app".to_owned(),
            label,
            bundle_id,
            tab_id: None,
            icon_hash: None,
            extra: std::collections::BTreeMap::new(),
        });
    }

    pub(crate) fn note_phone_target(
        &mut self,
        device_label: Option<&str>,
        bundle_id: Option<&str>,
    ) {
        const PHONE_LABEL_MAX: usize = 40;
        fn safe_phone_app_display_name(bundle_id: &str) -> Option<&'static str> {
            match bundle_id.trim() {
                "com.apple.Preferences" | "com.android.settings" => Some("Settings"),
                "com.apple.mobilesafari" => Some("Safari"),
                "com.android.chrome" => Some("Chrome"),
                "com.apple.MobileSMS" | "com.google.android.apps.messaging" => Some("Messages"),
                "com.apple.mobilenotes" => Some("Notes"),
                "com.apple.mobilecal" | "com.google.android.calendar" => Some("Calendar"),
                "com.apple.mobilemail" | "com.google.android.gm" => Some("Mail"),
                "com.apple.AppStore" | "com.android.vending" => Some("App Store"),
                "com.apple.mobileslideshow" | "com.google.android.apps.photos" => Some("Photos"),
                "com.apple.Maps" | "com.google.android.apps.maps" => Some("Maps"),
                "com.apple.springboard" => Some("Home Screen"),
                _ => None,
            }
        }
        let bundle_id = clean_bundle_id(bundle_id);
        let app_name = bundle_id.as_deref().and_then(safe_phone_app_display_name);
        let base_device = device_label
            .and_then(|raw| goat2_contracts::validate_safe_cell_title_str(Some(raw)))
            .filter(|s| !s.contains(['/', '\\']))
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        let raw_combined = match (base_device.as_deref(), app_name) {
            (Some(dev), Some(app)) if !dev.eq_ignore_ascii_case(app) => format!("{dev} · {app}"),
            (Some(dev), _) => dev.to_owned(),
            (None, Some(app)) => app.to_owned(),
            (None, None) => return,
        };
        let label: String = raw_combined.chars().take(PHONE_LABEL_MAX).collect();
        let label = label.trim().trim_end_matches('·').trim().to_owned();
        if label.is_empty() || label.contains(['/', '\\']) {
            return;
        }
        let matches_device = |existing_label: &str| -> bool {
            if existing_label == label {
                return true;
            }
            let Some(dev) = base_device.as_deref() else {
                return false;
            };
            let dev_prefix: String = dev.chars().take(PHONE_LABEL_MAX).collect();
            let dev_prefix = dev_prefix.trim();
            existing_label == dev_prefix
                || existing_label
                    .strip_prefix(dev_prefix)
                    .is_some_and(|rest| rest.starts_with(" · "))
        };
        if let Some(existing) = self
            .targets
            .iter_mut()
            .find(|t| t.kind == "phone" && matches_device(&t.label))
        {
            if app_name.is_some() || !existing.label.contains(" · ") {
                existing.label = label;
            }
            if bundle_id.is_some() {
                existing.bundle_id = bundle_id;
            }
            return;
        }
        if self.targets.len() >= MAX_CELL_TARGETS {
            return;
        }
        self.targets.push(goat2_contracts::ScreenTargetLabel {
            kind: "phone".to_owned(),
            label,
            bundle_id,
            tab_id: None,
            icon_hash: None,
            extra: std::collections::BTreeMap::new(),
        });
    }

    pub(crate) fn note_tab_url(
        &mut self,
        raw_url: &str,
        raw_tab_id: Option<&str>,
        icon_hash: Option<String>,
    ) {
        let Ok(parsed) = url::Url::parse(raw_url.trim()) else {
            return;
        };
        if !matches!(parsed.scheme(), "http" | "https") {
            return;
        }
        let Some(host) = parsed.host() else {
            return;
        };
        let origin = safe_http_origin(raw_url);
        let clean_hash =
            icon_hash.filter(|h| goat2_contracts::tool_output_meta::is_valid_surface_icon_hash(h));
        let label = match host {
            url::Host::Ipv4(ip) if ip.is_loopback() => "localhost".to_owned(),
            url::Host::Ipv6(ip) if ip.is_loopback() => "localhost".to_owned(),
            url::Host::Ipv4(_) | url::Host::Ipv6(_) => "web page".to_owned(),
            url::Host::Domain(domain) => {
                let d = domain.trim_end_matches('.').to_ascii_lowercase();
                if d == "localhost" || d.ends_with(".localhost") {
                    "localhost".to_owned()
                } else {
                    let parts: Vec<&str> = d.split('.').filter(|p| !p.is_empty()).collect();
                    if parts.len() < 2 {
                        "web page".to_owned()
                    } else {
                        const TLDS: &[&str] = &[
                            "com", "org", "net", "io", "dev", "app", "ai", "co", "me", "xyz",
                            "info", "edu", "gov", "de", "fr", "nl", "ch", "se", "no", "fi", "dk",
                            "it", "es", "pl", "cz", "ca", "us", "eu",
                        ];
                        if TLDS.contains(&parts[parts.len() - 1]) {
                            format!("{}.{}", parts[parts.len() - 2], parts[parts.len() - 1])
                        } else {
                            "web page".to_owned()
                        }
                    }
                }
            }
        };
        let Some(label) = goat2_contracts::validate_safe_cell_title_str(Some(&label)) else {
            return;
        };
        let tab_id = clean_tab_id(raw_tab_id);
        if let Some(ref id) = tab_id {
            if let Some(idx) = self
                .targets
                .iter()
                .position(|t| t.kind == "tab" && t.tab_id.as_deref() == Some(id.as_str()))
            {
                let same_origin = origin.is_some()
                    && self.tab_origins.get(&idx).map(String::as_str) == origin.as_deref();
                let existing = &mut self.targets[idx];
                existing.label = label;
                if same_origin {
                    if clean_hash.is_some() {
                        existing.icon_hash = clean_hash;
                    }
                } else {
                    existing.icon_hash = clean_hash;
                    if let Some(next_origin) = origin {
                        self.tab_origins.insert(idx, next_origin);
                    } else {
                        self.tab_origins.remove(&idx);
                    }
                }
                return;
            }
        } else if let Some(idx) = self.targets.iter().position(|t| {
            t.kind == "tab" && t.label == label && t.bundle_id.is_none() && t.tab_id.is_none()
        }) {
            let same_origin = origin.is_some()
                && self.tab_origins.get(&idx).map(String::as_str) == origin.as_deref();
            if same_origin && clean_hash.is_some() {
                self.targets[idx].icon_hash = clean_hash;
            }
            return;
        }
        if self.targets.len() >= MAX_CELL_TARGETS {
            return;
        }
        let idx = self.targets.len();
        self.targets.push(goat2_contracts::ScreenTargetLabel {
            kind: "tab".to_owned(),
            label,
            bundle_id: None,
            tab_id,
            icon_hash: clean_hash,
            extra: std::collections::BTreeMap::new(),
        });
        if let Some(next_origin) = origin {
            self.tab_origins.insert(idx, next_origin);
        }
    }

    pub fn kind(&self) -> goat2_contracts::ScreenCellActionKind {
        use goat2_contracts::ScreenCellActionKind as K;
        match (self.open, self.launch, self.input) {
            (false, false, false) => K::Observe,
            (true, false, false) => K::Open,
            (false, true, false) => K::Launch,
            (false, false, true) => K::Input,
            _ => K::Mixed,
        }
    }
}
