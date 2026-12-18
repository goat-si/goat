//! The relay list rules: which relays a node uses (configured, learned, fallback), `relays-learned.json`, and the list
//! checks the CLI and op `relays` share (`CleanRelays`, `ValidRelays`, `DownloadRelayOf`, `downloadOrigin`).
//!
//! Owner: lane P2-C (links). Ports `pen/internal/daemon/relayrecovery.go:22-140` (`relayPlan`, `onList`,
//! `loadLearnedRelays`), `shared.go` (`DefaultDownloadRelay`, `ValidRelays`, `CleanRelays`, `DownloadRelayOf`) and
//! `pen/internal/cli/relaycmd.go:794-830` (`downloadOrigin`, `dnsName`).

use std::collections::HashSet;

use goat2_pen_proto::strictjson::{Fields, Value};
use goat2_pen_proto::tokens::gourl;
use goat2_pen_proto::tokens::invite::{MAX_TOKEN_RELAYS, relay_origin, valid_relay_list};
use goat2_pen_proto::wire::ChannelTag;
use goat2_pen_store::Home;
use goat2_pen_store::config::Config;

/// `learnedRelaysName`.
pub const LEARNED_RELAYS_FILE: &str = "relays-learned.json";

/// `DefaultDownloadRelay`: where invitees fetch install.sh when config.json names no download relay.
pub const DEFAULT_DOWNLOAD_RELAY: &str = "https://goat2-pen-relay.pos090001.workers.dev";

/// The relays a node uses: its configured ones, the learned ones and, when it is eligible for recovery, the list's
/// remaining ones (fallback). Each relay origin appears once.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RelayPlan {
    pub configured: Vec<String>,
    pub learned: Vec<String>,
    pub fallback: Vec<String>,
}

impl RelayPlan {
    /// The relays the node's own sessions run on before any fallback: configured, then learned.
    pub fn mesh(&self) -> Vec<String> {
        self.configured
            .iter()
            .chain(&self.learned)
            .cloned()
            .collect()
    }
}

fn origin(u: &str) -> Option<String> {
    relay_origin(u).ok()
}

/// `onList`: the list's spelling of the relay `u` names (the same origin), or None when no entry names it.
pub fn on_list<'a>(list: &'a [String], u: &str) -> Option<&'a str> {
    let o = origin(u)?;
    list.iter()
        .find(|l| origin(l).as_deref() == Some(o.as_str()))
        .map(String::as_str)
}

/// `relayPlan`: `list` is this build's relay list (None: recovery is off); `stored` the learned relays.
pub fn relay_plan(configured: &[String], stored: &[String], list: Option<&[String]>) -> RelayPlan {
    let mut p = RelayPlan {
        configured: configured.to_vec(),
        ..RelayPlan::default()
    };
    let Some(list) = list else {
        return p;
    };
    let mut have: HashSet<String> = HashSet::new();
    let mut eligible = false;
    for u in configured {
        if let Some(o) = origin(u) {
            have.insert(o);
        }
        if on_list(list, u).is_some() {
            eligible = true;
        }
    }
    if !eligible {
        return p;
    }
    let mut add = |dst: &mut Vec<String>, u: &str| {
        if let Some(o) = origin(u)
            && have.insert(o)
        {
            dst.push(u.to_owned());
        }
    };
    for u in stored {
        if let Some(l) = on_list(list, u) {
            add(&mut p.learned, l);
        }
    }
    for l in list {
        add(&mut p.fallback, l);
    }
    p
}

/// `learnedRelaysFile`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LearnedFile {
    pub relays: Vec<String>,
    pub configured: Vec<String>,
}

impl LearnedFile {
    fn to_value(&self) -> Value {
        Value::Object(vec![
            ("relays".into(), Value::strings(Some(&self.relays))),
            ("configured".into(), Value::strings(Some(&self.configured))),
        ])
    }
}

/// `loadLearnedRelays`: the learned relays of `relays-learned.json` when they were learned under `configured` (the
/// last [`MAX_TOKEN_RELAYS`] kept); a file that cannot be read, or one learned under another list, counts as none, with
/// Go's log line.
pub fn load_learned(home: &Home, configured: &[String], log: &dyn Fn(&str)) -> Vec<String> {
    let v = match home.read_json(LEARNED_RELAYS_FILE) {
        Ok(Some(v)) => v,
        Ok(None) => return Vec::new(),
        Err(e) => {
            log(&format!("{LEARNED_RELAYS_FILE}: {e} (no learned relays)"));
            return Vec::new();
        }
    };
    let parsed = Fields::of(&v, &["relays", "configured"]).and_then(|f| {
        Ok(LearnedFile {
            relays: f.strings("relays")?.unwrap_or_default(),
            configured: f.strings("configured")?.unwrap_or_default(),
        })
    });
    let f = match parsed {
        Ok(f) => f,
        Err(e) => {
            log(&format!(
                "{LEARNED_RELAYS_FILE}: json: {e} (no learned relays)"
            ));
            return Vec::new();
        }
    };
    if f.configured != configured {
        log(&format!(
            "{LEARNED_RELAYS_FILE}: learned under other configured relays; forgetting them"
        ));
        return Vec::new();
    }
    let mut relays = f.relays;
    if relays.len() > MAX_TOKEN_RELAYS {
        relays.drain(..relays.len() - MAX_TOKEN_RELAYS);
    }
    relays
}

/// Writes `relays-learned.json` (0600).
pub fn save_learned(home: &Home, relays: &[String], configured: &[String]) -> Result<(), String> {
    let f = LearnedFile {
        relays: relays.to_vec(),
        configured: configured.to_vec(),
    };
    home.write_json(LEARNED_RELAYS_FILE, &f.to_value(), 0o600)
        .map_err(|e| e.to_string())
}

/// `CleanRelays`: trims spaces and trailing slashes as `relay add` does.
pub fn clean_relays(relays: &[String]) -> Vec<String> {
    relays
        .iter()
        .map(|u| u.trim().trim_end_matches('/').to_owned())
        .collect()
}

/// `ValidRelays`: the invite token rules, since invites carry the list.
pub fn valid_relays(relays: &[String]) -> Result<(), String> {
    valid_relay_list(relays).map_err(|e| e.to_string())
}

/// `DownloadRelayOf`: the configured download relay, else the release Worker; a Dev node has none.
pub fn download_relay_of(cfg: &Config, channel: ChannelTag) -> String {
    if !cfg.download_relay.is_empty() {
        return cfg.download_relay.clone();
    }
    match channel {
        ChannelTag::Dev => String::new(),
        ChannelTag::Release => DEFAULT_DOWNLOAD_RELAY.to_owned(),
    }
}

/// `dnsName`: a host of letters, digits, dots and hyphens only (no shell syntax), at most 253 bytes.
fn dns_name(h: &[u8]) -> bool {
    !h.is_empty()
        && h.len() <= 253
        && h.iter()
            .all(|c| c.is_ascii_alphanumeric() || *c == b'.' || *c == b'-')
}

/// `downloadOrigin`: an https origin (http only for a loopback host) with no user, path, query or fragment.
pub fn download_origin(u: &str) -> Result<(), String> {
    let bad = || {
        format!(
            "download relay {}: want https://<host>[:port] (http:// only for loopback)",
            goat2_pen_proto::control::goquote::go_quote(u.as_bytes())
        )
    };
    let Ok(p) = gourl::parse(u.as_bytes()) else {
        return Err(bad());
    };
    if p.host.is_empty()
        || p.user.is_some()
        || !p.path.is_empty()
        || !p.opaque.is_empty()
        || u.contains(['?', '#'])
    {
        return Err(bad());
    }
    let host = p.hostname();
    // net.ParseIP: an address without a zone
    let ip = match gourl::parse_addr(host) {
        Ok(gourl::GoAddr::V4(_)) => true,
        Ok(gourl::GoAddr::V6 { zone, .. }) => zone.is_empty(),
        Err(_) => false,
    };
    if !ip && !dns_name(host) {
        return Err(bad());
    }
    let loopback = host.eq_ignore_ascii_case(b"localhost") || gourl::is_loopback_ip(host);
    let scheme = p.scheme.as_slice();
    if scheme != b"https" && (scheme != b"http" || !loopback) {
        return Err(bad());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn plan_learns_and_falls_back_only_onto_the_list() {
        let list = v(&[
            "https://a.example",
            "https://b.example",
            "https://c.example",
        ]);
        // not eligible: no configured relay on the list
        let p = relay_plan(
            &v(&["https://x.example"]),
            &v(&["https://b.example"]),
            Some(&list),
        );
        assert!(p.learned.is_empty() && p.fallback.is_empty());
        // recovery off
        assert!(
            relay_plan(&v(&["https://a.example"]), &[], None)
                .fallback
                .is_empty()
        );
        // eligible: learned keeps the list's spelling, an off-list learned relay is dropped, origins appear once
        let p = relay_plan(
            &v(&["https://A.example/"]),
            &v(&[
                "wss://b.example",
                "https://evil.example",
                "https://b.example",
            ]),
            Some(&list),
        );
        assert_eq!(p.learned, v(&["https://b.example"]));
        assert_eq!(p.fallback, v(&["https://c.example"]));
        assert_eq!(p.mesh(), v(&["https://A.example/", "https://b.example"]));
        assert_eq!(on_list(&list, "wss://c.example"), Some("https://c.example"));
        assert_eq!(on_list(&list, "nonsense"), None);
    }

    #[test]
    fn learned_file_is_kept_only_under_its_configured_list() {
        let dir = tempfile::tempdir().unwrap();
        let home = Home::open_dir_with(
            ChannelTag::Release,
            &dir.path().join("pen"),
            Some(dir.path()),
        )
        .unwrap();
        let logs = std::sync::Mutex::new(Vec::<String>::new());
        let log = |m: &str| logs.lock().unwrap().push(m.to_owned());
        assert!(load_learned(&home, &v(&["https://a.example"]), &log).is_empty());
        let many: Vec<String> = (0..10).map(|i| format!("https://r{i}.example")).collect();
        save_learned(&home, &many, &v(&["https://a.example"])).unwrap();
        let got = load_learned(&home, &v(&["https://a.example"]), &log);
        assert_eq!(got, many[2..].to_vec(), "the last 8 are kept");
        assert!(load_learned(&home, &v(&["https://z.example"]), &log).is_empty());
        assert!(logs.lock().unwrap()[0].contains("learned under other configured relays"));
        let raw = std::fs::read_to_string(home.path(LEARNED_RELAYS_FILE)).unwrap();
        assert!(raw.starts_with("{\n  \"relays\": [\n"), "{raw}");
        home.write_atomic(LEARNED_RELAYS_FILE, b"{nope", 0o600)
            .unwrap();
        assert!(load_learned(&home, &v(&["https://a.example"]), &log).is_empty());
        assert!(logs.lock().unwrap()[1].ends_with("(no learned relays)"));
    }

    #[test]
    fn list_rules() {
        assert_eq!(
            clean_relays(&v(&[" https://a.example// ", "http://127.0.0.1:1/"])),
            v(&["https://a.example", "http://127.0.0.1:1"])
        );
        assert!(valid_relays(&v(&["https://a.example", "http://127.0.0.1:9"])).is_ok());
        assert_eq!(
            valid_relays(&v(&["http://a.example"])).unwrap_err(),
            "relay \"http://a.example\": plain http only for loopback hosts"
        );
        assert_eq!(
            valid_relays(&v(&["https://a.example", "wss://A.example"])).unwrap_err(),
            "duplicate relay \"wss://A.example\""
        );
        let mut c = Config::default();
        assert_eq!(
            download_relay_of(&c, ChannelTag::Release),
            DEFAULT_DOWNLOAD_RELAY
        );
        assert_eq!(download_relay_of(&c, ChannelTag::Dev), "");
        c.download_relay = "https://d.example".into();
        assert_eq!(download_relay_of(&c, ChannelTag::Dev), "https://d.example");
    }

    #[test]
    fn download_origins() {
        for ok in [
            "https://d.example",
            "https://d.example:8443",
            "http://127.0.0.1:9",
            "http://localhost",
            "http://[::1]:1",
            "http://[::ffff:127.0.0.1]:2",
        ] {
            assert!(download_origin(ok).is_ok(), "{ok}");
        }
        for bad in [
            "http://d.example",
            "https://d.example/x",
            "https://u@d.example",
            "https://d.example?x",
            "https://d.example#x",
            "ftp://d.example",
            "https://d_x.example",
            "d.example",
            "http://[fe80::1%25en0]",
            "https://",
        ] {
            assert_eq!(
                download_origin(bad).unwrap_err(),
                format!(
                    "download relay \"{bad}\": want https://<host>[:port] (http:// only for loopback)"
                ),
                "{bad}"
            );
        }
    }
}
