//! `forgets.json`: registry forgets the login service has not answered yet, with the `refused` notice.
//!
//! Owner: lane P1-B (store + mesh). Ports: `pen/internal/daemon/forgets.go` (`loadForgets`, `saveLocked`).

use goat2_pen_proto::strictjson::{Fields, Value};

use crate::dirs::Home;
use crate::error::{Result, StoreError};

/// The file name.
pub const FORGETS_FILE: &str = "forgets.json";

/// `PendingForget`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct PendingForget {
    pub node_id: String,
    pub login_url: String,
}

/// The forget book as Go holds it: the queue (duplicates kept) and the forgets the service last refused with 403.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Forgets {
    pub list: Vec<PendingForget>,
    pub refused: Vec<PendingForget>,
}

const NAMES: &[&str] = &["nodeId", "loginUrl", "refused"];

fn e(x: impl std::fmt::Display) -> StoreError {
    StoreError::json(FORGETS_FILE, x)
}

impl Forgets {
    /// `loadForgets`'s decode of the file's value.
    pub fn from_value(v: &Value) -> Result<Self> {
        let mut out = Forgets::default();
        let items = match v {
            Value::Null => return Ok(out),
            Value::Array(items) => items,
            _ => return Err(e("cannot unmarshal into []savedForget")),
        };
        for it in items {
            let (f, refused) = match it {
                Value::Null => (PendingForget::default(), false),
                it => {
                    let x = Fields::of(it, NAMES).map_err(e)?;
                    (
                        PendingForget {
                            node_id: x.string("nodeId").map_err(e)?,
                            login_url: x.string("loginUrl").map_err(e)?,
                        },
                        x.bool("refused").map_err(e)?,
                    )
                }
            };
            if refused && !out.refused.contains(&f) {
                out.refused.push(f.clone());
            }
            out.list.push(f);
        }
        Ok(out)
    }

    /// `saveLocked`'s value: every queued forget, each with its refused notice.
    pub fn to_value(&self) -> Value {
        Value::Array(
            self.list
                .iter()
                .map(|f| {
                    let mut m = vec![
                        ("nodeId".into(), Value::str(&f.node_id)),
                        ("loginUrl".into(), Value::str(&f.login_url)),
                    ];
                    if self.refused.contains(f) {
                        m.push(("refused".into(), Value::Bool(true)));
                    }
                    Value::Object(m)
                })
                .collect(),
        )
    }
}

impl Home {
    /// `loadForgets`.
    pub fn load_forgets(&self) -> Result<Forgets> {
        match self.read_json(FORGETS_FILE)? {
            None => Ok(Forgets::default()),
            Some(v) => Forgets::from_value(&v),
        }
    }

    /// `saveLocked`: under the state lock.
    pub fn save_forgets(&self, f: &Forgets) -> Result<()> {
        let _g = self.lock()?;
        self.write_json(FORGETS_FILE, &f.to_value(), 0o600)
    }
}
