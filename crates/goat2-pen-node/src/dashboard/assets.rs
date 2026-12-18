//! The page's three files, served from Go's own copies in `pen/internal/daemon/dashboard/` (`include_str!`, no second
//! copy of the frontend), with every v1 command the page tells a person to run renamed to this build's binary
//! (`goat2-pen` or `goat2-dev-pen`), so a machine running v1 Pen beside Pen 2 never acts on the wrong one.
//!
//! Owner: lane P2-I (dashboard). Ports `pen/internal/daemon/dashboard.go` (`dashboardFiles`, `dashCommand`,
//! `dashboardAsset`).

use goat2_pen_proto::wire::ChannelTag;
use goat2_pen_store::dirs::binary;

/// `dashboard/index.html`.
pub const INDEX_HTML: &str = include_str!("../../../../pen/internal/daemon/dashboard/index.html");
/// `dashboard/app.js`.
pub const APP_JS: &str = include_str!("../../../../pen/internal/daemon/dashboard/app.js");
/// `dashboard/style.css`.
pub const STYLE_CSS: &str = include_str!("../../../../pen/internal/daemon/dashboard/style.css");

/// The verbs of `dashCommand`, in its alternation order.
const VERBS: [&str; 18] = [
    "login",
    "logout",
    "dashboard",
    "up",
    "down",
    "leave",
    "join",
    "invite",
    "approve",
    "deny",
    "lock",
    "ls",
    "relay",
    "revoke",
    "account",
    "ssh-config",
    "pipe",
    "forward",
];

/// Go's ASCII `\w`.
fn word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// `dashboardAsset`: `body` with its v1 commands naming this build. It matches what Go's
/// `(^|[^-\w./])pen (login|...|forward)\b` replaced by `${1}<binary> ${2}` matches: `pen `, at the start or after
/// a character that is not `-`, `.`, `/` or an ASCII word character (a Korean letter counts as a separator, as Go's
/// ASCII `\w` has it), then a verb ending at an ASCII word boundary; matches never overlap.
pub fn rewrite(ch: ChannelTag, body: &[u8]) -> Vec<u8> {
    let bin = binary(ch).as_bytes();
    let mut out = Vec::with_capacity(body.len() + 256);
    let (mut from, mut copied) = (0, 0);
    while let Some(off) = body[from..].windows(4).position(|w| w == b"pen ") {
        let at = from + off;
        let free = at == 0 || !(word(body[at - 1]) || matches!(body[at - 1], b'-' | b'.' | b'/'));
        let rest = &body[at + 4..];
        let verb = VERBS.iter().find(|v| {
            rest.starts_with(v.as_bytes()) && !rest.get(v.len()).is_some_and(|&c| word(c))
        });
        match verb.filter(|_| free) {
            Some(v) => {
                out.extend_from_slice(&body[copied..at]);
                out.extend_from_slice(bin);
                out.push(b' ');
                out.extend_from_slice(v.as_bytes());
                copied = at + 4 + v.len();
                from = copied;
            }
            None => from = at + 1,
        }
    }
    out.extend_from_slice(&body[copied..]);
    out
}

/// One served file.
#[derive(Debug, Clone)]
pub struct Asset {
    /// The request path.
    pub path: &'static str,
    pub content_type: &'static str,
    pub body: Vec<u8>,
}

/// The three files as `GET /`, `/app.js` and `/style.css` serve them.
pub fn assets(ch: ChannelTag) -> Vec<Asset> {
    [
        ("/", INDEX_HTML, "text/html; charset=utf-8"),
        ("/app.js", APP_JS, "text/javascript; charset=utf-8"),
        ("/style.css", STYLE_CSS, "text/css; charset=utf-8"),
    ]
    .into_iter()
    .map(|(path, body, content_type)| Asset {
        path,
        content_type,
        body: rewrite(ch, body.as_bytes()),
    })
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Go's pattern, as the reference the hand-written matcher is held to.
    fn reference(ch: ChannelTag, body: &[u8]) -> Vec<u8> {
        let re = regex::bytes::Regex::new(
            r"(^|[^-0-9A-Za-z_./])pen (login|logout|dashboard|up|down|leave|join|invite|approve|deny|lock|ls|relay|revoke|account|ssh-config|pipe|forward)(?-u:\b)",
        )
        .unwrap();
        re.replace_all(body, format!("${{1}}{} ${{2}}", binary(ch)).as_bytes())
            .into_owned()
    }

    #[test]
    fn commands_name_this_build_and_nothing_else_changes() {
        let r = |s: &str| String::from_utf8(rewrite(ChannelTag::Release, s.as_bytes())).unwrap();
        assert_eq!(r("run pen login now"), "run goat2-pen login now");
        assert_eq!(r("pen dashboard"), "goat2-pen dashboard");
        assert_eq!(
            r("<code>pen ssh-config --install</code>"),
            "<code>goat2-pen ssh-config --install</code>"
        );
        // a word, a path or a flag before pen is not a command
        assert_eq!(r("open login"), "open login");
        assert_eq!(r("/usr/bin/pen login"), "/usr/bin/pen login");
        assert_eq!(r("goat2-pen login"), "goat2-pen login");
        // a verb that only starts the word is not one
        assert_eq!(r("pen upgrade"), "pen upgrade");
        // a non-ASCII letter is a separator, as Go's ASCII \w has it
        assert_eq!(r("한pen up"), "한goat2-pen up");
        let dev = String::from_utf8(rewrite(ChannelTag::Dev, b"pen leave")).unwrap();
        assert_eq!(dev, "goat2-dev-pen leave");
        for s in [
            "pen pen login",
            "xpen up pen up",
            "pen login,pen logout.",
            "-pen up",
            "pen ssh-configs",
            "pen ls\n",
        ] {
            assert_eq!(
                rewrite(ChannelTag::Release, s.as_bytes()),
                reference(ChannelTag::Release, s.as_bytes()),
                "{s}"
            );
        }
    }

    #[test]
    fn the_served_files_are_what_go_s_pattern_makes_of_them() {
        for ch in [ChannelTag::Release, ChannelTag::Dev] {
            for (a, src) in assets(ch).into_iter().zip([INDEX_HTML, APP_JS, STYLE_CSS]) {
                assert_eq!(a.body, reference(ch, src.as_bytes()), "{}", a.path);
            }
        }
        assert!(
            assets(ChannelTag::Release)
                .iter()
                .any(|a| a.body.windows(15).any(|w| w == b"goat2-pen login"))
        );
    }
}
