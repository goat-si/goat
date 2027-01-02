//! Which installed apps have a newer release. It only looks: a person takes each update with `update_release`.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use futures_util::{StreamExt as _, stream};
use goat2_contracts::goat_app::{GoatAppOrigin, goat_app_release_tag_ok};
use goat2_host_kit::primitives::now_ms;
use goat2_host_store::apps::AppRecord;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::time::Instant;

use super::release::{digest_of, named_checksum, version};
use super::requests::CheckUpdates;
use super::source::LatestRelease;
use super::{AppsHub, store_refusal};
use crate::api::{ErrorCode, SurfaceError};

/// How long an answer about a repository is taken for true, unless the person asks again.
const KEPT_FOR: Duration = Duration::from_secs(6 * 60 * 60);
/// How long everybody gets the same answer, the person who asks again too.
const COOLDOWN: Duration = Duration::from_secs(30);
/// The longest pause that GitHub can ask for.
const MOST_WAIT: Duration = Duration::from_secs(24 * 60 * 60);
/// Repositories that are asked about at once.
const AT_ONCE: usize = 4;
const CUSTOM: &str = "skipped_custom_pin";

/// An app that GOAT itself offers, and every commit of it that GOAT ever installed. The window's catalog has the same.
#[derive(Deserialize)]
struct Official {
    id: String,
    repo: String,
    commits: HashSet<String>,
}

static OFFICIAL: LazyLock<Vec<Official>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("official_apps.json")).unwrap_or_else(|error| {
        tracing::error!(%error, "the list of official apps cannot be read");
        Vec::new()
    })
});

#[derive(Clone)]
struct Answer {
    at: Instant,
    at_ms: u64,
    /// Before that GitHub takes no more requests.
    not_before: Option<Instant>,
    found: Result<LatestRelease, Box<SurfaceError>>,
}

impl Answer {
    fn holds(&self, force: bool) -> bool {
        let age = self.at.elapsed();
        if age < COOLDOWN || self.not_before.is_some_and(|until| Instant::now() < until) {
            return true;
        }
        // A repository without releases is an answer too. A lost connection is none.
        let is_answer = match &self.found {
            Ok(_) => true,
            Err(error) => error.code == ErrorCode::NotFound,
        };
        !force && is_answer && age < KEPT_FOR
    }
}

/// The last answer about each repository. Who asks while somebody else does waits, and takes that answer.
#[derive(Default)]
pub(super) struct UpdateChecks(Mutex<HashMap<String, Arc<tokio::sync::Mutex<Option<Answer>>>>>);

/// The repository that has the updates of an app, or why it gets none.
fn updates_from(app: &AppRecord) -> Result<(&str, &str), &'static str> {
    let repository = app.source.repository().ok_or(CUSTOM)?;
    let official = OFFICIAL.iter().find(|one| one.id == app.app_id());
    let is_fork = official.is_some_and(|one| one.repo != app.source.name());
    let is_own_choice = match &app.source {
        GoatAppOrigin::GitHub(source) => {
            official.is_none_or(|one| !one.commits.contains(&source.commit_sha))
        }
        _ => false,
    };
    if is_fork || is_own_choice {
        return Err(CUSTOM);
    }
    if !app.modified.is_empty() {
        return Err("skipped_remix");
    }
    Ok(repository)
}

/// What the latest release is for an installed app, and its file when a person has to know about it. Or the reason why
/// nobody can tell.
fn compared(
    app: &AppRecord,
    latest: &LatestRelease,
) -> Result<(&'static str, Option<Value>), String> {
    let sha256_of = |name: &str| {
        let asset = latest.assets.iter().find(|asset| asset.name == name);
        let digest = asset.map(digest_of).transpose();
        let named = digest
            .and_then(|digest| named_checksum(name, digest.flatten(), latest.sums.as_deref()));
        named.map_err(|error| error.reason)
    };
    let release = |name: &str, sha256: String| {
        let mut release = json!({ "tag": latest.tag, "assetName": name, "assetSha256": sha256 });
        for (field, value) in [
            ("commitSha", &latest.commit_sha),
            ("publishedAt", &latest.published_at),
        ] {
            if let Some(value) = value {
                release[field] = json!(value);
            }
        }
        Some(release)
    };
    let installed = match &app.source {
        GoatAppOrigin::GitHubRelease(source) if source.tag == latest.tag => {
            let sha256 = sha256_of(&source.asset_name)?;
            if sha256 == source.asset_sha256 {
                return Ok(("current", None));
            }
            let other = release(&source.asset_name, sha256);
            return Ok(("digest_changed_warning", other));
        }
        GoatAppOrigin::GitHubRelease(source) => &source.tag,
        _ => &app.manifest.version,
    };
    let new = version(&latest.tag).filter(|_| goat_app_release_tag_ok(&latest.tag));
    let (Some(old), Some(new)) = (version(installed), new) else {
        return Err("version_unknown".into());
    };
    let is_newer = new.cmp_precedence(&old).is_gt();
    if !is_newer || (old.pre.is_empty() && !new.pre.is_empty()) {
        return Ok(("current", None));
    }
    let name = format!("{}-{}.zip", app.app_id(), latest.tag);
    let sha256 = sha256_of(&name)?;
    Ok(("available", release(&name, sha256)))
}

impl AppsHub {
    async fn latest_of(&self, place: &str, (owner, repo): (&str, &str), force: bool) -> Answer {
        let of_place = {
            let mut checks = self.updates.0.lock().unwrap_or_else(|p| p.into_inner());
            checks.entry(place.to_owned()).or_default().clone()
        };
        let mut last = of_place.lock().await;
        if let Some(answer) = last.as_ref().filter(|answer| answer.holds(force)) {
            return answer.clone();
        }
        let found = self.parts.source.latest(owner, repo).await;
        let (at, at_ms) = (Instant::now(), now_ms());
        let retry_at = found.as_ref().err().and_then(|error| error.retry_at_ms);
        let wait = retry_at.map(|until| Duration::from_millis(until.saturating_sub(at_ms)));
        let answer = Answer {
            at,
            at_ms,
            not_before: wait.map(|wait| at + wait.min(MOST_WAIT)),
            found: found.map_err(|error| error.refusal),
        };
        last.insert(answer).clone()
    }

    /// What GitHub says about the installed apps, or about the named ones of them.
    pub(super) async fn check_updates(
        self: &Arc<Self>,
        CheckUpdates { app_ids, force }: CheckUpdates,
    ) -> Result<Value, Box<SurfaceError>> {
        let list = |hub: &Self| hub.store.list().map_err(store_refusal);
        let (mut apps, _) = self.blocking(list).await?;
        let mut named: BTreeMap<_, _> = app_ids.iter().flatten().map(|id| (id, false)).collect();
        if app_ids.is_some() {
            apps.retain(|app| {
                let is_named = named.get_mut(&app.manifest.id);
                is_named.map(|is_there| *is_there = true).is_some()
            });
        }
        let places: BTreeMap<_, _> = (apps.iter())
            .filter_map(|app| {
                let (owner, repo) = updates_from(app).ok()?;
                Some((app.source.name(), (owner.to_owned(), repo.to_owned())))
            })
            .collect();
        let answers = stream::iter(places).map(|(place, (owner, repo))| async move {
            let answer = self.latest_of(&place, (&owner, &repo), force).await;
            (place, answer)
        });
        let answers: HashMap<_, _> = answers.buffer_unordered(AT_ONCE).collect().await;
        let judged = |app: &AppRecord| match updates_from(app) {
            Err(skipped) => Ok((skipped, None)),
            Ok(_) => match &answers[&app.source.name()].found {
                Ok(latest) => compared(app, latest),
                Err(error) => Err(error.reason.clone()),
            },
        };
        let unknown =
            |id: &str, error: String| json!({ "appId": id, "state": "unknown", "error": error });
        let updates = apps.iter().map(|app| match judged(app) {
            Ok((state, None)) => json!({ "appId": app.app_id(), "state": state }),
            Ok((state, release)) => {
                json!({ "appId": app.app_id(), "state": state, "release": release })
            }
            Err(error) => unknown(app.app_id(), error),
        });
        let gone = named.iter().filter(|(_, is_there)| !**is_there);
        let gone = gone.map(|(id, _)| unknown(id, "app_not_found".into()));
        // The oldest answer: nothing in this list is known to be true later than that.
        let checked_at = answers.values().map(|answer| answer.at_ms).min();
        Ok(json!({
            "checkedAtMs": checked_at.unwrap_or_else(now_ms),
            "updates": updates.chain(gone).collect::<Vec<_>>(),
        }))
    }
}

#[cfg(test)]
#[path = "updates_tests.rs"]
mod tests;
