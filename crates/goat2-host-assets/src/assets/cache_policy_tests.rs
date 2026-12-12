//! P14-2: content-addressed asset URLs (thread blobs and surface icons) answer
//! `Cache-Control: private, max-age=31536000, immutable` on every answer that stands for their bytes (200,
//! 206, HEAD and 304), and a second mint hands out the same URL so the browser's copy is a hit. Files whose
//! bytes can change under their URL keep `private, max-age=3600` and revalidate. CSP, `nosniff`, CORS and
//! the `no-store` refusals stay as they were.

use super::tests::create_test_thread;
use super::*;

const IMMUTABLE: &str = "private, max-age=31536000, immutable";
const REVALIDATED: &str = "private, max-age=3600";

struct Served {
    assets: Arc<AssetService>,
    base: String,
    server: tokio::task::JoinHandle<()>,
    _data: tempfile::TempDir,
    workspace: tempfile::TempDir,
    thread: ThreadId,
}

async fn served() -> Served {
    let data = tempfile::tempdir().unwrap();
    let workspace = tempfile::tempdir().unwrap();
    let (store, _) = crate::store::LaneAStore::open(data.path()).unwrap();
    let store = Arc::new(store);
    let thread = ThreadId::new("thr-cache-policy");
    create_test_thread(
        &*store,
        &thread,
        "cache",
        workspace.path().to_str().unwrap(),
    );
    let assets = Arc::new(AssetService::new(
        data.path().join("threads"),
        store,
        Some(data.path().to_path_buf()),
    ));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let router_assets = assets.clone();
    let server = tokio::spawn(async move {
        axum::serve(listener, router(router_assets)).await.unwrap();
    });
    Served {
        assets,
        base,
        server,
        _data: data,
        workspace,
        thread,
    }
}

fn header(res: &reqwest::Response, name: &str) -> String {
    res.headers()
        .get(name)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_owned()
}

/// GET, HEAD, a Range GET and a conditional GET of `url`, each with `cache_control`; the 200 body is
/// `bytes` and the 304 is empty with the same strong `ETag`.
async fn assert_every_answer(
    client: &reqwest::Client,
    url: &str,
    bytes: &[u8],
    cache_control: &str,
    what: &str,
) {
    let res = client.get(url).send().await.unwrap();
    assert_eq!(res.status(), 200, "{what}");
    assert_eq!(header(&res, "cache-control"), cache_control, "{what} 200");
    assert_eq!(header(&res, "x-content-type-options"), "nosniff", "{what}");
    assert_eq!(header(&res, "access-control-allow-origin"), "*", "{what}");
    let etag = header(&res, "etag");
    assert!(
        etag.starts_with('"') && etag.len() > 2,
        "{what}: strong ETag"
    );
    assert_eq!(res.bytes().await.unwrap().as_ref(), bytes, "{what} body");

    let res = client.head(url).send().await.unwrap();
    assert_eq!(res.status(), 200, "{what} HEAD");
    assert_eq!(header(&res, "cache-control"), cache_control, "{what} HEAD");

    let res = client
        .get(url)
        .header("range", "bytes=0-3")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 206, "{what} Range");
    assert_eq!(header(&res, "cache-control"), cache_control, "{what} 206");
    assert_eq!(
        res.bytes().await.unwrap().as_ref(),
        &bytes[..4],
        "{what} 206"
    );

    let res = client
        .get(url)
        .header("if-none-match", &etag)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 304, "{what} revalidation");
    assert_eq!(header(&res, "cache-control"), cache_control, "{what} 304");
    assert_eq!(header(&res, "etag"), etag, "{what} 304");
    assert!(res.bytes().await.unwrap().is_empty(), "{what} 304 body");
}

#[tokio::test]
async fn content_addressed_sources_answer_immutable_and_mutable_files_revalidate() {
    let s = served().await;
    let client = reqwest::Client::new();

    // A tool output image and an html.render page, both thread blobs.
    let png = app_icons::tests::make_test_png(24, 24);
    s.assets
        .put_tool_output_image_blob(&s.thread, "shot-1", &png)
        .unwrap();
    let shot = s
        .assets
        .mint(AssetSource::ThreadBlob {
            thread_id: s.thread.clone(),
            attachment_id: "shot-1".into(),
        })
        .unwrap();
    assert_every_answer(
        &client,
        &format!("{}{}", s.base, shot.relative_url),
        &png,
        IMMUTABLE,
        "thread blob png",
    )
    .await;

    let page = b"<!doctype html><title>chart</title><p>rendered once</p>".to_vec();
    s.assets
        .put_thread_blob(&s.thread, "page-1", "text/html", &page)
        .unwrap();
    let page_url = s
        .assets
        .mint(AssetSource::ThreadBlob {
            thread_id: s.thread.clone(),
            attachment_id: "page-1".into(),
        })
        .unwrap();
    let full = format!("{}{}", s.base, page_url.relative_url);
    assert_every_answer(&client, &full, &page, IMMUTABLE, "thread blob page").await;
    // The page keeps its sandboxing CSP.
    let res = client.get(&full).send().await.unwrap();
    assert_eq!(header(&res, "content-security-policy"), HTML_CSP);

    // A surface icon, named by its SHA-256.
    let icon = app_icons::tests::make_test_png(16, 16);
    let hash = s.assets.store_surface_icon_png(&icon).unwrap();
    let icon_url = s.assets.mint_surface_icon(&hash).unwrap();
    assert_every_answer(
        &client,
        &format!("{}{}", s.base, icon_url.relative_url),
        &icon,
        IMMUTABLE,
        "surface icon",
    )
    .await;

    // Workspace files can change under their URL: an hour, then revalidated.
    let work = s.workspace.path();
    std::fs::write(work.join("chart.png"), &png).unwrap();
    let svg = b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"4\" height=\"4\"></svg>".to_vec();
    std::fs::write(work.join("chart.svg"), &svg).unwrap();
    let file = |name: &str| AssetSource::WorkspaceFile {
        cwd: work.to_str().unwrap().to_owned(),
        relative_path: name.into(),
    };
    let png_url = s.assets.mint(file("chart.png")).unwrap();
    assert_every_answer(
        &client,
        &format!("{}{}", s.base, png_url.relative_url),
        &png,
        REVALIDATED,
        "workspace png",
    )
    .await;
    let svg_url = s.assets.mint(file("chart.svg")).unwrap();
    let full = format!("{}{}", s.base, svg_url.relative_url);
    assert_every_answer(&client, &full, &svg, REVALIDATED, "workspace svg").await;
    let res = client.get(&full).send().await.unwrap();
    assert_eq!(header(&res, "content-security-policy"), XML_CSP);

    // Refusals stay no-store.
    let res = client
        .get(format!("{}/api/assets/{}/x.png", s.base, "0".repeat(64)))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 404);
    assert_eq!(header(&res, "cache-control"), "no-store");
    s.server.abort();
}

#[tokio::test]
async fn a_thread_blob_keeps_one_url_while_fresh_so_the_browser_copy_is_a_hit() {
    let s = served().await;
    let png = app_icons::tests::make_test_png(8, 8);
    for id in ["shot-a", "shot-b"] {
        s.assets
            .put_tool_output_image_blob(&s.thread, id, &png)
            .unwrap();
    }
    let mint = |id: &str| {
        s.assets
            .mint(AssetSource::ThreadBlob {
                thread_id: s.thread.clone(),
                attachment_id: id.into(),
            })
            .unwrap()
            .relative_url
    };
    // A second mint (a reload, another window) names the same URL; another blob, even with the same
    // bytes, has its own.
    let first = mint("shot-a");
    assert_eq!(mint("shot-a"), first);
    assert_ne!(mint("shot-b"), first);

    // A workspace file still mints a fresh URL once it changed on disk.
    let work = s.workspace.path();
    std::fs::write(work.join("notes.png"), &png).unwrap();
    let file = AssetSource::WorkspaceFile {
        cwd: work.to_str().unwrap().to_owned(),
        relative_path: "notes.png".into(),
    };
    let before = s.assets.mint(file.clone()).unwrap().relative_url;
    assert_eq!(s.assets.mint(file.clone()).unwrap().relative_url, before);
    let mut edited = png.clone();
    edited.extend_from_slice(b"edited");
    std::fs::write(work.join("notes.png"), &edited).unwrap();
    assert_ne!(s.assets.mint(file).unwrap().relative_url, before);
    s.server.abort();
}

#[test]
fn only_hash_keyed_sources_are_content_addressed() {
    let thread = ThreadId::new("t");
    let canonical_path = PathBuf::from("/tmp/x.png");
    let content_addressed = [
        AssetSource::ThreadBlob {
            thread_id: thread.clone(),
            attachment_id: "a".into(),
        },
        AssetSource::SurfaceIcon {
            cache_filename: format!("{}.png", "a".repeat(64)),
        },
    ];
    let mutable = [
        // Named by its source icon, not its bytes: an evicted name is written again.
        AssetSource::NativeAppIcon {
            cache_filename: format!("{}.png", "b".repeat(64)),
        },
        AssetSource::ThreadMediaFile {
            thread_id: thread.clone(),
            path: "shots/a.png".into(),
        },
        AssetSource::WorkspaceFile {
            cwd: "/tmp".into(),
            relative_path: "a.png".into(),
        },
        AssetSource::HostMediaFile {
            canonical_path: canonical_path.clone(),
            #[cfg(unix)]
            dev: 1,
            #[cfg(unix)]
            ino: 2,
            mime: "image/png".into(),
            thread_id: Some(thread.clone()),
            allowed_network_root: None,
        },
        AssetSource::ThreadReferencedFile {
            canonical_path,
            #[cfg(unix)]
            dev: 1,
            #[cfg(unix)]
            ino: 2,
            thread_id: thread,
        },
    ];
    for source in &content_addressed {
        assert!(source.is_content_addressed(), "{source:?}");
    }
    for source in &mutable {
        assert!(!source.is_content_addressed(), "{source:?}");
    }
}
