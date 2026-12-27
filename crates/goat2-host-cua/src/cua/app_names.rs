//! The name of an app on the approval card. Only exact bundle ids of well-known apps have one: a name
//! an app reports about itself is not used, since any app could call itself "Finder". The card's
//! description keeps the bundle id, and ids, answers and the log keep it as well.

use super::manifest::app_key;

const APP_NAMES: &[(&str, &str)] = &[
    ("com.apple.activitymonitor", "Activity Monitor"),
    ("com.apple.addressbook", "Contacts"),
    ("com.apple.calculator", "Calculator"),
    ("com.apple.dt.xcode", "Xcode"),
    ("com.apple.facetime", "FaceTime"),
    ("com.apple.finder", "Finder"),
    ("com.apple.ical", "Calendar"),
    ("com.apple.iwork.keynote", "Keynote"),
    ("com.apple.iwork.numbers", "Numbers"),
    ("com.apple.iwork.pages", "Pages"),
    ("com.apple.mail", "Mail"),
    ("com.apple.maps", "Maps"),
    ("com.apple.mobilesms", "Messages"),
    ("com.apple.music", "Music"),
    ("com.apple.notes", "Notes"),
    ("com.apple.photos", "Photos"),
    ("com.apple.preview", "Preview"),
    ("com.apple.quicktimeplayerx", "QuickTime Player"),
    ("com.apple.reminders", "Reminders"),
    ("com.apple.safari", "Safari"),
    ("com.apple.terminal", "Terminal"),
    ("com.apple.textedit", "TextEdit"),
    ("com.figma.desktop", "Figma"),
    ("com.google.chrome", "Google Chrome"),
    ("com.hnc.discord", "Discord"),
    ("com.kakao.kakaotalkmac", "KakaoTalk"),
    ("com.microsoft.edgemac", "Microsoft Edge"),
    ("com.microsoft.excel", "Microsoft Excel"),
    ("com.microsoft.outlook", "Microsoft Outlook"),
    ("com.microsoft.powerpoint", "Microsoft PowerPoint"),
    ("com.microsoft.vscode", "Visual Studio Code"),
    ("com.microsoft.word", "Microsoft Word"),
    ("com.tinyspeck.slackmacgap", "Slack"),
    ("notion.id", "Notion"),
    ("org.mozilla.firefox", "Firefox"),
];

/// The name on the card's title, or `app` as it is when it is not a known bundle id.
pub fn app_name(app: &str) -> &str {
    let key = app_key(app);
    APP_NAMES
        .iter()
        .find(|(id, _)| *id == key)
        .map_or(app, |(_, name)| name)
}

/// The app in the card's description: its name with the bundle id, or `app` alone.
pub fn app_name_with_id(app: &str) -> String {
    let name = app_name(app);
    if name == app {
        app.to_owned()
    } else {
        format!("{name} ({app})")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_bundle_ids_get_their_name_and_keep_the_id_in_the_description() {
        assert_eq!(app_name("com.apple.finder"), "Finder");
        assert_eq!(app_name("com.apple.TextEdit"), "TextEdit");
        assert_eq!(
            app_name_with_id("com.apple.finder"),
            "Finder (com.apple.finder)"
        );
    }

    #[test]
    fn look_alikes_and_unknown_apps_stay_as_they_are() {
        for app in [
            "com.evil.finder",
            "com.apple.finder.helper",
            "com.apple.f\u{0131}nder",
            "/Applications/Finder.app",
            r"C:\Windows\explorer.exe",
            "Finder",
        ] {
            assert_eq!(app_name(app), app);
            assert_eq!(app_name_with_id(app), app);
        }
    }

    #[test]
    fn the_list_is_keyed_and_holds_no_excluded_app() {
        for (id, _) in APP_NAMES {
            assert_eq!(app_key(id), *id);
            assert!(!crate::cua::approvals::is_excluded(id), "{id}");
        }
    }
}
