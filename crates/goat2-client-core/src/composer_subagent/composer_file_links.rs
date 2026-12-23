// Parity-Pair: packages/goat2-client/src/shared/composerTrigger.ts
//! Composer Markdown links for workspace files.

/// Serializes a workspace file path into a canonical composer Markdown link
/// (`[escaped_basename](encoded_path)`), matching `packages/goat2-client/src/shared/composerTrigger.ts`.
pub fn serialize_composer_file_link(path: &str) -> String {
    let basename = match path.rfind(['/', '\\']) {
        Some(idx) => &path[idx + 1..],
        None => path,
    };
    let mut label = String::with_capacity(basename.len());
    for ch in basename.chars() {
        match ch {
            '[' => label.push_str("&#91;"),
            ']' => label.push_str("&#93;"),
            '\\' | '*' | '_' | '~' | '&' => {
                label.push('\\');
                label.push(ch);
            }
            _ => label.push(ch),
        }
    }

    let mut dest = String::with_capacity(path.len());
    for b in path.bytes() {
        let keep = b.is_ascii_alphanumeric()
            || matches!(
                b,
                b';' | b','
                    | b'/'
                    | b':'
                    | b'@'
                    | b'='
                    | b'+'
                    | b'$'
                    | b'-'
                    | b'_'
                    | b'.'
                    | b'!'
                    | b'~'
                    | b'*'
                    | b'\''
            );
        if keep {
            dest.push(b as char);
        } else {
            dest.push('%');
            dest.push(HEX_UPPER[(b >> 4) as usize] as char);
            dest.push(HEX_UPPER[(b & 0x0f) as usize] as char);
        }
    }

    let is_rooted = path.starts_with('/')
        || path.starts_with('\\')
        || (path.len() >= 3
            && path.as_bytes()[0].is_ascii_alphabetic()
            && path.as_bytes()[1] == b':'
            && matches!(path.as_bytes()[2], b'/' | b'\\'));
    let needs_dot_slash = !path.is_empty()
        && !is_rooted
        && (has_uri_scheme_prefix(path) || is_unrecognized_bare_filename(path));
    let prefix = if needs_dot_slash { "./" } else { "" };
    format!("[{label}]({prefix}{dest})")
}

const HEX_UPPER: &[u8; 16] = b"0123456789ABCDEF";

const EXTENSIONLESS_FILE_NAMES: &[&str] = &[
    "Makefile",
    "makefile",
    "GNUmakefile",
    "Dockerfile",
    "Containerfile",
    "Justfile",
    "justfile",
    "Rakefile",
    "Gemfile",
    "Procfile",
    "Brewfile",
    "Caddyfile",
    "Vagrantfile",
    "Jenkinsfile",
    "Podfile",
    "Fastfile",
    "BUILD",
    "WORKSPACE",
    "LICENSE",
    "LICENCE",
    "COPYING",
    "NOTICE",
    "AUTHORS",
    "CONTRIBUTORS",
    "CHANGELOG",
    "README",
    "CODEOWNERS",
];

fn is_unrecognized_bare_filename(path: &str) -> bool {
    if path.contains('/') || path.contains('\\') {
        return false;
    }
    if EXTENSIONLESS_FILE_NAMES.contains(&path) {
        return false;
    }
    // A bare relative filename needs a non-empty extension (`name.ext`, not `.gitignore` or `TODO`).
    match path.rfind('.') {
        Some(dot) if dot > 0 && dot + 1 < path.len() => path.contains('@'),
        _ => true,
    }
}

fn has_uri_scheme_prefix(path: &str) -> bool {
    let Some(colon) = path.find(':') else {
        return false;
    };
    let prefix = &path[..colon];
    let mut bytes = prefix.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    first.is_ascii_alphabetic()
        && bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'.' | b'-'))
}
