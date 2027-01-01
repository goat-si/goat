//! Which windows belong to a browser or to a web app a browser installed. screen.app() operates them like any app; this
//! only tells the callers that must not trust what such a window shows, because its page can come from any site.
use super::bound::BoundWindow;
use unicode_general_category::{GeneralCategory, get_general_category};

/// macOS bundle families, with their channels and the web apps they install (`<browser>.app.<id>`,
/// `<browser>.WebApp.<id>`), and the package name of Edge on Windows.
const BUNDLE_FAMILIES: &[&str] = &[
    "ai.perplexity.comet",
    "app.zen-browser.zen",
    "at.studio.asidebrowser",
    "com.apple.safari",
    "com.apple.safaritechnologypreview",
    "com.brave.browser",
    "com.google.chrome",
    "com.kagi.kagimacos",
    "com.microsoft.edgemac",
    "com.openai.atlas",
    "com.operasoftware.opera",
    "com.vivaldi.vivaldi",
    "company.thebrowser",
    "microsoft.microsoftedge",
    "org.chromium.chromium",
    "org.mozilla.firefox",
    "org.mozilla.firefoxdeveloperedition",
    "org.mozilla.nightly",
];

/// Program file names on Windows and Linux, and the names a browser without a bundle goes by.
const PROGRAMS: &[&str] = &[
    "arc",
    "aside",
    "brave",
    "brave browser",
    "brave-browser",
    "chrome",
    "chromium",
    "chromium-browser",
    "epiphany",
    "firefox",
    "firefox-esr",
    "google chrome",
    "google chrome canary",
    "google-chrome",
    "librewolf",
    "microsoft edge",
    "microsoft-edge",
    "msedge",
    "opera",
    "orion",
    "safari",
    "safari technology preview",
    "vivaldi",
    "zen",
];

pub fn is_browser(bound: &BoundWindow) -> bool {
    bound.bundle_id.as_deref().is_some_and(is_browser_id) || is_browser_id(&bound.app_id)
}

/// Whether an app's bundle id, app user model id, program path or name is a browser's or its web app's.
fn is_browser_id(raw: &str) -> bool {
    // A hidden mark must not split a name.
    let id: String = raw
        .trim()
        .chars()
        .filter(|c| {
            !matches!(
                get_general_category(*c),
                GeneralCategory::Control | GeneralCategory::Format
            )
        })
        .collect::<String>()
        .to_lowercase();
    let in_family = BUNDLE_FAMILIES.iter().any(|family| {
        id.strip_prefix(family)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
    });
    // Safari's and Orion's web apps, and the app ids Chromium browsers give theirs on Windows.
    let web_app = id.split('.').rev().skip(1).any(|part| part == "webapp") || id.contains("_crx_");
    let file = id.rsplit(['/', '\\']).next().unwrap_or(&id);
    let file = file.strip_suffix(".exe").unwrap_or(file);
    let program = ["-stable", "-beta", "-dev", "-bin"]
        .iter()
        .find_map(|suffix| file.strip_suffix(suffix))
        .unwrap_or(file);
    in_family || web_app || PROGRAMS.contains(&program)
}

#[cfg(test)]
mod tests {
    use super::is_browser_id;

    #[test]
    fn browsers_and_their_web_apps_are_known_on_every_os() {
        for id in [
            "com.google.Chrome",
            "com.google.Chrome.canary",
            "com.microsoft.edgemac.Beta",
            "company.thebrowser.Browser",
            "at.studio.AsideBrowser",
            "com.apple.Safari.WebApp.ABC",
            "com.apple.Safari\u{200B}.WebApp.ABC",
            "com.kagi.kagimacOS.WebApp.1",
            "com.example.App.WebApp.1",
            "com.google.Chrome.app.abcdefghijklmnop",
            "org.chromium.Chromium.app.abcdef",
            r"C:\Program Files\Google\Chrome\Application\chrome.exe",
            r"c:\program files (x86)\microsoft\edge\application\msedge.exe",
            "Chrome._crx_abcdefghijklmnop",
            "Microsoft.MicrosoftEdge.Stable_8wekyb3d8bbwe!App",
            "/opt/google/chrome/chrome",
            "/usr/bin/google-chrome-stable",
            "/usr/lib/firefox/firefox-bin",
            "/snap/chromium/3000/usr/lib/chromium-browser/chrome",
            "/opt/vivaldi/vivaldi-bin",
            "Google Chrome",
        ] {
            assert!(is_browser_id(id), "{id:?}");
        }
        for id in [
            "com.apple.Notes",
            "com.apple.SafariBookmarks",
            "com.google.ChromeRemoteDesktop",
            "com.example.webapp",
            r"C:\Program Files\App\msedgewebview2.exe",
            "/usr/bin/gnome-text-editor",
            "/home/person/chrome/notes",
            "pid 42",
            "",
        ] {
            assert!(!is_browser_id(id), "{id:?}");
        }
    }
}
