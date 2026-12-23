use super::*;

const SECRET: &str = "s3cr3t-lïve-valüe";

/// Stands in for the shared rules: `tok_` and at least eight letters, and private key blocks.
fn rules() -> RedactText {
    Box::new(|text| {
        let mut out = String::new();
        let mut rest = text;
        while let Some(at) = rest.find("tok_") {
            let body = &rest[at + 4..];
            let len = body
                .find(|c: char| !c.is_ascii_alphanumeric())
                .unwrap_or(body.len());
            out.push_str(&rest[..at]);
            out.push_str(if len >= 8 {
                "[REDACTED]"
            } else {
                &rest[at..at + 4 + len]
            });
            rest = &body[len..];
        }
        out.push_str(rest);
        while let Some(from) = out.find("-----BEGIN") {
            let Some(len) = out[from..].find("-----END KEY-----") else {
                break;
            };
            out.replace_range(from..from + len + 17, "[REDACTED]");
        }
        out
    })
}

fn redactor() -> StreamingPipeRedactor {
    StreamingPipeRedactor::new([SECRET.as_bytes().to_vec()], 0, rules())
}

fn stream<'a>(chunks: impl IntoIterator<Item = &'a [u8]>) -> (Vec<u8>, usize) {
    let mut redactor = redactor();
    let mut out = Vec::new();
    for chunk in chunks {
        out.extend(redactor.push(chunk));
    }
    let early = out.len();
    out.extend(redactor.finish());
    (out, early)
}

/// Several windows of text with secrets next to multi-byte characters, across lines and at the end.
fn sample() -> String {
    let mut text = String::new();
    for i in 0..400 {
        text.push_str(&format!("line {i} é{SECRET}é tok_abcdefgh{i} 한글\n"));
        if i % 40 == 7 {
            text.push_str("-----BEGIN KEY-----\nAAAA\nBBBB\n-----END KEY-----\n");
        }
    }
    text.push_str(SECRET);
    text
}

#[test]
fn any_split_gives_the_same_clean_output() {
    let sample = sample();
    let whole = redactor().redact(sample.as_bytes());
    let text = String::from_utf8(whole.clone()).unwrap();
    assert!(!text.contains(SECRET) && !text.contains("tok_") && !text.contains("BBBB"));
    for size in [1, 2, 3, 7, 64, 4095, 4096, 4097, 8192] {
        let (out, early) = stream(sample.as_bytes().chunks(size));
        assert!(out == whole, "chunks of {size}");
        assert!(
            early > 0,
            "chunks of {size}: nothing was released before the end"
        );
    }
}

#[test]
fn a_secret_split_at_every_offset_never_shows() {
    let filler = "x".repeat(4000) + "\n";
    for secret in [SECRET, "tok_abcdefghijklmnop"] {
        let text = format!("{filler}é{secret}é\n{filler}{filler}{filler}");
        let start = filler.len() + 'é'.len_utf8();
        for at in start..=start + secret.len() {
            let (first, second) = text.as_bytes().split_at(at);
            let (out, _) = stream([first, second]);
            let out = String::from_utf8(out).unwrap();
            assert_eq!(out, text.replace(secret, "[REDACTED]"), "split at {at}");
        }
    }
}

#[test]
fn a_secret_longer_than_the_smallest_window_is_kept_whole() {
    let long = "k".repeat(3 * MIN_WINDOW_BYTES) + "\nend-of-key";
    let mut redactor =
        StreamingPipeRedactor::new([long.clone().into_bytes()], 0, Box::new(str::to_owned));
    let text = format!("before\n{long}\nafter\n{}", "y\n".repeat(20_000));
    let mut out = Vec::new();
    for chunk in text.as_bytes().chunks(1000) {
        out.extend(redactor.push(chunk));
    }
    out.extend(redactor.finish());
    assert_eq!(
        String::from_utf8(out).unwrap(),
        text.replace(&long, "[REDACTED]")
    );
}

#[test]
fn an_open_key_block_is_held_until_it_ends() {
    let body = "QUJD\n".repeat(4000);
    let head = "ok\n-----BEGIN KEY-----\nProc-Type: 4,ENCRYPTED\n\n";
    let mut redactor = redactor();
    let mut out = Vec::new();
    for chunk in format!("{head}{body}").as_bytes().chunks(512) {
        out.extend(redactor.push(chunk));
    }
    assert_eq!(out, b"ok\n");
    out.extend(redactor.push(b"-----END KEY-----\n"));
    out.extend(redactor.finish());
    assert_eq!(String::from_utf8(out).unwrap(), "ok\n[REDACTED]\n");
}

#[test]
fn output_that_cannot_be_split_is_withheld_from_there_on() {
    let mut redactor = redactor();
    let mut out = redactor.push(b"first line\n");
    let endless = vec![b'z'; 64 * 1024];
    for _ in 0..20 {
        out.extend(redactor.push(&endless));
    }
    out.extend(redactor.push(b"\ntok_abcdefgh\n"));
    out.extend(redactor.finish());
    let out = String::from_utf8(out).unwrap();
    assert!(out.starts_with("first line\n"), "{}", &out[..40]);
    assert!(out.ends_with("could not be checked for secrets]\n"));
    assert!(!out.contains('z') && !out.contains("tok_"));
}

#[test]
fn bytes_that_are_not_text_pass_and_debug_shows_no_content() {
    let mut redactor = redactor();
    assert!(redactor.push(b"\xff\xfe tok_abcdefgh \xc3").is_empty());
    let debug = format!("{redactor:?}");
    assert!(
        !debug.contains("s3cr3t") && !debug.contains("tok_"),
        "{debug}"
    );
    assert_eq!(redactor.finish(), b"\xff\xfe [REDACTED] \xc3");
}
