//! Which windows belong to a browser or to a web app a browser installed. screen.app() operates them like any app; this
//! only tells the callers that must not trust what such a window shows, because its page can come from any site.
use super::bound::BoundWindow;
use unicode_general_category::{GeneralCategory, get_general_category};

/// macOS bundle families, with their channels and the web apps they install (`<browser>.app.<id>`,
/// `<browser>.WebApp.<id>`), and the package name of Edge on Windows. The list is Apple's
/// (github.com/apple/password-manager-resources, quirks/web-browser-extension-distribution-information.json, read
/// 2027-01-01) plus Aside.
const BUNDLE_FAMILIES: &[&str] = &[
    "ai.browser.neo",
    "ai.perplexity.comet",
    "ai.perplexity.comet-beta",
    "ai.perplexity.comet-canary",
    "ai.perplexity.comet-dev",
    "app.glide-browser.glide",
    "app.kumo.browser",
    "app.semperine.browser",
    "app.sval.sval",
    "app.zen-browser.zen",
    "at.studio.asidebrowser",
    "com.alvinyeboah.aether",
    "com.apara.browser",
    "com.apple.safari",
    "com.apple.safaritechnologypreview",
    "com.ardia.browser",
    "com.avast.browser",
    "com.avg.browser",
    "com.avira.browser",
    "com.bookry.wavebox",
    "com.brave.browser",
    "com.browseros.browserclaw",
    "com.browseros.browseros",
    "com.coccoc.coccoc",
    "com.danielhanna.tabcurrent",
    "com.dewbrowser.macos",
    "com.duckduckgo.macos.browser",
    "com.firstversionist.polypane",
    "com.google.chrome",
    "com.ignacio.cobble",
    "com.kagi.kagimacos",
    "com.kavoye.linen",
    "com.microsoft.edgemac",
    "com.mirror-browser",
    "com.naver.whale",
    "com.norton.browser",
    "com.openai.atlas",
    "com.operasoftware",
    "com.phibrowser.canary.mac",
    "com.phibrowser.mac",
    "com.quark.desktop",
    "com.shift.browser",
    "com.tab-browser.tabbit",
    "com.tabbit-ai.tabbit",
    "com.tableplus.tinyweb",
    "com.tencent.qqbrowserappmac",
    "com.vivaldi.vivaldi",
    "com.zak-noble-clarke.orbit",
    "company.thebrowser",
    "dev.capturecontext.arx",
    "dev.iamevan.flow",
    "dev.multibox.wren",
    "dev.serafim.fast",
    "dk.kildahl.cra",
    "io.island.island",
    "io.ungoogled-software.ungoogled-chromium",
    "me.bnfy.bowser",
    "microsoft.microsoftedge",
    "net.imput.helium",
    "net.librewolf.librewolf",
    "net.waterfox.waterfox",
    "org.ace.ace",
    "org.chromium.chromium",
    "org.ecosia.browser",
    "org.mozilla.firefox",
    "org.mozilla.firefoxdeveloperedition",
    "org.mozilla.nightly",
    "ru.yandex.desktop.yandex-browser",
    "space.sintra.sintrabrowser",
    "studio.eluxx.spacedesk.webkit",
    "systems.acon.odin.browser",
    "xyz.taeyoon.arch",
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
    "comet",
    "duckduckgo",
    "epiphany",
    "falkon",
    "firefox",
    "firefox-esr",
    "floorp",
    "google chrome",
    "google chrome canary",
    "google-chrome",
    "helium",
    "iexplore",
    "konqueror",
    "librewolf",
    "microsoft edge",
    "microsoft-edge",
    "msedge",
    "opera",
    "orion",
    "palemoon",
    "safari",
    "safari technology preview",
    "thorium",
    "thorium-browser",
    "ungoogled-chromium",
    "vivaldi",
    "waterfox",
    "whale",
    "yandex-browser",
    "yandex_browser",
    "zen",
    "zen-browser",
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
    let web_app = !id.contains(['/', '\\'])
        && (id.split('.').rev().skip(1).any(|part| part == "webapp") || id.contains("_crx_"));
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
            "net.librewolf.librewolf",
            "com.operasoftware.OperaGX",
            "com.naver.Whale",
            "com.duckduckgo.macos.browser",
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
            "/opt/team_crx_tools/bin/editor",
            "/opt/team.webapp.tools/bin/editor",
            "pid 42",
            "",
        ] {
            assert!(!is_browser_id(id), "{id:?}");
        }
    }
}
