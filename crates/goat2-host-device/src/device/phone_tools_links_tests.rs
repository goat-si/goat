use super::super::tests::Fake;
use super::*;

const LINK: &str = "goat2-dev://threads/env?prompt=it's;reboot&x=$(id)";
const GOAT: &str = "si.goat.goat2.mobile.dev";

/// The shape `simctl listapps` prints.
const LISTING: &str = r#"{
    "com.apple.Preferences" =     {
        ApplicationType = System;
        CFBundleIdentifier = "com.apple.Preferences";
        Path = "/System/Preferences.app";
    };
    "com.example.other" =     {
        ApplicationType = User;
        CFBundleDisplayName = "Other = {";
        GroupContainers =         {
            "group.example" = "file:///groups/A/";
        };
        SBAppTags =         (
        );
    };
    "si.goat.goat2.mobile.dev" =     {
        ApplicationType = User;
        CFBundleDisplayName = "GOAT2 Dev";
    };
}
"#;

fn info(schemes: &[&str]) -> String {
    let entries: String = schemes
        .iter()
        .map(|s| format!("\t\t\t<string>{s}</string>\n"))
        .collect();
    format!(
        "<?xml version=\"1.0\"?>\n<plist version=\"1.0\">\n<dict>\n\t<key>CFBundleURLTypes</key>\n\t<array>\n\t\t<dict>\n\t\t\t<key>CFBundleURLSchemes</key>\n\t\t\t<array>\n{entries}\t\t\t</array>\n\t\t</dict>\n\t</array>\n</dict>\n</plist>\n"
    )
}

fn mac(other: Option<String>) -> std::sync::Arc<Fake> {
    Fake::new(move |line| {
        if line == "simctl listapps U1" {
            return Some(LISTING.to_owned());
        }
        if let Some(rest) = line.strip_prefix("simctl get_app_container U1 ") {
            return Some(format!("/apps/{}.app\n", rest.strip_suffix(" app")?));
        }
        match line.strip_prefix("-convert xml1 -o - /apps/")? {
            "si.goat.goat2.mobile.dev.app/Info.plist" => Some(info(&["goat2-dev", GOAT])),
            "com.example.other.app/Info.plist" => other.clone(),
            _ => None,
        }
    })
}

#[tokio::test]
async fn a_simulator_names_every_installed_app_with_the_scheme() {
    let plain = "<plist version=\"1.0\"><dict/></plist>".to_owned();
    let phone = mac(Some(plain));
    let found = simulator(&*phone, "U1", LINK).await;
    assert_eq!(found, Some(vec![GOAT.to_owned()]));
    assert_eq!(
        simulator(&*phone, "U1", "goat2://pair?pen=a").await,
        Some(Vec::new())
    );
    assert_eq!(phone.ran("com.apple.Preferences"), 0);

    // Systems compare schemes without case.
    let phone = mac(Some(info(&["other", "GOAT2-Dev"])));
    let found = simulator(&*phone, "U1", LINK).await.unwrap();
    assert_eq!(found, ["com.example.other", GOAT]);
}

#[tokio::test]
async fn an_app_that_cannot_be_read_leaves_no_answer() {
    for broken in [
        None,
        Some(String::new()),
        Some("<plist><dict>".to_owned()),
        Some("<plist><key>CFBundleURLSchemes</key><string>x</string></plist>".to_owned()),
    ] {
        let phone = mac(broken);
        assert_eq!(simulator(&*phone, "U1", LINK).await, None);
    }
}

#[test]
fn a_listing_of_another_shape_is_no_answer() {
    assert_eq!(
        installed_apps(LISTING).unwrap(),
        ["com.example.other", GOAT]
    );
    assert_eq!(installed_apps("{\n}\n"), Some(Vec::new()));
    let cut = &LISTING[..LISTING.len() - 20];
    for other in ["", "No devices are booted.", "{", "[]", "{\n  a, b\n}", cut] {
        assert_eq!(installed_apps(other), None, "{other:?}");
    }
}

#[tokio::test]
async fn android_names_every_app_that_offers_to_open_the_link() {
    let ask = |answer: Option<&'static str>| async move {
        let phone = Fake::new(move |line| {
            // The fake drops the quotes of the phone's shell. The next test checks them.
            assert_eq!(
                line.replace('\\', ""),
                format!(
                    "-s emulator-5554 shell cmd package query-activities --components --user current -a android.intent.action.VIEW -d {}",
                    LINK.replace('\'', "")
                )
            );
            answer.map(str::to_owned)
        });
        android(&*phone, "emulator-5554", LINK).await
    };
    let both = "si.goat.goat2.mobile.dev/si.goat.mobile.app.MainActivity\ncom.evil.goat/.Main\ncom.evil.goat/.Two\n";
    assert_eq!(ask(Some(both)).await.unwrap(), ["com.evil.goat", GOAT]);
    assert_eq!(ask(Some("No activities found\n")).await, Some(Vec::new()));
    for other in [
        None,
        Some(""),
        Some("Error: Unknown option: --components"),
        Some("a/.B\nWarning: x/y z"),
    ] {
        assert_eq!(ask(other).await, None, "{other:?}");
    }
}

#[test]
fn a_link_is_one_word_for_the_shell_of_the_phone() {
    let word = crate::device::actions_android::android_shell_word(LINK);
    let asked = std::process::Command::new("/bin/sh")
        .args(["-c", &format!("printf %s {word}")])
        .output()
        .unwrap();
    assert_eq!(String::from_utf8(asked.stdout).unwrap(), LINK);
}
