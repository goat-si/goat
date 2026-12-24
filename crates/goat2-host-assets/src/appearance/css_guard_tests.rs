use super::*;

fn code(css: &str) -> Option<CssSanitizerErrorCode> {
    refuse_remote_loads(css).err().map(|r| r.code)
}

const REMOTE: Option<CssSanitizerErrorCode> = Some(CssSanitizerErrorCode::DisallowedResourceUrl);

#[test]
fn every_known_way_to_load_a_file_is_refused() {
    for css in [
        "@import 'https://e.example/a.css';",
        "@import url(https://e.example/a.css);",
        "@IMPORT \"a.css\";",
        "@\\69mport 'a.css';",
        "@\\000069 mport 'a.css';",
        "@im\\port 'a.css';",
        "@/**/import 'a.css'; @import/**/'a.css';",
        "@font-face { font-family: x; src: local(x); }",
        "@namespace 'https://e.example';",
        "@-moz-document url(https://e.example) { a { color: red } }",
        "@media \\73 creen { a { color: red } }",
        ".a { background: url(https://e.example/a.png) }",
        ".a { background: url( 'https://e.example/a.png' ) }",
        ".a { background: URL(//e.example/a.png) }",
        ".a { background: uRl(/api/assets/a.png) }",
        ".a { background: url(a.png) }",
        ".a { background: url() }",
        ".a { background: url('') }",
        ".a { background: url(#) }",
        ".a { background: \\75\\72\\6c(https://e.example/a.png) }",
        ".a { background: \\75 rl(https://e.example/a.png) }",
        ".a { background: u\\rl(https://e.example/a.png) }",
        ".a { background: \\75rl(data:image/png;base64,AA) }",
        ".a { background: url(\\68ttps://e.example/a.png) }",
        ".a { background: url('\\68ttps://e.example/a.png') }",
        ".a { background: url(data\\:image/png;base64,AA) }",
        ".a { background: url('data:image/png\\3b base64,AA') }",
        ".a { background: url('da\\\nta:x') }",
        ".a { background: url(\u{1}data:x) }",
        ".a { background: url('\u{1}https://e.example') }",
        ".a { background: url(/**/data:x) }",
        ".a { background: url(data:x https://e.example) }",
        ".a { background: url('data:x' foo) }",
        ".a { background: url(data:x'y) }",
        ".a { background: url(data:x(y)) }",
        ".a { background: image-set('https://e.example/a.png' 1x) }",
        ".a { background: -webkit-image-set(url(data:x) 1x) }",
        ".a { background: im\\61ge-set('a.png' 1x) }",
        ".a { background: image('a.png') }",
        ".a { background: src('https://e.example/a.png') }",
        ".a { background: SRC(var(--u)) }",
        ".a { background: cross-fade(url(data:x), red) }",
        ".a { background: -moz-element(#x) }",
        ".a { --x: url(https://e.example/a.png) }",
        ".a { color: red; /* url(data:x) */ background: url(https://e.example) }",
        ".a { background: 1url(data:x) url(https://e.example) }",
        ".a { background: url(data:,/*); background: url(https://e.example) /**/ }",
    ] {
        assert_eq!(code(css), REMOTE, "{css}");
    }
}

#[test]
fn text_that_only_looks_like_a_load_is_accepted() {
    for css in [
        "",
        ".a { background: url(data:image/png;base64,iVBORw0KGgo=) }",
        ".a { background: url( 'data:image/svg+xml,<svg xmlns=\"http://www.w3.org/2000/svg\"/>' ) }",
        ".a { background: url(DATA:image/png;base64,AA//BB) }",
        ".a { fill: url(#gradient); stroke: url(\"#b\") }",
        "/* @import 'x'; url(https://e.example) */ .a { color: red }",
        ".a { font-family: 'url(https://e.example)' }",
        ".url { color: red } #import { color: red }",
        ".my-url(x) { color: red }",
        ".a\\:b { color: red }",
        ".a { margin: -.5e3px +1.5E-2em; color: #fff }",
        "@media (min-width: 40em) { .a { color: rgb(1 2 3 / 50%) } }",
        ".한글 { color: red }",
    ] {
        assert_eq!(code(css), None, "{css}");
    }
}

#[test]
fn unfinished_css_is_refused_instead_of_guessed() {
    for css in [
        ".a { color: red",
        ".a { color: red }}",
        ".a { b: (] }",
        "/* open",
        ".a { b: 'open",
        ".a { b: 'line\nbreak' }",
        ".a { color: red } \\",
        ".a { b: 'form\x0cfeed'; display: none }",
    ] {
        assert_eq!(
            code(css),
            Some(CssSanitizerErrorCode::CssParseError),
            "{css:?}"
        );
    }
    assert_eq!(code(".a { background: url(data:x"), REMOTE);
}

#[test]
fn css_may_have_exactly_the_maximum_size() {
    let css = |len: usize| format!("/*{}*/", "x".repeat(len - 4));
    assert_eq!(code(&css(THEME_CSS_MAX_BYTES)), None);
    assert_eq!(
        code(&css(THEME_CSS_MAX_BYTES + 1)),
        Some(CssSanitizerErrorCode::CssTooLarge)
    );
}

#[test]
fn deep_nesting_and_floods_of_at_rules_are_refused() {
    let nested = |n: usize| {
        format!(
            ".a {{ color: {}red{} }}",
            "var(--x,".repeat(n),
            ")".repeat(n)
        )
    };
    assert_eq!(code(&nested(MAX_DEPTH - 1)), None);
    assert_eq!(
        code(&nested(MAX_DEPTH)),
        Some(CssSanitizerErrorCode::CssParseError)
    );
    assert_eq!(code(&"@media all {}".repeat(MAX_AT_RULES)), None);
    assert_eq!(
        code(&"@media all {}".repeat(MAX_AT_RULES + 1)),
        Some(CssSanitizerErrorCode::CssParseError)
    );
}

/// Every spelling of the letters of "url" and "import" an escape allows, around a remote address.
#[test]
fn escaped_spellings_never_pass() {
    let spell = |word: &str, seed: usize| -> String {
        word.chars()
            .enumerate()
            .map(|(i, c)| match (seed >> (2 * i)) & 3 {
                0 => c.to_string(),
                1 => c.to_ascii_uppercase().to_string(),
                2 => format!("\\{:x} ", c as u32),
                _ => format!("\\{:06X}", c as u32),
            })
            .collect()
    };
    for seed in 0..64 {
        let css = format!(".a {{ b: {}(https://e.example) }}", spell("url", seed));
        assert_eq!(code(&css), REMOTE, "{css}");
    }
    for seed in 0..4096 {
        let css = format!("@{} 'https://e.example';", spell("import", seed));
        assert_eq!(code(&css), REMOTE, "{css}");
    }
}

/// Random mixes of the pieces an attack is made of. Whatever passes must hold no remote address outside a string
/// or a comment once a plain reading of the text is taken.
#[test]
fn random_mixes_never_let_a_remote_url_through() {
    let pieces = [
        "url(",
        ")",
        "'",
        "\"",
        "/*",
        "*/",
        "\\",
        "\n",
        "https://e.example",
        "data:x",
        "#a",
        " ",
        "{",
        "}",
        ";",
        "a:",
        "@import",
        "\\75",
        "rl(",
        "(",
        "src(",
        "\r\n",
        "\u{c}",
        "-",
        "1",
        "//",
    ];
    let mut state = 0x9E37_79B9_7F4A_7C15u64;
    let mut next = |n: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state % n as u64) as usize
    };
    let mut accepted = 0;
    // A second reading of the CSS, one piece after the other: a local url, a comment, a string or a whole word. A
    // word is taken whole, so a name that starts earlier (1url, #url, -url) is not the function. A hex escape takes
    // the one space or newline after it.
    let escape = r"\\(?:[0-9a-f]{1,6}\s?|[^\n])";
    let pieces_of = regex::Regex::new(&format!(
        r#"(?s)(url\(\s*(?:data:|\#)[^)]*\)|/\*.*?\*/|"(?:{escape}|\\\n|[^"\\\n])*"|'(?:{escape}|\\\n|[^'\\\n])*')|(?:{escape}|[\w\-\#@])+"#
    ))
    .unwrap();
    let escape = regex::Regex::new(escape).unwrap();
    let loads = regex::Regex::new(
        r"(?:^|[^\w\-#@])(?:url\(\s*https:|src\()|(?:^|[^\\])@import(?:[^\w\-\\]|$)",
    )
    .unwrap();
    let reads_remote = |css: &str| {
        let lines = css
            .replace("\r\n", "\n")
            .replace(['\r', '\u{c}'], "\n")
            .to_ascii_lowercase();
        let plain = pieces_of.replace_all(&lines, |found: &regex::Captures| {
            if found.get(1).is_some() {
                "\u{2}".to_owned()
            } else {
                escape.replace_all(&found[0], "_").into_owned()
            }
        });
        loads.is_match(&plain)
    };
    for bad in [
        "url(https://e.example)",
        "a: url(  https://e.example)",
        "/* ' */ src(",
        "'\\75\n' @import 'https://e.example'",
        "url(data:x) url(https://e.example)",
    ] {
        assert!(reads_remote(bad), "{bad:?}");
    }
    for _ in 0..200_000 {
        let css: String = (0..=next(12)).map(|_| pieces[next(pieces.len())]).collect();
        if refuse_remote_loads(&css).is_ok() {
            accepted += 1;
            assert!(!reads_remote(&css), "{css:?}");
        }
    }
    assert!(accepted > 1_000, "only {accepted} mixes were accepted");
}

#[test]
fn the_sanitizer_and_the_guard_agree_on_local_urls() {
    let ok =
        "[data-slot=\"sidebar\"] { background-image: url(data:image/png;base64,iVBORw0KGgo=); }";
    assert_eq!(checked_theme_css(ok).unwrap(), ok);
    assert!(checked_theme_css(".a { background: url(#dots); }").is_ok());
    for css in [
        ".a { background-image: url(/api/assets/t/a.png); }",
        ".a { background: url(data:,/*); color: red; } .b { background: url(https://e.example) /**/; }",
    ] {
        assert!(checked_theme_css(css).is_err(), "{css}");
    }
    assert_eq!(
        checked_theme_css(".a { display: none; }").unwrap_err().code,
        CssSanitizerErrorCode::ProtectedUiHidden
    );
}
