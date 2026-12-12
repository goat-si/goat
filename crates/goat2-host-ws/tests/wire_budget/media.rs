//! B6 media (#28-30): the real asset route (`goat2_host_assets::assets::router`, mounted in
//! crates/goat2-host/src/server.rs without the snapshot layer) serving a workspace PNG and SVG and a
//! thread blob (a tool's screenshot), through a browser-like private cache for the repeat hits of #29.

use std::collections::HashMap;
use std::sync::Arc;

use goat2_contracts::ThreadId;
use goat2_host_assets::assets::{AssetService, AssetSource};
use goat2_host_store::ThreadStore as _;

use crate::gate::{self, Row, lossless, same_sha};
use crate::{data, host};

/// What #29 requires of a content-addressed blob (P14-2): kept a year, private, not asked for again.
const IMMUTABLE: &str = "private, max-age=31536000, immutable";
/// What a workspace file keeps: it can change under its URL, so it revalidates.
const REVALIDATED: &str = "private, max-age=3600";

/// A browser's private HTTP cache, as far as #29 needs it (RFC 9111 with RFC 8246 `immutable`): it keeps a
/// 200 unless `no-store`, and on a reload asks again for every stored response that is not both
/// `immutable` and fresh, conditionally with its `ETag` (Firefox and Safari revalidate fresh
/// subresources on reload; `immutable` is what stops them). No time passes, so a stored max-age > 0 is fresh.
#[derive(Default)]
struct PrivateCache {
    stored: HashMap<String, Stored>,
}

struct Stored {
    etag: Option<String>,
    cache_control: String,
    body: Vec<u8>,
}

/// One load through the cache: the requests it sent, the body bytes they carried, and what the page got.
struct Load {
    requests: usize,
    wire: usize,
    status: Option<u16>,
    body: Vec<u8>,
    /// The `ETag` the cache holds after the load.
    etag: Option<String>,
}

fn header(res: &reqwest::Response, name: &str) -> Option<String> {
    res.headers()
        .get(name)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned)
}

fn immutable_and_fresh(cache_control: &str) -> bool {
    let directives: Vec<String> = cache_control
        .split(',')
        .map(|d| d.trim().to_ascii_lowercase())
        .collect();
    let has = |name: &str| directives.iter().any(|d| d == name);
    has("immutable")
        && !has("no-cache")
        && !has("no-store")
        && directives
            .iter()
            .filter_map(|d| d.strip_prefix("max-age="))
            .filter_map(|v| v.parse::<u64>().ok())
            .any(|age| age > 0)
}

impl PrivateCache {
    fn keep(&mut self, url: &str, etag: Option<String>, cache_control: String, body: Vec<u8>) {
        if !cache_control.to_ascii_lowercase().contains("no-store") {
            self.stored.insert(
                url.to_owned(),
                Stored {
                    etag,
                    cache_control,
                    body,
                },
            );
        }
    }

    /// The page loads `url` again after a reload.
    async fn reload(&mut self, client: &reqwest::Client, url: &str) -> Load {
        let validator = match self.stored.get(url) {
            Some(kept) if immutable_and_fresh(&kept.cache_control) => {
                return Load {
                    requests: 0,
                    wire: 0,
                    status: None,
                    body: kept.body.clone(),
                    etag: kept.etag.clone(),
                };
            }
            Some(kept) => kept.etag.clone(),
            None => None,
        };
        let mut request = client.get(url);
        if let Some(tag) = &validator {
            request = request.header("if-none-match", tag);
        }
        let res = request.send().await.expect("reload");
        let status = res.status().as_u16();
        let (etag, cache_control) = (
            header(&res, "etag"),
            header(&res, "cache-control").unwrap_or_default(),
        );
        let wire = res.bytes().await.expect("reload body").to_vec();
        let (body, etag) = if status == 304 {
            let kept = self
                .stored
                .get_mut(url)
                .expect("a 304 answers a stored response");
            kept.cache_control = cache_control;
            // A 304 must name the stored response: the same strong ETag.
            let same = etag.is_some() && etag == kept.etag;
            (kept.body.clone(), if same { etag } else { None })
        } else {
            self.keep(url, etag.clone(), cache_control, wire.clone());
            (wire.clone(), etag)
        };
        Load {
            requests: 1,
            wire: wire.len(),
            status: Some(status),
            body,
            etag,
        }
    }
}

/// A PNG-shaped file: signature, an IHDR for 640x400, then 48 KiB of incompressible bytes (as a
/// real image's compressed data is).
fn png() -> Vec<u8> {
    let mut out = vec![
        0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 13, b'I', b'H', b'D', b'R',
    ];
    out.extend_from_slice(&640u32.to_be_bytes());
    out.extend_from_slice(&400u32.to_be_bytes());
    out.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
    let mut x: u64 = 0x9e37_79b9_7f4a_7c15;
    for _ in 0..48 * 1024 {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        out.push(x as u8);
    }
    out
}

/// A chart as an agent renders it: axes, a 1 000-point series and labels (about 24 KB of text).
fn svg() -> String {
    let points: Vec<String> = (0..1000)
        .map(|i| format!("{},{}", i, 200 + (i * 37) % 160 - 80))
        .collect();
    let labels: String = (0..20)
        .map(|i| {
            format!(
                "<text x=\"{}\" y=\"395\" class=\"tick\">{}</text>",
                i * 50,
                i * 50
            )
        })
        .collect();
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 1000 400\"><style>.tick{{font:10px sans-serif;fill:#666}}</style><g class=\"axes\"><line x1=\"0\" y1=\"380\" x2=\"1000\" y2=\"380\" stroke=\"#999\"/></g><polyline fill=\"none\" stroke=\"#333\" stroke-width=\"1.5\" points=\"{}\"/>{labels}</svg>",
        points.join(" ")
    )
}

pub async fn rows(rows: &mut Vec<Row>) {
    let (dir, store) = host::store();
    // The workspace lives apart from the host's data dir, whose files the asset route refuses.
    let workspace = tempfile::tempdir().expect("workspace");
    let work = workspace.path().to_path_buf();
    let (png, svg) = (png(), svg());
    std::fs::write(work.join("chart.png"), &png).expect("png");
    std::fs::write(work.join("chart.svg"), &svg).expect("svg");
    let assets = Arc::new(AssetService::new(
        dir.path().join("threads"),
        store.clone(),
        Some(dir.path().to_path_buf()),
    ));
    let mint = |name: &str| {
        assets
            .mint(AssetSource::WorkspaceFile {
                cwd: work.to_string_lossy().into_owned(),
                relative_path: name.into(),
            })
            .expect("mint")
            .relative_url
    };
    let (png_url, svg_url) = (mint("chart.png"), mint("chart.svg"));
    // A tool's screenshot of the same chart, kept as a thread blob (content-addressed).
    let thread = ThreadId::from("media");
    store
        .create(&thread, data::created("Chart the wire", None))
        .expect("create");
    assets
        .put_tool_output_image_blob(&thread, "chart-shot", &png)
        .expect("thread blob");
    let blob = AssetSource::ThreadBlob {
        thread_id: thread.clone(),
        attachment_id: "chart-shot".into(),
    };
    let blob_url = assets.mint(blob.clone()).expect("mint blob").relative_url;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let base = format!("http://{}", listener.local_addr().expect("addr"));
    let router = goat2_host_assets::assets::router(assets.clone());
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    let client = reqwest::Client::new();
    let mut cache = PrivateCache::default();

    // #28: first load of a PNG.
    let res = client
        .get(format!("{base}{png_url}"))
        .header("accept-encoding", "zstd")
        .send()
        .await
        .expect("get png");
    let (status, encoding) = (
        res.status().as_u16(),
        res.headers().get("content-encoding").cloned(),
    );
    let png_etag = res
        .headers()
        .get("etag")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let png_cache_control = header(&res, "cache-control").unwrap_or_default();
    let body = res.bytes().await.expect("png body").to_vec();
    cache.keep(
        &format!("{base}{png_url}"),
        png_etag.clone(),
        png_cache_control.clone(),
        body.clone(),
    );
    let integrity = if status == 200 && encoding.is_none() {
        same_sha("png body == file", &body, &png)
    } else {
        Err(format!("status {status}, encoding {encoding:?}"))
    };
    rows.push(Row {
        id: 28,
        name: "media-png-first-load",
        bucket: "B6",
        ring: "C",
        wire: body.len(),
        decoded: body.len(),
        frames: 1,
        projected: gate::projected_http(&body, false),
        integrity,
        path: "GET /api/assets/{token}/chart.png (48 KiB image, identity: already compressed)",
    });

    // #29: the repeat hits of a reload. The page first loaded the thread blob (stored by the cache);
    // after the reload the app mints both URLs again (its URL cache is gone) and loads them. The blob is
    // content-addressed: the same URL comes back and its immutable copy answers without a request (P14-2).
    // The workspace PNG can change under its URL: it revalidates with its strong ETag (304, no body).
    let first = client
        .get(format!("{base}{blob_url}"))
        .send()
        .await
        .expect("blob first load");
    let blob_status = first.status().as_u16();
    let (blob_etag, blob_cache_control) = (
        header(&first, "etag"),
        header(&first, "cache-control").unwrap_or_default(),
    );
    let blob_body = first.bytes().await.expect("blob body").to_vec();
    cache.keep(
        &format!("{base}{blob_url}"),
        blob_etag.clone(),
        blob_cache_control.clone(),
        blob_body.clone(),
    );
    let blob_again = assets.mint(blob).expect("mint blob again").relative_url;
    let png_again = mint("chart.png");
    let blob_hit = cache.reload(&client, &format!("{base}{blob_again}")).await;
    let png_hit = cache.reload(&client, &format!("{base}{png_again}")).await;
    // A client that kept only the blob's validator still gets a body-less 304 that renews the year.
    let etag = blob_etag.unwrap_or_default();
    let res = client
        .get(format!("{base}{blob_url}"))
        .header("if-none-match", &etag)
        .send()
        .await
        .expect("revalidate blob");
    let (revalidated, revalidated_tag, revalidated_cache_control) = (
        res.status().as_u16(),
        header(&res, "etag"),
        header(&res, "cache-control").unwrap_or_default(),
    );
    let revalidated_body = res.bytes().await.expect("304 body").len();
    let mut broken = Vec::new();
    if blob_status != 200 || blob_body != png {
        broken.push(format!(
            "blob first load {blob_status}, {} B",
            blob_body.len()
        ));
    }
    if blob_cache_control != IMMUTABLE {
        broken.push(format!(
            "blob Cache-Control {blob_cache_control:?}, want {IMMUTABLE:?}"
        ));
    }
    if png_cache_control != REVALIDATED {
        broken.push(format!(
            "workspace PNG Cache-Control {png_cache_control:?}, want {REVALIDATED:?}"
        ));
    }
    if blob_again != blob_url {
        broken.push("a second mint of the blob named another URL (a cache miss)".into());
    }
    if blob_hit.requests != 0 || blob_hit.body != png {
        broken.push(format!(
            "blob repeat hit sent {} request(s), {} B",
            blob_hit.requests, blob_hit.wire
        ));
    }
    if png_again != png_url
        || png_hit.status != Some(304)
        || png_hit.wire != 0
        || png_hit.body != png
        || png_etag.is_none()
        || png_hit.etag != png_etag
    {
        broken.push(format!(
            "workspace PNG reload: same URL {}, status {:?}, {} B, same strong ETag {}",
            png_again == png_url,
            png_hit.status,
            png_hit.wire,
            png_etag.is_some() && png_hit.etag == png_etag
        ));
    }
    if revalidated != 304
        || revalidated_tag.as_deref() != Some(etag.as_str())
        || revalidated_cache_control != IMMUTABLE
        || revalidated_body != 0
    {
        broken.push(format!(
            "blob If-None-Match: status {revalidated}, Cache-Control {revalidated_cache_control:?}, {revalidated_body} B"
        ));
    }
    let wire = blob_hit.wire + png_hit.wire;
    rows.push(Row {
        id: 29,
        name: "media-revalidate-304",
        bucket: "B6",
        ring: "C",
        wire,
        decoded: wire,
        frames: blob_hit.requests + png_hit.requests,
        projected: wire,
        integrity: lossless(
            broken.is_empty(),
            &format!(
                "reload: blob from its immutable copy (0 requests), PNG 304 with the same strong ETag {}",
                etag.trim_matches('"').get(..12).unwrap_or_default()
            ),
            || broken.join("; "),
        ),
        path: "reload: a thread blob minted again (same URL, immutable: no request) and the workspace PNG revalidated (If-None-Match -> 304)",
    });

    // #30: an SVG asked for with zstd; the asset route has no snapshot layer, so it goes as it is today.
    let res = client
        .get(format!("{base}{svg_url}"))
        .header("accept-encoding", "zstd")
        .send()
        .await
        .expect("get svg");
    let (status, encoding) = (
        res.status().as_u16(),
        res.headers()
            .get("content-encoding")
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned),
    );
    let wire_body = res.bytes().await.expect("svg body").to_vec();
    let decoded = match encoding.as_deref() {
        Some("zstd") => zstd::decode_all(wire_body.as_slice()).expect("zstd svg"),
        _ => wire_body.clone(),
    };
    let integrity = if status == 200 {
        same_sha(
            &format!(
                "svg == file ({})",
                encoding.as_deref().unwrap_or("identity today")
            ),
            &decoded,
            svg.as_bytes(),
        )
    } else {
        Err(format!("status {status}"))
    };
    rows.push(Row {
        id: 30,
        name: "media-svg-zstd",
        bucket: "B6",
        ring: "C",
        wire: wire_body.len(),
        decoded: decoded.len(),
        frames: 1,
        projected: gate::projected_http(&decoded, true),
        integrity,
        path: "GET /api/assets/{token}/chart.svg with Accept-Encoding: zstd (no zstd on the asset route today)",
    });
    server.abort();
}
