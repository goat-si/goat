use super::*;
use std::io::Write;
use std::sync::{Arc, Mutex};
use zip::write::SimpleFileOptions;

const NOW: &str = "2026-12-24T00:00:00.000Z";

fn manifest(themes: Value) -> String {
    serde_json::json!({
        "publisher": "Acme", "name": "solar", "version": "1.2.0", "license": "MIT",
        "contributes": {"themes": themes}
    })
    .to_string()
}

fn package(files: &[(&str, &str)]) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, text) in files {
        zip.start_file(*name, SimpleFileOptions::default()).unwrap();
        zip.write_all(text.as_bytes()).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

fn listed() -> OpenVsxThemeExtension {
    OpenVsxThemeExtension {
        namespace: "acme".into(),
        name: "solar".into(),
        version: "1.2.0".into(),
        display_name: "Solar".into(),
        description: String::new(),
        download_count: 1,
        license: "MIT".into(),
    }
}

const DARK: &str = r##"{"colors": {"editor.background": "#101010"}}"##;
const LIGHT: &str = r##"{"colors": {"editor.background": "#fafafa"}}"##;

fn solar() -> Vec<u8> {
    package(&[
        (
            "extension/package.json",
            &manifest(serde_json::json!([
                {"label": "Solar Dark", "uiTheme": "vs-dark", "path": "./themes/dark.json"},
                {"label": "Solar Light", "uiTheme": "vs", "path": "themes\\light.json"},
                {"label": "Solar Mono", "uiTheme": "vs-dark", "path": "./themes/mono.json"},
                {"label": "Old", "uiTheme": "vs-dark", "path": "./themes/old.tmTheme"},
                {"label": "Escape", "uiTheme": "vs-dark", "path": "../../etc/passwd"},
            ])),
        ),
        ("extension/themes/dark.json", DARK),
        ("extension/themes/light.json", LIGHT),
        (
            "extension/themes/mono.json",
            r##"{"include": "./dark.json", "colors": {"editor.foreground": "#ffffff"}}"##,
        ),
        ("extension/themes/old.tmTheme", "<plist/>"),
    ])
}

#[test]
fn a_package_becomes_themes_with_light_and_dark_together() {
    let result = read_package(solar(), &listed(), NOW).unwrap();
    let labels: Vec<_> = result.themes.iter().map(|t| t.label.as_str()).collect();
    assert_eq!(labels, ["Solar", "Solar Mono"]);
    assert_eq!(result.theme, result.themes[0]);
    let pair = &result.themes[0];
    assert_eq!(
        (pair.appearance.as_str(), &*pair.colors["canvas"]),
        ("light", "#fafafa")
    );
    let dark = pair.variants.as_ref().unwrap().dark.as_ref().unwrap();
    assert_eq!(dark["canvas"], "#101010");
    assert_eq!(result.themes[1].colors["text"], "#ffffff");
    let skipped: Vec<_> = result.skipped.iter().map(|s| s.label.as_str()).collect();
    assert_eq!(skipped, ["Old", "Escape"]);
    // The ids the web client gives the same extension, so either replaces the other's install.
    let prefix = format!("custom-ovx-{}-theme-", short_hash("open-vsx:acme.solar", 5));
    assert!(result.themes.iter().all(|t| t.id.starts_with(&prefix)));
    let mono = short_hash("acme.solar:extension/themes/mono.json", 6);
    assert_eq!(result.themes[1].id, format!("{prefix}{mono}"));
}

#[test]
fn themes_of_one_name_are_told_apart() {
    let bytes = package(&[
        (
            "extension/package.json",
            &manifest(serde_json::json!([
                {"label": "Solar", "path": "a/night-owl.json"},
                {"label": "Solar", "path": "a/noon.json"},
                {"label": "Solar", "path": "a/noon.json"},
            ])),
        ),
        ("extension/a/night-owl.json", DARK),
        ("extension/a/noon.json", DARK),
    ]);
    let themes = read_package(bytes, &listed(), NOW).unwrap().themes;
    let labels: Vec<_> = themes.iter().map(|t| t.label.as_str()).collect();
    assert_eq!(labels, ["Night Owl", "noon", "noon 2"]);
    let ids: BTreeSet<_> = themes.iter().map(|t| &t.id).collect();
    assert_eq!(ids.len(), 3);
}

#[test]
fn unsafe_packages_are_refused() {
    let refused = |bytes: Vec<u8>| match read_package(bytes, &listed(), NOW) {
        Err(OpenVsxError::UnsafePackage(why)) => why,
        other => panic!("{other:?}"),
    };
    assert_eq!(refused(b"not a zip".to_vec()), "it cannot be read");
    let bomb = "0".repeat(4 * 1024 * 1024);
    assert_eq!(
        refused(package(&[("extension/bomb.txt", &bomb)])),
        "it is compressed too tightly"
    );
    let many: Vec<String> = (0..=MAX_ENTRIES).map(|i| format!("f{i}")).collect();
    let many: Vec<(&str, &str)> = many.iter().map(|n| (n.as_str(), "")).collect();
    assert_eq!(refused(package(&many)), "it has too many files");
    assert_eq!(
        refused(package(&[("a", "b")])),
        "it has no readable manifest"
    );
    let other = manifest(serde_json::json!([])).replace("Acme", "Evil");
    assert_eq!(
        refused(package(&[("extension/package.json", &other)])),
        "it is not the extension it was listed as"
    );
    let forty_one = manifest(serde_json::json!(vec![
        serde_json::json!({});
        MAX_THEMES + 1
    ]));
    assert_eq!(
        refused(package(&[("extension/package.json", &forty_one)])),
        "it has too many themes"
    );
}

/// Unpacked sizes come from the package's own directory, so they are not believed.
#[test]
fn a_directory_that_lies_about_sizes_gains_nothing() {
    let random: String = (0..MAX_FILE_BYTES as usize / 32 + 100)
        .map(|i| short_hash(&i.to_string(), 16))
        .collect();
    let padded =
        format!("{{\"x\": \"{random}\", \"colors\": {{\"editor.background\": \"#000\"}}}}");
    let mut bytes = package(&[
        (
            "extension/package.json",
            &manifest(serde_json::json!([{"label": "A", "path": "a.json"}])),
        ),
        ("extension/a.json", &padded),
    ]);
    let real = (padded.len() as u32).to_le_bytes();
    let places: Vec<usize> = (0..bytes.len() - 4)
        .filter(|i| bytes[*i..*i + 4] == real)
        .collect();
    assert!(!places.is_empty());
    for at in places {
        bytes[at..at + 4].copy_from_slice(&100u32.to_le_bytes());
    }
    assert!(read_package(bytes, &listed(), NOW).is_err());
}

#[test]
fn includes_stay_inside_and_end() {
    let theme = |text: &str| {
        read_package(
            package(&[
                (
                    "extension/package.json",
                    &manifest(serde_json::json!([{"label": "A", "path": "a.json"}])),
                ),
                ("extension/a.json", text),
                ("secret.json", DARK),
            ]),
            &listed(),
            NOW,
        )
    };
    for text in [
        r#"{"include": "./a.json"}"#,
        r#"{"include": "../secret.json"}"#,
        r#"{"include": "/secret.json"}"#,
        r#"{"include": "C:\\secret.json"}"#,
        r#"{"include": "missing.json"}"#,
    ] {
        assert_eq!(theme(text), Err(OpenVsxError::NoThemes), "{text}");
    }
    assert_eq!(
        package_path("a/../b.json", "extension/x/y.json").as_deref(),
        Some("extension/x/b.json")
    );
    assert_eq!(package_path("..", "extension/a.json"), None);
}

#[derive(Default)]
struct Registry {
    package: Vec<u8>,
    checksum: Option<String>,
    license: Option<&'static str>,
    redirect: Option<String>,
    files_host: Option<String>,
    asked: Vec<String>,
}

/// A small Open VSX on this machine.
async fn serve(registry: Registry) -> (OpenVsx, Arc<Mutex<Registry>>) {
    use axum::response::IntoResponse;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let state = Arc::new(Mutex::new(registry));
    let (shared, origin) = (state.clone(), base.clone());
    let app = axum::Router::new().fallback(move |uri: axum::http::Uri| {
        let (shared, origin) = (shared.clone(), origin.clone());
        async move {
            let mut r = shared.lock().unwrap();
            r.asked.push(uri.to_string());
            match uri.path().to_ascii_lowercase().as_str() {
                "/api/-/search" => axum::Json(serde_json::json!({
                    "offset": 0, "totalSize": 7,
                    "extensions": [
                        {"namespace": "acme", "name": "solar"},
                        {"namespace": "acme", "name": "closed"},
                        {"namespace": "../x", "name": "solar"},
                    ]
                }))
                .into_response(),
                path @ ("/api/acme/solar" | "/api/acme/solar/1.2.0" | "/api/acme/closed") => {
                    let files = r.files_host.clone().unwrap_or(origin);
                    let closed = path.ends_with("closed");
                    axum::Json(serde_json::json!({
                        "namespace": "acme", "name": if closed { "closed" } else { "solar" }, "version": "1.2.0",
                        "displayName": "Solar", "description": "Sunny", "downloadCount": 42,
                        "license": if closed { "Proprietary" } else { r.license.unwrap_or("MIT") },
                        "files": {
                            "download": format!("{files}/file/solar.vsix"),
                            "sha256": format!("{files}/file/solar.sha256"),
                        }
                    }))
                    .into_response()
                }
                "/file/solar.sha256" => r
                    .checksum
                    .clone()
                    .unwrap_or_else(|| hex(&Sha256::digest(&r.package)))
                    .into_response(),
                "/file/solar.vsix" => match &r.redirect {
                    Some(to) => axum::response::Redirect::temporary(to).into_response(),
                    None => r.package.clone().into_response(),
                },
                "/moved.vsix" => r.package.clone().into_response(),
                _ => axum::http::StatusCode::NOT_FOUND.into_response(),
            }
        }
    });
    tokio::spawn(async move { axum::serve(listener, app).await });
    (OpenVsx::at(&base).unwrap(), state)
}

fn good() -> Registry {
    Registry {
        package: solar(),
        ..Registry::default()
    }
}

#[tokio::test]
async fn search_lists_only_what_can_be_imported() {
    let (vsx, registry) = serve(good()).await;
    let found = vsx.search(" solar & co ", 16).await.unwrap();
    assert_eq!((found.offset, found.total_size), (16, 7));
    assert_eq!(found.extensions.len(), 1);
    assert_eq!(found.extensions[0].download_count, 42);
    let asked = registry.lock().unwrap().asked[0].clone();
    assert!(
        asked.contains("query=solar+%26+co") && asked.contains("offset=16"),
        "{asked}"
    );
    for bad in ["", "  ", &"x".repeat(MAX_QUERY_CHARS + 1)] {
        assert_eq!(vsx.search(bad, 0).await, Err(OpenVsxError::InvalidRequest));
    }
}

#[tokio::test]
async fn import_checks_the_download() {
    let (vsx, _) = serve(good()).await;
    assert_eq!(
        vsx.import("acme", "solar", None, NOW)
            .await
            .unwrap()
            .themes
            .len(),
        2
    );
    assert!(
        vsx.import("Acme", "solar", Some("1.2.0"), NOW)
            .await
            .is_ok()
    );
    assert_eq!(
        vsx.import("acme", "nothing", None, NOW).await,
        Err(OpenVsxError::NotFound)
    );
    for bad in ["", "..", "a/b", "a?b", "a%2fb"] {
        assert_eq!(
            vsx.import(bad, "solar", None, NOW).await,
            Err(OpenVsxError::InvalidRequest)
        );
        assert_eq!(
            vsx.import("acme", "solar", Some(bad), NOW).await,
            Err(OpenVsxError::InvalidRequest)
        );
    }

    let import = |registry: Registry| async {
        let (vsx, _) = serve(registry).await;
        vsx.import("acme", "solar", None, NOW).await
    };
    for sum in ["0".repeat(64), String::new(), "x".repeat(300)] {
        let result = import(Registry {
            checksum: Some(sum),
            ..good()
        })
        .await;
        assert!(
            matches!(
                result,
                Err(OpenVsxError::ChecksumMismatch | OpenVsxError::TooLarge)
            ),
            "{result:?}"
        );
    }
    let license = Registry {
        license: Some("SEE LICENSE"),
        ..good()
    };
    assert_eq!(import(license).await, Err(OpenVsxError::UnsupportedLicense));
    let large = Registry {
        package: vec![0; MAX_PACKAGE_BYTES + 1],
        ..Registry::default()
    };
    assert_eq!(import(large).await, Err(OpenVsxError::TooLarge));
}

#[tokio::test]
async fn no_other_host_is_ever_asked() {
    let (_, other) = serve(good()).await;
    let elsewhere = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let elsewhere = format!("http://{}", elsewhere.local_addr().unwrap());
    // Same host after a redirect is fine, another one is not.
    let (vsx, _) = serve(Registry {
        redirect: Some("/moved.vsix".into()),
        ..good()
    })
    .await;
    assert!(vsx.import("acme", "solar", None, NOW).await.is_ok());
    for registry in [
        Registry {
            redirect: Some(format!("{elsewhere}/moved.vsix")),
            ..good()
        },
        Registry {
            redirect: Some("file:///etc/passwd".into()),
            ..good()
        },
        Registry {
            files_host: Some(elsewhere.clone()),
            ..good()
        },
        Registry {
            files_host: Some("https://openvsx.eclipsecontent.org.e.example".into()),
            ..good()
        },
    ] {
        let (vsx, _) = serve(registry).await;
        assert_eq!(
            vsx.import("acme", "solar", None, NOW).await,
            Err(OpenVsxError::Unavailable)
        );
    }
    assert!(other.lock().unwrap().asked.is_empty());

    let real = Url::parse(REGISTRY).unwrap();
    let trusted = |url: &str| is_trusted(&Url::parse(url).unwrap(), &real);
    assert!(trusted("https://open-vsx.org/api/x"));
    assert!(trusted("https://openvsx.eclipsecontent.org/x.vsix"));
    for url in [
        "http://open-vsx.org/x",
        "https://open-vsx.org:8443/x",
        "https://user@open-vsx.org/x",
        "http://openvsx.eclipsecontent.org/x",
        "https://evil.eclipsecontent.org/x",
        "https://127.0.0.1/x",
    ] {
        assert!(!trusted(url), "{url}");
    }
}
