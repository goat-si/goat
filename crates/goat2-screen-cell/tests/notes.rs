//! Unit tests for `src/notes.js` cross-platform parity (`WL-405`) and excluded-app hygiene (`DF-603`).

use rquickjs::{Context, Function, Runtime};

const NOTES: &str = include_str!("../src/notes.js");

fn eval_note(platform: &str, kind: &str, key: &str) -> Option<String> {
    let rt = Runtime::new().expect("quickjs runtime");
    let ctx = Context::full(&rt).expect("quickjs context");
    ctx.with(|ctx| {
        let note: Function = ctx
            .eval(format!(
                "((__platform, kind, key) => {{ {NOTES} return __note(kind, key); }})"
            ))
            .expect("compile notes.js");
        note.call((platform, kind, key)).expect("invoke __note")
    })
}

#[test]
fn notes_return_app_and_browser_guidance_on_win32_windows_and_linux() {
    // Windows (`win32` and Rust's `std::env::consts::OS` = `"windows"`)
    for platform in ["win32", "windows"] {
        let chrome = eval_note(platform, "app", "chrome.exe").expect("chrome.exe note");
        assert!(chrome.contains("screen.tab()"), "{platform}: {chrome}");
        assert_eq!(
            eval_note(platform, "app", "Google Chrome").as_deref(),
            Some(chrome.as_str())
        );

        let edge = eval_note(platform, "app", "msedge.exe").expect("msedge.exe note");
        assert!(edge.contains("screen.tab()"), "{platform}: {edge}");

        let firefox = eval_note(platform, "app", "firefox.exe").expect("firefox.exe note");
        assert!(firefox.contains("screen.tab()"), "{platform}: {firefox}");

        let explorer = eval_note(platform, "app", "explorer.exe").expect("explorer.exe note");
        assert!(explorer.contains("ctrl+l"), "{platform}: {explorer}");
        assert!(!explorer.contains("cmd+"), "{platform}: {explorer}");

        let notepad = eval_note(platform, "app", "notepad.exe").expect("notepad.exe note");
        assert!(notepad.contains("ctrl+s"), "{platform}: {notepad}");
        assert!(!notepad.contains("cmd+"), "{platform}: {notepad}");

        let kakao = eval_note(platform, "app", "kakaotalk.exe").expect("kakaotalk.exe note");
        assert!(kakao.contains("send: true"), "{platform}: {kakao}");
        assert!(kakao.contains("1006"), "{platform}: {kakao}");
        assert!(kakao.contains("메시지 입력"), "{platform}: {kakao}");
        assert!(kakao.contains("bringToFront()"), "{platform}: {kakao}");
        assert!(
            kakao.contains("delivery_mode: \"foreground\""),
            "{platform}: {kakao}"
        );
        assert!(kakao.contains("setValue"), "{platform}: {kakao}");
        assert!(kakao.contains("endForeground()"), "{platform}: {kakao}");

        let vscode = eval_note(platform, "app", "code.exe").expect("code.exe note");
        assert!(vscode.contains("ctrl+a"), "{platform}: {vscode}");

        // macOS-only apps must NOT match on Windows.
        assert!(eval_note(platform, "app", "Finder").is_none());
        assert!(eval_note(platform, "app", "com.apple.finder").is_none());
        assert!(eval_note(platform, "app", "TextEdit").is_none());
        assert!(eval_note(platform, "app", "Preview").is_none());
    }

    // Linux (`linux`)
    let chrome = eval_note("linux", "app", "google-chrome").expect("google-chrome note");
    assert!(chrome.contains("screen.tab()"), "{chrome}");
    assert_eq!(
        eval_note("linux", "app", "google-chrome.desktop").as_deref(),
        Some(chrome.as_str())
    );

    let firefox = eval_note("linux", "app", "firefox.desktop").expect("firefox.desktop note");
    assert!(firefox.contains("screen.tab()"), "{firefox}");

    let files = eval_note("linux", "app", "org.gnome.nautilus").expect("nautilus note");
    assert!(files.contains("ctrl+l"), "{files}");
    assert!(!files.contains("cmd+"), "{files}");

    let editor = eval_note("linux", "app", "gedit").expect("gedit note");
    assert!(editor.contains("background_unavailable"), "{editor}");
    assert!(editor.contains("ctrl+s"), "{editor}");

    let slack = eval_note("linux", "app", "slack").expect("slack note");
    assert!(slack.contains("send: true"), "{slack}");

    let vscode = eval_note("linux", "app", "code.desktop").expect("code.desktop note");
    assert!(vscode.contains("ctrl+a"), "{vscode}");

    // macOS-only apps must NOT match on Linux.
    assert!(eval_note("linux", "app", "Finder").is_none());
    assert!(eval_note("linux", "app", "com.apple.finder").is_none());
    assert!(eval_note("linux", "app", "TextEdit").is_none());
    assert!(eval_note("linux", "app", "Preview").is_none());
}

#[test]
fn notes_exclude_blocked_apps_like_system_settings_across_all_platforms() {
    for platform in ["darwin", "win32", "windows", "linux"] {
        for excluded in [
            "System Settings",
            "com.apple.systempreferences",
            "Keychain Access",
            "com.apple.keychainaccess",
            "Passwords",
            "1Password",
            "Bitwarden",
            "KeePassXC",
        ] {
            assert!(
                eval_note(platform, "app", excluded).is_none(),
                "DF-603 regression: notes.js must never return a note for excluded app `{excluded}` on `{platform}`"
            );
        }
    }
    // Sanity check: macOS still resolves non-excluded macOS apps.
    assert!(
        eval_note("darwin", "app", "com.apple.finder")
            .expect("Finder note")
            .contains("Finder")
    );
    assert!(
        eval_note("darwin", "app", "com.kakao.kakaotalkmac")
            .expect("KakaoTalk note")
            .contains("KakaoTalk")
    );
    // Non-app kinds still return None.
    assert!(eval_note("darwin", "tab", "Google Chrome").is_none());
}

#[test]
fn notes_match_windows_and_linux_full_executable_paths_by_basename() {
    for platform in ["win32", "windows"] {
        let chrome_path = r"C:\Program Files\Google\Chrome\Application\chrome.exe";
        let chrome = eval_note(platform, "app", chrome_path)
            .expect("Windows full executable path for Chrome should match browser redirect note");
        assert!(chrome.contains("screen.tab()"), "{platform}: {chrome}");
        assert_eq!(
            eval_note(platform, "app", "chrome.exe").as_deref(),
            Some(chrome.as_str())
        );

        let notepad = eval_note(platform, "app", r"C:\Windows\System32\notepad.exe")
            .expect("Windows full executable path for Notepad should match note");
        assert!(notepad.contains("ctrl+s"), "{platform}: {notepad}");

        let forward_slash = eval_note(
            platform,
            "app",
            "C:/Program Files/Mozilla Firefox/firefox.exe",
        )
        .expect("Windows path with forward slashes should match Firefox note");
        assert!(
            forward_slash.contains("screen.tab()"),
            "{platform}: {forward_slash}"
        );
    }

    let firefox = eval_note("linux", "app", "/usr/bin/firefox")
        .expect("Linux full executable path /usr/bin/firefox should match browser redirect note");
    assert!(firefox.contains("screen.tab()"), "{firefox}");
    assert_eq!(
        eval_note("linux", "app", "firefox").as_deref(),
        Some(firefox.as_str())
    );

    let chrome = eval_note("linux", "app", "/opt/google/chrome/google-chrome")
        .expect("Linux full executable path for google-chrome should match browser redirect note");
    assert!(chrome.contains("screen.tab()"), "{chrome}");

    // Trailing slash or excluded executable path still returns None.
    assert!(eval_note("linux", "app", "/usr/bin/").is_none());
    assert!(eval_note("linux", "app", "/usr/bin/keepassxc").is_none());
    assert!(
        eval_note(
            "windows",
            "app",
            r"C:\Program Files\1Password\1Password.exe"
        )
        .is_none()
    );
}
