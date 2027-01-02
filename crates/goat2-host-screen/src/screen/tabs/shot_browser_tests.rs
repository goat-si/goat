//! Screenshot pixels against a real headless browser: each case finds a colored target in the bytes
//! of the delivered picture, acts on that very pixel through the cell's own API, and reads from the
//! page what received the event and where.

use crate::direct_cdp::test_support::{Server, html, port_or_skip};
use crate::screen::app_port::AppImage;
use crate::screen::child::CellRequest;
use crate::screen::headless_browser::{FallbackTabPort, HeadlessBrowser, HeadlessBrowserConfig};
use crate::screen::relay::{TabPort, TabRelay};
use crate::screen::supervisor::Supervisor;
use serde_json::{Value, json};
use std::sync::Arc;

/// Three 18 px targets, on a busy background with ?busy. The green one is a scroll box: only a scroll that lands
/// inside its 18 px moves it.
const PAGE: &str = r##"<!doctype html><html><body style="margin:0;overflow:hidden;background:#fff">
<canvas id="noise" style="position:absolute;left:0;top:0"></canvas>
<style>.t{position:absolute;width:18px;height:18px;padding:0;border:0}</style>
<button id="a" class="t" style="left:611px;top:433px;background:#f00"></button>
<button id="b" class="t" style="left:811px;top:553px;background:#00f"></button>
<div id="c" style="position:absolute;left:721px;top:421px;width:18px;height:18px;overflow:auto;scrollbar-width:none">
  <div style="height:900px;background:#0f0"></div></div>
<script>
const n = document.getElementById('noise'), busy = location.search === '?busy';
n.width = busy ? innerWidth : 1; n.height = busy ? innerHeight : 1;
const g = n.getContext('2d'), d = g.createImageData(n.width, n.height); let s = 7;
for (let i = 0; i < d.data.length; i += 4) { s = (s * 1103515245 + 12345) >>> 0; const v = 150 + (s >>> 16) % 60;
  d.data[i] = v; d.data[i + 1] = v; d.data[i + 2] = v; d.data[i + 3] = 255; }
g.putImageData(d, 0, 0);
window.log = [];
for (const kind of ['mousedown', 'mouseup', 'click'])
  addEventListener(kind, (e) => { const at = document.elementFromPoint(e.clientX, e.clientY);
    log.push([kind, at && at.id, e.clientX, e.clientY]); }, true);
</script></body></html>"##;

const RED: [u8; 3] = [255, 0, 0];
const BLUE: [u8; 3] = [0, 0, 255];
const GREEN: [u8; 3] = [0, 255, 0];

struct Rig {
    port: Arc<FallbackTabPort>,
    supervisor: Supervisor,
    url: String,
    turn: std::sync::atomic::AtomicUsize,
}

impl Rig {
    async fn start() -> Option<Self> {
        Self::page(PAGE).await
    }

    async fn page(page: &'static str) -> Option<Self> {
        port_or_skip()?;
        let data = std::env::temp_dir().join("goat2-shot-browser-test");
        let config = HeadlessBrowserConfig::from_vars(
            None,
            std::env::var_os("GOAT2_DIRECT_CDP_TEST_BROWSER"),
            None,
            &data,
        )?;
        let relay = TabRelay::new().disabled();
        relay.set_environment("env".to_owned());
        let port = Arc::new(FallbackTabPort::new(
            Arc::new(relay),
            Some(Arc::new(HeadlessBrowser::new(config))),
        ));
        let server = Server::start(html(page)).await;
        let supervisor =
            Supervisor::with_app_engine(crate::screen::test_support::ensure_helper(), None)
                .with_tab_port(Some(port.clone() as Arc<dyn TabPort>))
                .with_browser_policy(Arc::new(
                    crate::screen::browser_policy::AllowAllBrowserPolicy,
                ));
        Some(Self {
            port,
            supervisor,
            url: server.url("/"),
            turn: std::sync::atomic::AtomicUsize::new(0),
        })
    }

    /// Runs one cell on a fresh page with this viewport and returns its value and its pictures.
    async fn cell(&self, view: (u32, u32, u32, bool), body: &str) -> (Value, Vec<AppImage>) {
        let turn = self.turn.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.cell_in(&format!("turn-{turn}"), view, body).await
    }

    /// [Self::cell] in a named turn; its pictures count as seen by the agent.
    async fn cell_in(
        &self,
        turn: &str,
        view: (u32, u32, u32, bool),
        body: &str,
    ) -> (Value, Vec<AppImage>) {
        let cell = self.turn.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let code = format!(
            "const t = await screen.openTab({{ url: '{}{}' }}); \
             await t.emulate({{ viewport: {{ width: {}, height: {}, deviceScaleFactor: {} }} }}); \
             await t.reload(); await t.waitFor({{ load: 'load' }}); \
             const log = async () => JSON.parse(await t.evaluate('JSON.stringify(window.log)')); \
             const run = async () => {{ {body} }}; const out = await run(); await t.close(); return out;",
            self.url,
            if view.3 { "?busy" } else { "" },
            view.0,
            view.1,
            view.2
        );
        self.run(turn, cell, &code).await
    }

    async fn run(&self, turn: &str, cell: usize, code: &str) -> (Value, Vec<AppImage>) {
        let ticket = self.supervisor.admit("t").unwrap();
        let images = ticket.images();
        let attached = ticket.attached_recorder();
        let request = CellRequest {
            brain_deadline: None,
            binding_hints: &crate::screen::ScreenBindingHints::EMPTY,
            upload_roots: &[],
            run_id: "run",
            turn_id: turn,
            cell_id: &format!("cell-{cell}"),
            code,
            reset: true,
            limits: json!({}),
            wall_ms: 60_000,
            mode: crate::screen::goat_port::CellMode::Screen,
            code_ctx: None,
        };
        let result = self.supervisor.run(ticket, request).await.unwrap();
        assert_eq!(result.frame["status"], "completed", "{}", result.frame);
        let held = std::mem::take(&mut *images.lock().unwrap());
        attached(&held);
        (result.frame["value"].clone(), held)
    }
}

/// The middle of a color in the delivered picture.
fn middle(image: &AppImage, color: [u8; 3]) -> (f64, f64) {
    let pixels = image::load_from_memory(&image.bytes).unwrap().to_rgb8();
    let (mut n, mut x, mut y) = (0.0, 0.0, 0.0);
    for (px, py, pixel) in pixels.enumerate_pixels() {
        if pixel.0.iter().zip(color).all(|(a, b)| a.abs_diff(b) <= 70) {
            n += 1.0;
            x += f64::from(px) + 0.5;
            y += f64::from(py) + 0.5;
        }
    }
    assert!(n > 8.0, "the target is not in the picture ({n} pixels)");
    ((x / n).floor(), (y / n).floor())
}

fn near(event: &Value, id: &str, css: (f64, f64), slack: f64) {
    let (x, y) = (event[2].as_f64().unwrap(), event[3].as_f64().unwrap());
    assert_eq!(event[1], id, "{event}");
    assert!(
        (x - css.0).abs() <= slack && (y - css.1).abs() <= slack,
        "{event} should be within {slack} of {css:?}"
    );
}

/// The options of one screenshot, the viewports it is taken on, and whether it must be a JPEG.
const SHOTS: [(&str, &str); 6] = [
    ("whole", "{ detail: 'auto' }"),
    ("high detail", "{ detail: 'high' }"),
    ("scale", "{ scale: 0.5 }"),
    (
        "crop",
        "{ crop: { x: 560, y: 380, width: 320, height: 240 } }",
    ),
    (
        "uneven crop",
        "{ crop: { x: 557.5, y: 383.25, width: 331, height: 217 } }",
    ),
    (
        "crop and scale",
        "{ crop: { x: 560, y: 380, width: 320, height: 240 }, scale: 0.5 }",
    ),
];

#[tokio::test(flavor = "multi_thread")]
async fn pixels_of_every_delivered_picture_click_drag_and_scroll_the_right_element() {
    let Some(rig) = Rig::start().await else {
        return;
    };
    let (a, b) = ((620.0, 442.0), (820.0, 562.0));
    for (view, shots) in [
        // Under the limit at 1x, over it at 1x, over it at 2x, and too busy for a PNG reply.
        ((840, 580, 1, false), &SHOTS[..1]),
        ((1440, 600, 1, false), &SHOTS[..]),
        ((840, 580, 2, false), &SHOTS[..]),
        ((1440, 900, 2, true), &SHOTS[..1]),
    ] {
        for (name, options) in shots {
            let (meta, images) = rig
                .cell(view, &format!("return await t.screenshot({options});"))
                .await;
            let image = images.last().expect("a picture");
            let (red, blue, green) = (
                middle(image, RED),
                middle(image, BLUE),
                middle(image, GREEN),
            );
            let long = meta["pixelWidth"]
                .as_u64()
                .unwrap()
                .max(meta["pixelHeight"].as_u64().unwrap());
            assert!(
                long <= if *name == "high detail" { 2048 } else { 1280 },
                "{name} {view:?}: {meta}"
            );
            if view.3 {
                assert_eq!(meta["mimeType"], "image/jpeg", "{name}: {meta}");
            }
            // The published numbers describe the same mapping the host uses.
            let per = meta["pointsPerPixel"]["x"].as_f64().unwrap();
            let start = meta["crop"]["x"].as_f64().unwrap_or(0.0);
            assert!(
                (start + red.0 * per - a.0).abs() <= per + 1.0,
                "{name} {view:?}: {meta}"
            );
            let slack = per + 1.0;
            let body = format!(
                "const shoot = () => t.screenshot({options}); \
                 await shoot(); await t.click([{}, {}]); await t.click([{}, {}]); \
                 await t.drag([{}, {}], [{}, {}]); \
                 await shoot(); await t.scroll([{}, {}], 'down', 1); \
                 await shoot(); await t.hover([{}, {}]); \
                 await t.click({{ x: 620, y: 442 }}); \
                 const top = await t.evaluate(\"document.getElementById('c').scrollTop\"); \
                 return {{ log: await log(), top }};",
                red.0,
                red.1,
                blue.0,
                blue.1,
                red.0,
                red.1,
                blue.0,
                blue.1,
                green.0,
                green.1,
                blue.0,
                blue.1,
            );
            let (out, _) = rig.cell(view, &body).await;
            let log = out["log"].as_array().unwrap();
            let kinds: Vec<&str> = log.iter().map(|e| e[0].as_str().unwrap()).collect();
            let of = |kind: &str| log.iter().filter(|e| e[0] == kind).collect::<Vec<_>>();
            let context = format!("{name} {view:?}: {kinds:?}");
            let clicks = of("click");
            assert!(clicks.len() >= 3, "{context}");
            near(clicks[0], "a", a, slack);
            near(clicks[1], "b", b, slack);
            near(clicks[clicks.len() - 1], "a", a, 0.0);
            near(of("mousedown")[2], "a", a, slack);
            near(of("mouseup")[2], "b", b, slack);
            assert!(out["top"].as_f64().unwrap() > 0.0, "{context}");
        }
    }
    rig.port.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn element_handles_logical_points_and_older_pictures_keep_working() {
    let Some(rig) = Rig::start().await else {
        return;
    };
    for dpr in [1, 2] {
        let view = (1440, 600, dpr, false);
        let (_, images) = rig.cell(view, "return await t.screenshot();").await;
        let red = middle(images.last().unwrap(), RED);
        let body = format!(
            "const obs = await t.observe({{ screenshot: {{ scale: 0.5 }} }}); \
             const button = obs.text.split('\\n').findIndex((l) => l.includes('button')) + 1; \
             await t.click(obs.ref(button)); \
             const whole = await t.screenshot(); \
             const other = await screen.tab((await screen.listTabs()).tabs.find((e) => e.url.startsWith('http://127.0.0.1'))); \
             await other.screenshot({{ crop: {{ x: 0, y: 0, width: 200, height: 100 }} }}); \
             await t.click([{}, {}]); \
             const refused = async (send) => {{ try {{ await send(); return 'sent'; }} catch (e) {{ return [e.code, e.nothingSent]; }} }}; \
             const outside = await refused(() => t.click([{}, 5])); \
             const batch = await refused(() => t.batch([{{ method: 'click', target: {{ x: 820, y: 562 }} }}, \
               {{ method: 'click', target: [99999, 5] }}])); \
             const before = (await log()).filter((e) => e[0] === 'click'); \
             await t.reload(); await t.waitFor({{ load: 'load' }}); \
             const moved = await refused(() => t.click([{}, {}])); \
             return {{ before, outside, batch, moved, after: await log() }};",
            red.0, red.1, 5000, red.0, red.1,
        );
        let (out, _) = rig.cell(view, &body).await;
        let clicks = out["before"].as_array().unwrap();
        assert_eq!(clicks.len(), 2, "the refused points sent nothing: {out}");
        near(&clicks[0], "a", (620.0, 442.0), 1.0);
        near(&clicks[1], "a", (620.0, 442.0), 3.0);
        assert_eq!(out["outside"], json!(["invalid_argument", true]));
        assert_eq!(out["batch"], json!(["invalid_argument", true]));
        assert_eq!(out["moved"], json!(["stale_reference", true]));
        assert_eq!(out["after"], json!([]));
    }
    rig.port.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn two_viewports_share_a_sheet_and_a_repeated_picture_is_left_out() {
    let Some(rig) = Rig::start().await else {
        return;
    };
    let (out, images) = rig
        .cell(
            (1280, 800, 1, false),
            "const wide = await t.screenshot({ scale: 0.5 }); \
             await t.emulate({ viewport: { width: 900, height: 700 } }); \
             const narrow = await t.screenshot(); \
             return await screen.contactSheet({ wide, narrow })",
        )
        .await;
    assert_eq!(images.len(), 3);
    let sheet = images.last().unwrap();
    assert_eq!(out["imageRef"], sheet.image_ref.as_str());
    let pixels = image::load_from_memory(&sheet.bytes).unwrap().to_rgb8();
    for (at, color) in [(0, RED), (1, BLUE)] {
        let cell = &out["cells"][at];
        let n = |key: &str| cell[key].as_u64().unwrap() as u32;
        let found = (n("y")..n("y") + n("height"))
            .flat_map(|y| (n("x")..n("x") + n("width")).map(move |x| (x, y)))
            .filter(|(x, y)| {
                let pixel = pixels.get_pixel(*x, *y).0;
                pixel.iter().zip(color).all(|(a, b)| a.abs_diff(b) <= 90)
            })
            .count();
        assert!(found > 4, "{cell}: {found}");
    }

    let view = (1280, 800, 1, false);
    let look = "return await t.screenshot({ dedupe: true })";
    let (first, images) = rig.cell_in("one-turn", view, look).await;
    assert!(
        first["imageRef"].is_string() && images.len() == 1,
        "{first}"
    );
    let (second, images) = rig
        .cell_in(
            "one-turn",
            view,
            "const shot = await t.screenshot({ dedupe: true }); await t.click([620, 442]); \
             return { shot, log: await log() }",
        )
        .await;
    let hash = first["hash"].as_str().unwrap();
    assert_eq!(
        second["shot"],
        json!({"unchanged": format!("unchanged (hash={hash})")})
    );
    assert!(images.is_empty());
    near(&second["log"][2], "a", (620.0, 442.0), 1.0);
    // Another turn starts with nothing seen.
    let (third, images) = rig.cell(view, look).await;
    assert!(
        third["imageRef"].is_string() && images.len() == 1,
        "{third}"
    );
    rig.port.shutdown().await;
}

const RESPONSIVE: &str = r##"<!doctype html><meta name="viewport" content="width=device-width, initial-scale=1">
<style>
body { margin:0; background:#fff; height:1900px; font:24px sans-serif }
header { background:#164682; color:white; padding:2em }
aside { position:absolute; right:0; top:0; width:16px; height:100vh; background:blue }
footer { position:absolute; top:1840px; height:60px; width:100%; background:green }
input { position:absolute; top:1600px; left:10px; background:red; width:160px;height:48px }
@media(max-width:500px) { header { background:#126655 } }
</style>
<header>GOAT browser capture</header>
<noscript><span style="position:absolute;left:20px;top:1720px;font:24px sans-serif">4111 1111 1111 1111</span></noscript>
<aside></aside><input type=password value="masked"><footer></footer>
<script>document.querySelector("header").textContent += " / " + innerWidth + " x " + innerHeight + " @ " + devicePixelRatio;</script>"##;

#[tokio::test]
async fn responsive_capture_matches_emulated_pixels() {
    let Some(rig) = Rig::page(RESPONSIVE).await else {
        return;
    };
    for (w, h, dpr, mobile) in [(1440, 900, 1, false), (390, 844, 2, true)] {
        let (meta, images) = rig.run("responsive",w as usize,&format!(r#"
            const t = await screen.openTab({{ url: '{}' }});
            await t.emulate({{ viewport: {{ width: {w}, height: {h}, deviceScaleFactor: {dpr}, isMobile: {mobile} }} }});
            await t.reload();
            await t.waitFor({{ load: 'load' }});
            const metrics = await t.evaluate('JSON.stringify([innerWidth, innerHeight, devicePixelRatio])');
            const shot = await t.screenshot();
            const high = await t.screenshot({{detail:'high'}});
            await t.close();
            return {{ metrics, shot, high }};
        "#, rig.url)).await;
        assert_eq!(meta["metrics"], json!([w, h, dpr]).to_string());
        for key in ["shot", "high"] {
            let shot = &meta[key];
            assert_eq!(shot["width"], w * dpr, "{meta}");
            assert_eq!(shot["height"], h * dpr);
            let image = images
                .iter()
                .find(|img| img.image_ref == shot["imageRef"])
                .unwrap();
            let rgb = image::load_from_memory(&image.bytes).unwrap().to_rgb8();
            assert_eq!(rgb.dimensions(), (w * dpr, h * dpr));
            assert_eq!(rgb.get_pixel(w * dpr - 4, h * dpr - 4).0, BLUE);
        }
    }
    rig.port.shutdown().await;
}

#[tokio::test]
async fn responsive_capture_full_document_masks_below_fold() {
    let Some(rig) = Rig::page(RESPONSIVE).await else {
        return;
    };
    let (meta, images) = rig
        .cell(
            (900, 600, 1, false),
            "return await t.screenshot({fullPage:true, detail:'high'});",
        )
        .await;
    assert_eq!(meta["fullPage"], true);
    let rgb = image::load_from_memory(&images[0].bytes).unwrap().to_rgb8();
    assert_eq!(rgb.dimensions(), (900, 1900));
    assert_eq!(rgb.get_pixel(50, 1620).0, [128; 3]);
    assert_eq!(rgb.get_pixel(50, 1890).0, [0, 128, 0]);
    rig.port.shutdown().await;
}

#[tokio::test]
async fn responsive_capture_saves_png_without_holding_an_image() {
    let Some(rig) = Rig::page(RESPONSIVE).await else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    // The answer names the file by its real path, and the temp folder of macOS lies behind a link.
    let path = dir.path().canonicalize().unwrap().join("page.png");
    let (meta, images) = crate::screen::screenshot_save::scope(
        Some(dir.path()),
        None,
        &[dir.path().canonicalize().unwrap()],
        rig.cell(
            (900, 600, 1, false),
            r#"
            await t.emulate({javaScriptEnabled:false});
            await t.reload();
            await t.waitFor({load:'load'});
            return await t.screenshot({path:'page.png',fullPage:true,includeImage:false});"#,
        ),
    )
    .await;
    assert!(images.is_empty());
    let bytes = std::fs::read(&path).unwrap();
    assert_eq!(
        meta,
        json!({"path":path,"width":900,"height":1900,"bytes":bytes.len()})
    );
    let rgb = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png)
        .unwrap()
        .to_rgb8();
    assert_eq!(rgb.dimensions(), (900, 1900));
    assert_eq!(rgb.get_pixel(50, 1620).0, [128; 3]);
    assert_eq!(
        rgb.get_pixel(30, 1730).0,
        [128; 3],
        "visible noscript text is classified too"
    );
    rig.port.shutdown().await;
}

#[tokio::test]
async fn a_jpg_path_saves_a_masked_jpeg_and_a_path_must_match_the_format() {
    let Some(rig) = Rig::page(RESPONSIVE).await else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().canonicalize().unwrap().join("page.jpg");
    let (meta, _) = crate::screen::screenshot_save::scope(
        Some(dir.path()),
        None,
        &[dir.path().canonicalize().unwrap()],
        rig.cell(
            (900, 600, 1, false),
            r#"
            const codes = [];
            for (const o of [{path:'x.png',format:'jpeg'},{path:'x.jpg',format:'png'},{path:'x.png',quality:80},{path:'x.gif'}])
              try { await t.screenshot({...o,includeImage:false}); codes.push('accepted'); } catch (e) { codes.push(e.code); }
            const saved = await t.screenshot({path:'page.jpg',format:'jpeg',quality:95,fullPage:true,includeImage:false});
            return { codes, saved };"#,
        ),
    )
    .await;
    assert_eq!(
        meta["codes"],
        json!([
            "invalid_argument",
            "invalid_argument",
            "invalid_argument",
            "permission_denied"
        ])
    );
    let bytes = std::fs::read(&path).unwrap();
    assert_eq!(
        meta["saved"],
        json!({"path":path,"width":900,"height":1900,"bytes":bytes.len()})
    );
    let rgb = image::load_from_memory_with_format(&bytes, image::ImageFormat::Jpeg)
        .unwrap()
        .to_rgb8();
    assert_eq!(rgb.dimensions(), (900, 1900));
    assert!(
        rgb.get_pixel(50, 1620)
            .0
            .iter()
            .all(|c| c.abs_diff(128) <= 6),
        "the masks are in the saved file"
    );
    rig.port.shutdown().await;
}

#[tokio::test]
async fn responsive_capture_rejects_path_escape() {
    let Some(rig) = Rig::page(RESPONSIVE).await else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let (codes, images) = crate::screen::screenshot_save::scope(
        Some(dir.path()),
        None,
        &[dir.path().canonicalize().unwrap()],
        rig.cell(
            (900, 600, 1, false),
            r#"
        const errors = [];
        for (const path of ["../escape.png","/outside.png"]) {
          try { await t.screenshot({path,includeImage:false}); errors.push("accepted"); }
          catch (e) { errors.push(e.code); }
        }
        return errors;
    "#,
        ),
    )
    .await;
    assert!(images.is_empty());
    assert_eq!(codes, json!(["permission_denied", "permission_denied"]));
    rig.port.shutdown().await;
}

#[tokio::test]
async fn responsive_capture_respects_disabled_scripts_through_freeze_and_reset() {
    let Some(rig) = Rig::page(RESPONSIVE).await else {
        return;
    };
    let (titles, _) = rig
        .cell(
            (900, 600, 1, false),
            r#"
        const read = async () => {
          await t.reload();
          await t.waitFor({load:'load'});
          return await t.evaluate('document.querySelector("header").textContent');
        };
        await t.emulate({javaScriptEnabled:false});
        const before = await read();
        await t.screenshot();
        const after = await read();
        await t.emulate({reset:true});
        return [before,after,await read()];
    "#,
        )
        .await;
    assert_eq!(titles[0], "GOAT browser capture");
    assert_eq!(titles[1], titles[0]);
    assert_ne!(titles[2], titles[0]);
    rig.port.shutdown().await;
}

/// A clock that is drawn twice a second, and things a button acts on that an observation says nothing about.
const FILES: &str = r##"<!doctype html><main tabindex="-1"><form><input id="live" type="radio" name="parentElement" hidden>
<p id="clock">Now </p></form></main><iframe id="order" srcdoc="<p>Order</p>"></iframe><ul><li id="ann" role="option"
aria-selected="true"><span>Ann</span><li id="bob" role="option"><span>Bob</span></ul><div id="photo"></div>
<input id="note" value="yes"><input id="send" type="button" value="Approve"><script>
const button = send, field = note, node = clock.appendChild(document.createTextNode('')), event = document.createElement('p');
const time = (ahead) => new Date(Date.now() + ahead).toTimeString().slice(0, 8), show = (ahead, who = '') => { node.data = who + time(ahead); };
let draw = () => show(0), half = 0, ticks = 1;
draw(); setInterval(() => { draw(); if (half ^= 1) dispatchEvent(new Event('tick')); }, 500);
const afterTick = (change) => new Promise((done) => addEventListener('tick', () => queueMicrotask(() => done(change())), { once: true }));
const reload = () => new Promise((done) => { order.onload = done; order.contentWindow.location.reload(); });
const settle = async () => { for (; ticks > 0; ticks -= 1) await afterTick(() => 1); ticks = 1; };
const hurry = async () => { for (const s of [1, 2, 3, 4, 5]) { show(s * 1000); await 0; } };
const log = (entries) => {
  const rows = entries.map(() => document.createElement('div')); document.body.replaceChildren(button, ...rows);
  draw = () => rows.forEach((row, i) => { row.textContent = time(entries[i]); });
};
const motion = (ahead) => { event.textContent = 'Motion ' + time(ahead); };
const latest = () => { draw = () => {}; motion(0); document.body.replaceChildren(field, button, event); };
const child = document.createElement('iframe');
const framed = (role) => new Promise((done) => {
  Object.assign(child, { onload: done, src: location.href.replace('127.0.0.1', 'localhost') + '#' + role }); document.body.append(child);
});
const ask = () => new Promise((done) => { onmessage = done; child.contentWindow.postMessage(1, '*'); });
if (location.hash === '#clock') document.body.replaceChildren(clock);
if (location.hash === '#form') {
  draw = () => {}; document.body.replaceChildren(field);
  onmessage = (e) => { field.value = 'no'; e.source.postMessage(1, '*'); };
}
</script>"##;

#[tokio::test(flavor = "multi_thread")]
async fn a_ref_outlives_a_ticking_clock_and_no_other_change() {
    let Some(rig) = Rig::page(FILES).await else {
        return;
    };
    let code = r#"const [held, changed] = [[], []], tick = (change) => t.evaluate('afterTick(() => (' + change + '))');
        const click = async (change, send = 2, read = { interactiveOnly: true }) => {
            await t.evaluate('settle()'); const seen = await t.observe(read);
            await tick(change);
            return t.click(seen.ref(send)).then(() => 'clicked', (e) => e.code);
        };"#;
    let unseen = r#"held.push(await click('1', 5, {}), await click('1'));
        for (const change of ['ann.ariaSelected = null, bob.ariaSelected = true',
            'send.setAttribute("value", "Reject")', 'photo.style.background = "blue"',
            'note.value = "no"', 'live.checked = true', 'reload()',
            'bob.firstChild.textContent = "Dan", bob.firstChild.textContent = "Bob"']) changed.push(await click(change));"#;
    let jumps = r#"for (const change of ['hurry()', 'show(-1000)', 'node.data = "01:02:03"', 'show(1000, "Bob ")'])
            changed.push(await click('ticks = 3, ' + change));
        held.push(await click('1'));"#;
    let events = r#"for (const [page, send, ...changes] of [['ann.append(clock)', 2, '1'], ['log([0, 1000])', 1, '1'],
            ['log([0, 0])', 1, '1'], ['latest(), document.body.append(time(2000))', 2, 'motion(0)'],
            ['latest()', 2, '1', 'motion(-3000)'], ['latest()', 2, 'motion(9000)', 'motion(8000)']])
            changed.push(await changes.reduce((last, change) => last.then(() => click(change, send)), t.reload().then(() => t.evaluate(page))));"#;
    let no_clock = r#"await t.evaluate('latest()'); held.push(await click('1'));
        changed.push(await click('motion(9000)'), await click('event.textContent = event.textContent'));
        held.push(await click('field.value = "no"'));"#;
    let frames = r#"await t.evaluate('latest(), framed("clock")'); held.push(await click('1'), await click('1'));
        changed.push(await click('field.value = "no"'));
        await t.reload().then(() => t.evaluate('framed("form")')); held.push(await click('1'));
        changed.push(await click('ask()'));"#;
    for (rest, held, changed) in [
        (unseen, 2, 7),
        (jumps, 1, 4),
        (events, 0, 6),
        (no_clock, 2, 2),
        (frames, 3, 2),
    ] {
        let code = format!("{code}{rest} return {{ held, changed }};");
        let (out, _) = rig.cell((800, 600, 1, false), &code).await;
        let [held, changed] = [vec!["clicked"; held], vec!["stale_ref"; changed]];
        assert_eq!(out, json!({"held": held, "changed": changed}));
    }
}

#[tokio::test]
async fn builtin_claim_waits_for_the_viewer_then_reclaims_the_page() {
    use super::tests::completed_cell;
    use crate::direct_cdp::test_support::soon;
    use goat2_contracts::{ThreadId, screen_relay::ScreenTabRequest::*};
    let Some(rig) = Rig::page("<button>Save</button>").await else {
        return;
    };
    let thread = ThreadId::new("t");
    let run = |id, code| completed_cell(&rig.supervisor, "handoff", id, code);
    let open = format!(
        "globalThis.tab = await screen.openTab({{url:'{}'}});",
        rig.url
    );
    let before = format!("{open} globalThis.old = (await tab.observe()).ref(1);");
    run("before", &before).await;
    let tab_ref = rig.port.resolve_live_tab(&thread, None).unwrap();
    let take = HumanTakeControl {
        tab_ref: tab_ref.clone(),
    };
    let send = |op| rig.port.send(&thread, op, soon());
    send(take).await;
    let claim = r#"
        const attempt = call => call().then(() => "ok", e =>
            [e.code, e.nextStep.includes("wait"), e.nextStep.includes("tab.claim()"), e.nextStep.includes("tab.observe()")]);
        const before = await attempt(() => tab.reload());
        const claimed = await attempt(() => screen.claimTab({engine:"builtin", tabId:tab.tabId}));
        return [before, claimed, (await screen.listTabs()).tabs[0].controller];
    "#;
    let held = run("held", claim).await;
    send(HumanReleaseControl { tab_ref }).await;
    let released = run("released", claim).await;
    let check = r#"
        const result = call => call().then(() => "ok", e => e.code);
        const click = await result(() => tab.click(old));
        const blind = await result(() => tab.reload());
        await tab.observe();
        return [click, blind, await result(() => tab.reload())];
    "#;
    let stale = run("check", check).await;
    rig.port.shutdown().await;
    let wait = json!(["user_in_control", true, false, true]);
    let claim = json!(["not_in_control", false, true, true]);
    assert_eq!(held.frame["value"], json!([wait, wait, "human"]));
    assert_eq!(released.frame["value"], json!([claim, "ok", "agent"]));
    let guarded = json!(["stale_ref", "stale_generation", "ok"]);
    assert_eq!(stale.frame["value"], guarded);
}
