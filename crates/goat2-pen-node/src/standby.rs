//! What a node or a CLI process knows about standby relays: the relay roles (this build's list, overridden by
//! `relay-roles.json`) and how long an offline peer is not looked for on them again (`standby-offline.json`).
//!
//! The daemon and the one-shot commands of one home share both files, so a command that dials by itself keeps the
//! daemon's cooldowns and the daemon keeps the command's. The files sit beside config.json: neither the relay list there
//! nor an invite changes its shape for a role.

use std::sync::{Arc, RwLock};
use std::time::Duration;

use goat2_pen_net::pathrace::standby_backoff::{
    STANDBY_MAX_PEERS, StandbyBackoff, StandbyDial, StandbyEntry, StandbyStore, WallClock,
};
use goat2_pen_proto::relay_roles::{RelayRole, RelayRoles};
use goat2_pen_proto::strictjson::{Fields, Value};
use goat2_pen_proto::wire::{ChannelTag, compiled_relay_roles};
use goat2_pen_store::Home;

/// The roles set on this machine.
pub const RELAY_ROLES_FILE: &str = "relay-roles.json";
/// The peers that were offline on a standby relay.
pub const STANDBY_OFFLINE_FILE: &str = "standby-offline.json";
const STANDBY_OFFLINE_LOCK: &str = "standby-offline.lock";
const LOCK_TRIES: u32 = 40;
const LOCK_RETRY: Duration = Duration::from_millis(5);

/// The roles `relay-roles.json` sets (none without the file).
fn own_roles(home: &Home) -> Result<RelayRoles, String> {
    match home.read_json(RELAY_ROLES_FILE) {
        Ok(None) => Ok(RelayRoles::new()),
        Ok(Some(v)) => RelayRoles::from_value(&v).map_err(|e| format!("{RELAY_ROLES_FILE}: {e}")),
        Err(e) => Err(e.to_string()),
    }
}

/// The roles in force on `home`: this build's, overridden by the machine's own.
pub fn relay_roles(home: &Home) -> Result<RelayRoles, String> {
    Ok(compiled_relay_roles(home.channel()).overlaid(&own_roles(home)?))
}

/// Records `url`'s role on this machine; whether that changed the role in force. The caller holds `state.lock`.
pub fn set_relay_role(home: &Home, url: &str, role: RelayRole) -> Result<bool, String> {
    if relay_roles(home)?.role(url) == role {
        return Ok(false);
    }
    let mut own = own_roles(home)?;
    own.unset(url);
    if compiled_relay_roles(home.channel()).role(url) != role {
        own.set(url, role);
    }
    save_roles(home, &own)?;
    Ok(true)
}

/// Drops `url`'s role on this machine (the relay was removed). The caller holds `state.lock`.
pub fn forget_relay_role(home: &Home, url: &str) -> Result<(), String> {
    let mut own = own_roles(home)?;
    if own.unset(url) {
        save_roles(home, &own)?;
    }
    Ok(())
}

fn save_roles(home: &Home, own: &RelayRoles) -> Result<(), String> {
    if *own == RelayRoles::new() {
        return home.remove(RELAY_ROLES_FILE).map_err(|e| e.to_string());
    }
    home.write_json(RELAY_ROLES_FILE, &own.to_value(), 0o600)
        .map_err(|e| e.to_string())
}

/// `standby-offline.json` of one home.
struct OfflineFile(Home);

impl OfflineFile {
    fn read(&self) -> Option<Vec<StandbyEntry>> {
        let v = self.0.read_json(STANDBY_OFFLINE_FILE).ok()??;
        let f = Fields::of(&v, &["peers"]).ok()?;
        f.list("peers", |p| {
            let f = Fields::of(p, &["peer", "epoch", "waitSecs", "nextAllowedUnixSecs"])?;
            Ok(StandbyEntry {
                peer: f.string("peer")?,
                epoch: f.u64("epoch")?,
                wait_secs: f.u64("waitSecs")?,
                next_allowed_unix_secs: f.u64("nextAllowedUnixSecs")?,
            })
        })
        .ok()?
    }
}

impl StandbyStore for OfflineFile {
    fn load(&self) -> Vec<StandbyEntry> {
        let mut e = self.read().unwrap_or_default();
        e.truncate(STANDBY_MAX_PEERS);
        e
    }

    fn update(&self, change: &mut dyn FnMut(Vec<StandbyEntry>) -> Vec<StandbyEntry>) -> bool {
        // Another writer holds the lock for one small write. The wait is bounded: a stopped process that holds it must
        // not stop this one, which then keeps the change and tries again with its next one.
        let path = self.0.path(STANDBY_OFFLINE_LOCK);
        let lock = (0..LOCK_TRIES).find_map(|i| {
            if i > 0 {
                std::thread::sleep(LOCK_RETRY);
            }
            goat2_pen_store::lock::try_lock(&path).ok()
        });
        let Some(_lock) = lock else {
            return false;
        };
        let next = change(self.load());
        if next.is_empty() {
            return self.0.remove(STANDBY_OFFLINE_FILE).is_ok();
        }
        let peers = next
            .iter()
            .map(|e| {
                Value::Object(vec![
                    ("peer".into(), Value::str(&e.peer)),
                    ("epoch".into(), Value::int(e.epoch)),
                    ("waitSecs".into(), Value::int(e.wait_secs)),
                    (
                        "nextAllowedUnixSecs".into(),
                        Value::int(e.next_allowed_unix_secs),
                    ),
                ])
            })
            .collect();
        let v = Value::Object(vec![("peers".into(), Value::Array(peers))]);
        self.0.write_json(STANDBY_OFFLINE_FILE, &v, 0o600).is_ok()
    }
}

/// The roles and the backoff one process dials with.
#[derive(Debug, Clone)]
pub struct StandbyPolicy {
    roles: Arc<RwLock<Arc<RelayRoles>>>,
    backoff: StandbyBackoff,
}

impl StandbyPolicy {
    /// The policy of `home` on the wall clock `now`. A roles file that cannot be read leaves this build's roles, and
    /// `log` hears why.
    pub fn open(home: &Home, now: WallClock, log: &dyn Fn(&str)) -> Self {
        let p = Self {
            roles: Arc::new(RwLock::new(Arc::new(compiled_relay_roles(home.channel())))),
            backoff: StandbyBackoff::new(now, Some(Arc::new(OfflineFile(home.clone())))),
        };
        p.reload(home, log);
        p
    }

    /// This build's roles and a backoff kept in memory, for a process without a home.
    pub fn without_home(channel: ChannelTag) -> Self {
        Self {
            roles: Arc::new(RwLock::new(Arc::new(compiled_relay_roles(channel)))),
            backoff: StandbyBackoff::new(Arc::new(std::time::SystemTime::now), None),
        }
    }

    /// Reads the roles again; whether they changed.
    pub fn reload(&self, home: &Home, log: &dyn Fn(&str)) -> bool {
        match relay_roles(home) {
            Ok(read) => {
                let mut held = self.roles.write().unwrap_or_else(|e| e.into_inner());
                let changed = **held != read;
                if changed {
                    *held = Arc::new(read);
                }
                changed
            }
            Err(e) => {
                log(&format!("{e} (relay roles unchanged)"));
                false
            }
        }
    }

    /// The roles in force.
    pub fn roles(&self) -> Arc<RelayRoles> {
        Arc::clone(&self.roles.read().unwrap_or_else(|e| e.into_inner()))
    }

    /// Starts one dial to the peer with the Noise key `noise_pub` (base64url).
    pub fn dial(&self, noise_pub: &str) -> Arc<StandbyDial> {
        self.backoff.dial(noise_pub)
    }

    /// The backoff of the peers that were offline on a standby relay.
    pub fn backoff(&self) -> &StandbyBackoff {
        &self.backoff
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writers_of_one_home_lose_no_change_and_a_held_lock_fails_the_update() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pen");
        let home = Home::open_dir_with(ChannelTag::Release, &path, Some(dir.path())).unwrap();
        let entry = |peer: String| StandbyEntry {
            peer,
            epoch: 1,
            wait_secs: 60,
            next_allowed_unix_secs: 1,
        };
        std::thread::scope(|s| {
            for w in 0..4 {
                let file = OfflineFile(home.clone());
                s.spawn(move || {
                    for i in 0..10 {
                        let mut add = |mut e: Vec<StandbyEntry>| {
                            e.push(entry(format!("{w}-{i}")));
                            e
                        };
                        while !file.update(&mut add) {}
                    }
                });
            }
        });
        let file = OfflineFile(home.clone());
        assert_eq!(file.load().len(), 40);
        let _held = goat2_pen_store::lock::try_lock(&home.path(STANDBY_OFFLINE_LOCK)).unwrap();
        assert!(!file.update(&mut |_| Vec::new()));
        assert_eq!(file.load().len(), 40);
    }
}
