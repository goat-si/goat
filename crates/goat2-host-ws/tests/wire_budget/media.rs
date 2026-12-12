//! B6 media (#28-30): the real asset route (`goat2_host_assets::assets::router`, mounted in
//! crates/goat2-host/src/server.rs without the snapshot layer) serving a workspace PNG and SVG.

use std::sync::Arc;

use goat2_host_assets::assets::{AssetService, AssetSource};

use crate::gate::{self, Row, lossless, same_sha};
use crate::host;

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
        store,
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
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let base = format!("http://{}", listener.local_addr().expect("addr"));
    let router = goat2_host_assets::assets::router(assets.clone());
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    let client = reqwest::Client::new();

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
    let etag = res
        .headers()
        .get("etag")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let body = res.bytes().await.expect("png body").to_vec();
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

    // #29: the same PNG revalidated with its strong ETag.
    let etag = etag.expect("the asset route sends an ETag");
    let res = client
        .get(format!("{base}{png_url}"))
        .header("if-none-match", &etag)
        .send()
        .await
        .expect("revalidate");
    let status = res.status().as_u16();
    let same_tag = res.headers().get("etag").and_then(|v| v.to_str().ok()) == Some(etag.as_str());
    let body = res.bytes().await.expect("304 body").to_vec();
    rows.push(Row {
        id: 29,
        name: "media-revalidate-304",
        bucket: "B6",
        ring: "C",
        wire: body.len(),
        decoded: body.len(),
        frames: 1,
        projected: body.len(),
        integrity: lossless(
            status == 304 && same_tag && body.is_empty(),
            &format!(
                "304 with the same strong ETag {}",
                etag.trim_matches('"').get(..12).unwrap_or_default()
            ),
            || {
                format!(
                    "status {status}, same ETag {same_tag}, {} body bytes",
                    body.len()
                )
            },
        ),
        path: "GET with If-None-Match: the asset route's strong ETag",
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
