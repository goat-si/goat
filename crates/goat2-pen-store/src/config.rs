//! `config.json`: the relay list (`relay` repeats the first one for older binaries), `relaysOff`, the node name and
//! the download relay.
//!
//! Owner: lane P1-B (store + mesh). Ports: `pen/internal/state/state.go` (`Config`, `RelayList`, `SetRelays`,
//! `LoadConfigFound`, `SaveConfig`, `UpdateConfig`).

use goat2_pen_proto::strictjson::{Fields, Value};

use crate::dirs::Home;
use crate::error::{Result, StoreError};

/// The file name.
pub const CONFIG_FILE: &str = "config.json";

/// Go's `state.Config`. `relays` is `None` for Go's nil slice.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Config {
    pub relay: String,
    pub relays: Option<Vec<String>>,
    pub relays_off: bool,
    pub name: String,
    pub download_relay: String,
}

const NAMES: &[&str] = &["relay", "relays", "relaysOff", "name", "downloadRelay"];

impl Config {
    /// Go's `json.Unmarshal` into `Config`.
    pub fn from_value(v: &Value) -> Result<Self> {
        let e = |x| StoreError::json(CONFIG_FILE, x);
        let f = Fields::of(v, NAMES).map_err(e)?;
        Ok(Config {
            relay: f.string("relay").map_err(e)?,
            relays: f.strings("relays").map_err(e)?,
            relays_off: f.bool("relaysOff").map_err(e)?,
            name: f.string("name").map_err(e)?,
            download_relay: f.string("downloadRelay").map_err(e)?,
        })
    }

    /// `Config`'s JSON (`omitempty` on relays, relaysOff and downloadRelay).
    pub fn to_value(&self) -> Value {
        let mut m = vec![("relay".into(), Value::str(&self.relay))];
        if let Some(r) = self.relays.as_deref().filter(|r| !r.is_empty()) {
            m.push(("relays".into(), Value::strings(Some(r))));
        }
        if self.relays_off {
            m.push(("relaysOff".into(), Value::Bool(true)));
        }
        m.push(("name".into(), Value::str(&self.name)));
        if !self.download_relay.is_empty() {
            m.push(("downloadRelay".into(), Value::str(&self.download_relay)));
        }
        Value::Object(m)
    }

    /// `RelayList`: a v1 config's single relay is a one-element list.
    pub fn relay_list(&self) -> Vec<String> {
        match &self.relays {
            Some(r) if !r.is_empty() => r.clone(),
            _ if !self.relay.is_empty() => vec![self.relay.clone()],
            _ => self.relays.clone().unwrap_or_default(),
        }
    }

    /// `SetRelays`: replaces the list; a non-empty list clears `relays_off`.
    pub fn set_relays(&mut self, relays: &[String]) {
        self.relays = if relays.is_empty() {
            None
        } else {
            Some(relays.to_vec())
        };
        self.relay = String::new();
        if let Some(first) = relays.first() {
            self.relay.clone_from(first);
            self.relays_off = false;
        }
    }
}

impl Home {
    /// `LoadConfigFound`: the config (zero value when absent) and whether the file existed.
    pub fn load_config_found(&self) -> Result<(Config, bool)> {
        match self.read_json(CONFIG_FILE)? {
            None => Ok((Config::default(), false)),
            Some(v) => Ok((Config::from_value(&v)?, true)),
        }
    }

    /// `LoadConfig`.
    pub fn load_config(&self) -> Result<Config> {
        Ok(self.load_config_found()?.0)
    }

    /// `SaveConfig`: writes both `relays` and `relay` (the first one, for older binaries).
    pub fn save_config(&self, c: &Config) -> Result<()> {
        let mut c = c.clone();
        let list = c.relay_list();
        c.set_relays(&list);
        self.write_json(CONFIG_FILE, &c.to_value(), 0o600)
    }

    /// `UpdateConfig`: read to write under the state lock.
    pub fn update_config(&self, f: impl FnOnce(&mut Config)) -> Result<()> {
        let _g = self.lock()?;
        let mut c = self.load_config()?;
        f(&mut c);
        self.save_config(&c)
    }
}
