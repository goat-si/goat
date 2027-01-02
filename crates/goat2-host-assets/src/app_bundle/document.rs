//! An app's bundle as one HTML document. A sandboxed frame has no origin of its own, so it can load no
//! file from the host: the scripts and styles the page names are written into it, and `fetch` answers for
//! the other files of the bundle from data the page carries. Over the network it reaches only the origins the
//! owner allowed.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::sync::LazyLock;

use base64::Engine as _;
use goat2_contracts::goat_app::{GOAT_APP_MAX_BUNDLE_BYTES, GoatAppInvalid, goat_app_mime};
use regex::{Captures, Regex};

/// The bytes of a bundle by path.
pub type Bundle = BTreeMap<String, Vec<u8>>;

/// The base of every URL inside a bundle. The egress lockdown refuses http(s) URLs only, so an
/// `import.meta.url` rewritten to it still reaches the bundle's own `fetch`.
const BUNDLE_URL: &str = "goat-app://bundle/";

/// Most bytes of a page with everything that is written into it. It may name one file many times, and the file is written
/// into it each time. An app of the largest size fits with each of its files in the page once.
const MAX_PAGE_BYTES: usize = 2 * GOAT_APP_MAX_BUNDLE_BYTES as usize;
/// Cap eager base64 inlining of expanded font/image assets into `BUNDLE_FETCH` so bundled media
/// does not inflate initial `srcdoc` HTML parse/RAM before custom-scheme streaming lands.
const MAX_PRELUDE_MEDIA_FILE_BYTES: usize = 256 * 1024;
const MAX_PRELUDE_MEDIA_TOTAL_BYTES: usize = 2 * 1024 * 1024;

fn is_capped_prelude_media(path: &str) -> bool {
    matches!(
        path.rsplit_once('.').map(|(_, ext)| ext),
        Some("woff2" | "ttf" | "otf" | "jpg" | "webp")
    )
}

#[derive(Debug, PartialEq, Eq)]
pub struct AppPage {
    pub html: String,
    /// Runs before the egress lockdown, which cannot replace the `fetch` this locks.
    pub prelude: String,
}

fn invalid<T>(message: impl Into<String>) -> Result<T, GoatAppInvalid> {
    Err(GoatAppInvalid(message.into()))
}

fn too_large<T>() -> Result<T, GoatAppInvalid> {
    invalid("the page is larger than 64 MiB with the files it names written into it")
}

/// What a page has to be before it is installed: it names only files the bundle holds, and no script
/// loads another script file, which the frame could not do.
pub fn check_page(entry: &str, bundle: &Bundle) -> Result<(), GoatAppInvalid> {
    app_page(entry, bundle, &[]).map(|_| ())
}

/// The page `entry`, whose `fetch` reaches `origins`.
pub fn app_page(
    entry: &str,
    bundle: &Bundle,
    origins: &[String],
) -> Result<AppPage, GoatAppInvalid> {
    page_within(MAX_PAGE_BYTES, entry, bundle, origins)
}

fn page_within(
    most: usize,
    entry: &str,
    bundle: &Bundle,
    origins: &[String],
) -> Result<AppPage, GoatAppInvalid> {
    let patterns = PATTERNS.as_ref().or_else(|e| invalid(e.to_string()))?;
    let page = text(entry, bundle)?;
    let mut written = Inliner {
        patterns,
        folder: entry.rsplit_once('/').map_or("", |(folder, _)| folder),
        bundle,
        deferred: String::new(),
        used: vec![entry.to_owned()],
        left: most,
    };
    written.count(page.len())?;
    let mut html = written.inline(page)?;
    let end = html.rfind("</body").unwrap_or(html.len());
    html.insert_str(end, &written.deferred);
    let mut files = serde_json::Map::new();
    let mut capped_media: Vec<(&String, &'static str, &Vec<u8>)> = Vec::new();
    for (path, bytes) in bundle {
        // None: a file of the program beside the page.
        let mime = goat_app_mime(path).filter(|_| !written.used.contains(path));
        if let Some(mime) = mime {
            if is_capped_prelude_media(path) {
                if bytes.len() <= MAX_PRELUDE_MEDIA_FILE_BYTES {
                    capped_media.push((path, mime, bytes));
                }
                continue;
            }
            let data = written.base64(bytes)?;
            files.insert(path.clone(), serde_json::json!([mime, data]));
        }
    }
    // Allocate the eager prelude media budget smallest-first so small icons/fonts are never starved.
    capped_media.sort_by_key(|(path, _, bytes)| (bytes.len(), path.as_str()));
    let mut prelude_media_bytes = 0usize;
    for (path, mime, bytes) in capped_media {
        let next_total = prelude_media_bytes.saturating_add(bytes.len());
        if next_total > MAX_PRELUDE_MEDIA_TOTAL_BYTES {
            break;
        }
        prelude_media_bytes = next_total;
        let data = written.base64(bytes)?;
        files.insert(path.clone(), serde_json::json!([mime, data]));
    }
    let prelude = if files.is_empty() && origins.is_empty() {
        String::new()
    } else {
        let files = serde_json::Value::Object(files).to_string();
        let base = serde_json::json!(format!("{BUNDLE_URL}{}/", written.folder)).to_string();
        let [files_at, base_at, origins_at, rest] = BUNDLE_FETCH;
        format!(
            "{files_at}{}{base_at}{}{origins_at}{}{rest}",
            escape_script(patterns, &files),
            escape_script(patterns, &base),
            serde_json::json!(origins),
        )
    };
    // The files were counted before they were written. This counts what stands around them, too.
    if html.len() + prelude.len() > most {
        return too_large();
    }
    Ok(AppPage { html, prelude })
}

/// `fetch` for the files of the bundle and the allowed origins: before the files, before the base, before the
/// origins, and the rest. A shell that writes the page into a frame page of its own has locked `fetch` there
/// already. Then this changes nothing and must not fail.
const BUNDLE_FETCH: [&str; 4] = [
    "<script>(function(){\"use strict\";var files=",
    ",base=",
    ",origins=",
    ",root=\"goat-app://bundle/\",real=window.fetch,run=Reflect.apply;\
function bundled(input,init){var u=typeof input===\"string\"?input:input&&typeof input.url===\"string\"?input.url:String(input);\
if(/^[a-z][a-z0-9+.-]*:|^\\/\\//i.test(u)&&u.indexOf(root)!==0){\
var asked,to;try{asked=new Request(input,init);to=new URL(asked.url);}catch(e){return Promise.reject(e);}\
if(to.protocol===\"blob:\"||to.protocol===\"data:\"||origins.indexOf(to.origin)>=0)return run(real,window,[asked]);\
return Promise.reject(new TypeError(\"Sandbox network egress blocked\"));}\
var path;try{path=decodeURIComponent(new URL(u,base).pathname).replace(/^\\/+/,\"\");}catch(e){return Promise.reject(e);}\
if(!Object.prototype.hasOwnProperty.call(files,path))return Promise.resolve(new Response(null,{status:404}));\
var raw=atob(files[path][1]),bytes=new Uint8Array(raw.length);for(var i=0;i<raw.length;i++)bytes[i]=raw.charCodeAt(i);\
return Promise.resolve(new Response(bytes,{headers:{\"content-type\":files[path][0]}}));}\
try{Object.defineProperty(window,\"fetch\",{value:bundled,writable:false,configurable:false});}catch(_){}})();</script>",
];

fn text<'a>(path: &str, bundle: &'a Bundle) -> Result<&'a str, GoatAppInvalid> {
    let Some(bytes) = bundle.get(path) else {
        return invalid(format!(
            "the page needs {path}, which the app does not hold"
        ));
    };
    std::str::from_utf8(bytes).or_else(|_| invalid(format!("{path} is not UTF-8 text")))
}

struct Patterns {
    /// A comment, a script or style with its content, or a tag that names a file.
    parts: Regex,
    attribute: Regex,
    css_url: Regex,
    script_import: Regex,
    script_break: Regex,
    style_break: Regex,
}

static PATTERNS: LazyLock<Result<Patterns, regex::Error>> = LazyLock::new(|| {
    Ok(Patterns {
        parts: Regex::new(
            r#"(?is)<!--.*?-->|<script\b((?:[^>"']|"[^"]*"|'[^']*')*)>.*?</script\s*>|<style\b.*?</style\s*>|<(link|img)\b((?:[^>"']|"[^"]*"|'[^']*')*)>"#,
        )?,
        attribute: Regex::new(
            r#"(?s)([^\s"'=<>/]+)(?:\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s"'>]+)))?"#,
        )?,
        css_url: Regex::new(r#"(?i)url\(\s*(?:"([^"]*)"|'([^']*)'|([^)"'\s]+))\s*\)"#)?,
        script_import: Regex::new(r#"(?:\bfrom|\bimport)\s*\(?\s*["'](\.{0,2}/[^"'\s]+\.js)["']"#)?,
        script_break: Regex::new(r"(?i)<(/?script|!--)")?,
        style_break: Regex::new(r"(?i)</(style)")?,
    })
});

/// `code` with nothing that ends or nests a script element. `<` as `\x3C` means the same in a string, a
/// template and a regular expression. Minifiers write these words nowhere else, for this very reason.
fn escape_script<'a>(patterns: &Patterns, code: &'a str) -> Cow<'a, str> {
    patterns.script_break.replace_all(code, r"\x3C$1")
}

struct Inliner<'a> {
    patterns: &'static Patterns,
    folder: &'a str,
    bundle: &'a Bundle,
    /// Classic `defer` scripts, which run after the page is read.
    deferred: String,
    /// Files that are in the document already.
    used: Vec<String>,
    /// The bytes that may still be written into it.
    left: usize,
}

impl Inliner<'_> {
    /// Counts `bytes` before they are written into the page.
    fn count(&mut self, bytes: usize) -> Result<(), GoatAppInvalid> {
        let Some(left) = self.left.checked_sub(bytes) else {
            return too_large();
        };
        self.left = left;
        Ok(())
    }

    fn base64(&mut self, bytes: &[u8]) -> Result<String, GoatAppInvalid> {
        self.count(bytes.len().div_ceil(3) * 4)?;
        Ok(base64::engine::general_purpose::STANDARD.encode(bytes))
    }

    fn inline(&mut self, page: &str) -> Result<String, GoatAppInvalid> {
        let mut out = String::with_capacity(page.len());
        let mut at = 0;
        for part in self.patterns.parts.captures_iter(page) {
            let Some(whole) = part.get(0) else { continue };
            out.push_str(&page[at..whole.start()]);
            at = whole.end();
            match self.part(&part)? {
                Some(written) => out.push_str(&written),
                None => out.push_str(whole.as_str()),
            }
        }
        out.push_str(&page[at..]);
        Ok(out)
    }

    /// The part written anew, or none to keep it.
    fn part(&mut self, part: &Captures<'_>) -> Result<Option<String>, GoatAppInvalid> {
        if let Some(tag) = part.get(1) {
            return self.script(&attributes(self.patterns, tag.as_str()));
        }
        let (Some(name), Some(tag)) = (part.get(2), part.get(3)) else {
            return Ok(None);
        };
        let tag = attributes(self.patterns, tag.as_str());
        if name.as_str().eq_ignore_ascii_case("img") {
            let Some(path) = tag.get("src").and_then(|src| self.path(self.folder, src)) else {
                return Ok(None);
            };
            let data = self.data_url(&path)?;
            return Ok(Some(element("img", &tag, &["src", "srcset"], &data)));
        }
        let rel = tag.get("rel").map(|rel| rel.to_ascii_lowercase());
        let Some(path) = tag
            .get("href")
            .and_then(|href| self.path(self.folder, href))
        else {
            return Ok(None);
        };
        match rel.as_deref() {
            Some("stylesheet") => self.style(&path).map(Some),
            // The file is in the page, or the frame shows no icon.
            Some("modulepreload" | "preload" | "prefetch" | "icon" | "shortcut icon") => {
                Ok(Some(String::new()))
            }
            _ => Ok(None),
        }
    }

    fn script(&mut self, tag: &BTreeMap<String, String>) -> Result<Option<String>, GoatAppInvalid> {
        let Some(path) = tag.get("src").and_then(|src| self.path(self.folder, src)) else {
            return Ok(None);
        };
        let code = text(&path, self.bundle)?;
        if let Some(import) = self
            .patterns
            .script_import
            .captures(code)
            .and_then(|found| found.get(1))
        {
            return invalid(format!(
                "{path} loads {}. Build the app as one script file",
                import.as_str()
            ));
        }
        let url = serde_json::json!(format!("{BUNDLE_URL}{path}")).to_string();
        const OWN_URL: &str = "import.meta.url";
        self.count(code.len() + code.matches(OWN_URL).count() * url.len())?;
        let code = code.replace(OWN_URL, &url);
        let module = tag.get("type").is_some_and(|kind| kind == "module");
        let open = if module {
            "<script type=\"module\">"
        } else {
            "<script>"
        };
        let script = format!("{open}{}</script>", escape_script(self.patterns, &code));
        self.used.push(path);
        if !module && tag.contains_key("defer") {
            self.deferred.push_str(&script);
            return Ok(Some(String::new()));
        }
        Ok(Some(script))
    }

    fn style(&mut self, path: &str) -> Result<String, GoatAppInvalid> {
        let patterns = self.patterns;
        let css = text(path, self.bundle)?;
        self.count(css.len())?;
        let folder = path.rsplit_once('/').map_or("", |(folder, _)| folder);
        let mut refused = None;
        let css = patterns.css_url.replace_all(css, |url: &Captures<'_>| {
            let named = (1..=3).find_map(|i| url.get(i)).map_or("", |m| m.as_str());
            let path = self.path(folder, named);
            // What the app does not hold stays as it is.
            let Some(path) = path.filter(|path| self.bundle.contains_key(path)) else {
                return url[0].to_owned();
            };
            match self.data_url(&path) {
                Ok(data) => format!("url({data})"),
                Err(error) => {
                    refused = Some(error);
                    String::new()
                }
            }
        });
        if let Some(refused) = refused {
            return Err(refused);
        }
        let css = patterns
            .style_break
            .replace_all(&css, r"<\/$1")
            .into_owned();
        self.used.push(path.to_owned());
        Ok(format!("<style>{css}</style>"))
    }

    fn data_url(&mut self, path: &str) -> Result<String, GoatAppInvalid> {
        let Some(bytes) = self.bundle.get(path) else {
            return invalid(format!(
                "the page needs {path}, which the app does not hold"
            ));
        };
        let mime = goat_app_mime(path).unwrap_or("application/octet-stream");
        if is_capped_prelude_media(path) {
            self.used.push(path.to_owned());
        }
        let head = format!("data:{};base64,", mime.replace(' ', ""));
        self.count(head.len())?;
        Ok(head + &self.base64(bytes)?)
    }

    /// The bundle path `url` names from `folder`; none for a URL of another place. `/x` is a file of the
    /// page's own folder, as a build with the default base writes it.
    fn path(&self, folder: &str, url: &str) -> Option<String> {
        let url = url.split(['?', '#']).next().unwrap_or_default();
        if url.is_empty() || url.starts_with("//") || url.contains(':') {
            return None;
        }
        let (start, rest) = match url.strip_prefix('/') {
            Some(rest) => (self.folder, rest),
            None => (folder, url),
        };
        let mut parts: Vec<&str> = start.split('/').filter(|part| !part.is_empty()).collect();
        for part in rest.split('/') {
            match part {
                "" | "." => {}
                ".." => {
                    parts.pop()?;
                }
                part => parts.push(part),
            }
        }
        Some(parts.join("/"))
    }
}

fn attributes(patterns: &Patterns, tag: &str) -> BTreeMap<String, String> {
    patterns
        .attribute
        .captures_iter(tag)
        .map(|found| {
            let value = (2..=4)
                .find_map(|i| found.get(i))
                .map_or("", |m| m.as_str());
            (found[1].to_ascii_lowercase(), value.to_owned())
        })
        .collect()
}

/// `<name>` with its attributes, but for the `without` ones, and `src`.
fn element(name: &str, tag: &BTreeMap<String, String>, without: &[&str], src: &str) -> String {
    let mut out = format!("<{name} src=\"{src}\"");
    for (key, value) in tag
        .iter()
        .filter(|(key, _)| !without.contains(&key.as_str()))
    {
        out.push_str(&format!(" {key}=\"{}\"", value.replace('"', "&quot;")));
    }
    out.push('>');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bundle(files: &[(&str, &str)]) -> Bundle {
        files
            .iter()
            .map(|(path, text)| ((*path).to_owned(), text.as_bytes().to_vec()))
            .collect()
    }

    #[test]
    fn a_built_page_becomes_one_document() {
        let page = r#"<!doctype html><head>
<!-- <script src="./gone.js"></script> -->
<script type="module" crossorigin src="./assets/index.js"></script>
<link rel="modulepreload" href="/assets/index.js">
<link rel="stylesheet" crossorigin href="/assets/index.css">
<script defer src="late.js"></script><script>var kept = "<img src='x.png'>";</script>
</head><body><img alt="a &amp; b" src="logo.png"><img src="https://example.com/x.png"></body>"#;
        let app = bundle(&[
            ("dist/index.html", page),
            (
                "dist/assets/index.js",
                r#"const s="</script><!--";load(new URL("engine.wasm",import.meta.url))"#,
            ),
            ("dist/assets/index.css", "a{background:url(../logo.png)}"),
            ("dist/assets/engine.wasm", "\0asm"),
            ("dist/late.js", "late()"),
            ("dist/logo.png", "png"),
            ("server.py", "run()"),
        ]);
        let origin = "https://api.example.com".to_owned();
        let written = app_page("dist/index.html", &app, &[origin]).unwrap();
        let html = &written.html;
        for part in [
            r#"<script type="module">const s="\x3C/script>\x3C!--";load(new URL("engine.wasm","goat-app://bundle/dist/assets/index.js"))</script>"#,
            "<style>a{background:url(data:image/png;base64,cG5n)}</style>",
            r#"<img src="data:image/png;base64,cG5n" alt="a &amp; b">"#,
            r#"<img src="https://example.com/x.png">"#,
            r#"<!-- <script src="./gone.js"></script> -->"#,
            r#"<script>var kept = "<img src='x.png'>";</script>"#,
            "<script>late()</script></body>",
        ] {
            assert!(html.contains(part), "{part}\n{html}");
        }
        assert!(!html.contains("modulepreload"));
        assert!(
            written
                .prelude
                .contains(r#""dist/assets/engine.wasm":["application/wasm""#)
        );
        assert!(!written.prelude.contains("late.js"));
        assert!(!written.prelude.contains("server.py"));
        assert!(
            written
                .prelude
                .contains(r#"origins=["https://api.example.com"]"#)
        );
        assert_eq!(written.prelude.matches("</script").count(), 1);
    }

    /// A small app that names one file again and again does not become a large page.
    #[test]
    fn a_file_is_written_into_a_page_only_so_often() {
        let (file, urls) = ("x".repeat(1000), "a{background:url(a.png)}".repeat(100));
        let app = |page: &str| {
            let few = &urls[..24];
            let files = [("a.png", file.as_str()), ("a.js", &file), ("few.css", few)];
            let more = [("none.png", ""), ("many.css", &urls), ("index.html", page)];
            bundle(&[files, more].concat())
        };
        let within = |page: &str| page_within(20_000, "index.html", &app(page), &[]);
        let many_urls = "<link rel=stylesheet href=many.css>";
        let quotes = format!("<img src=none.png alt='{}'>", "\"".repeat(100));
        for (part, few, many) in [
            ("<img src=a.png>", 2, 100),
            ("<script src=a.js></script>", 2, 100),
            ("<link rel=stylesheet href=few.css>", 2, 100),
            (many_urls, 0, 1),
            // Without a byte of another file: a long page, and what is written for an empty file.
            ("<p>text</p>", 2, 2000),
            ("<img src=none.png>", 2, 1000),
            (&quotes, 2, 40),
        ] {
            let small = within(&part.repeat(few));
            assert!(small.is_ok(), "{part}: {small:?}");
            let refused = within(&part.repeat(many)).unwrap_err().0;
            assert!(refused.contains("larger than"), "{part}: {refused}");
        }
        let mut real = app(&"<img src=a.png>".repeat(100));
        assert_eq!(check_page("index.html", &real), Ok(()));
        real.insert("a.png".into(), vec![0; 50 << 20]);
        assert!(check_page("index.html", &real).is_err());
    }

    #[test]
    fn a_page_the_frame_could_not_run_is_refused() {
        let page = r#"<script type="module" src="./a.js"></script>"#;
        let refused =
            |files: &[(&str, &str)]| check_page("index.html", &bundle(files)).unwrap_err().0;
        assert!(refused(&[("index.html", page)]).contains("a.js"));
        for import in [
            r#"import{x}from"./b.js""#,
            r#"import("./b.js")"#,
            r#"import "/b.js""#,
        ] {
            let refused = refused(&[("index.html", page), ("a.js", import), ("b.js", "")]);
            assert!(refused.contains("one script file"), "{import}");
        }
        let alone = bundle(&[("index.html", page), ("a.js", "run('./b.json')")]);
        assert_eq!(check_page("index.html", &alone), Ok(()));
    }

    #[test]
    fn large_bundled_fonts_and_images_are_not_eagerly_inlined_into_prelude() {
        let mut app = bundle(&[
            ("index.html", "<link rel=stylesheet href=app.css><p>ok</p>"),
            ("app.css", "@font-face{src:url(fonts/small.woff2)}"),
            ("fonts/small.woff2", "woff2-small"),
            ("images/thumb.webp", "webp-small"),
        ]);
        // Large font exceeds per-file cap; large JPEG exceeds total cap even if split.
        app.insert(
            "fonts/large.ttf".into(),
            vec![b'f'; MAX_PRELUDE_MEDIA_FILE_BYTES + 1],
        );
        for i in 0..10 {
            app.insert(
                format!("images/photo_{i}.jpg"),
                vec![b'j'; MAX_PRELUDE_MEDIA_FILE_BYTES],
            );
        }
        let written = app_page("index.html", &app, &[]).unwrap();
        assert!(written.html.contains("data:font/woff2;base64,"));
        // Already inlined into CSS, so not duplicated into BUNDLE_FETCH.
        assert!(!written.prelude.contains("fonts/small.woff2"));
        // Small unreferenced webp stays available in BUNDLE_FETCH.
        assert!(
            written
                .prelude
                .contains(r#""images/thumb.webp":["image/webp""#)
        );
        // Oversized font is skipped from eager BUNDLE_FETCH inlining.
        assert!(!written.prelude.contains("fonts/large.ttf"));
        // Total prelude media budget caps how many 256 KiB JPEGs are eagerly inlined.
        let inlined_jpegs = (0..10)
            .filter(|i| written.prelude.contains(&format!("images/photo_{i}.jpg")))
            .count();
        assert!(
            inlined_jpegs < 10 && inlined_jpegs > 0,
            "expected budget cap to inline some but not all JPEGs, got {inlined_jpegs}"
        );
    }
}
