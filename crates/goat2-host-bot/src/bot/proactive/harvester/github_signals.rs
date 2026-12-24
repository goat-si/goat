//! Releases and failed runs as items, and the breaker that leaves a forge host alone after it
//! refused: one try per window, however many repositories live there.

use super::*;

#[derive(Default)]
pub(super) struct HostBreaker {
    marks: HashMap<String, SourceWatermark>,
    answered: HashSet<String>,
    stopped: HashSet<String>,
}

impl HostBreaker {
    pub(super) fn may_ask(
        &mut self,
        store: &ProactiveStore,
        host: &str,
        manual: bool,
        now_ms: i64,
    ) -> bool {
        let mark = self.marks.entry(host.to_owned()).or_insert_with(|| {
            store
                .get_watermark(HOST_KIND, host)
                .ok()
                .flatten()
                .unwrap_or_else(|| SourceWatermark {
                    source_kind: HOST_KIND.into(),
                    source_id: host.to_owned(),
                    ..Default::default()
                })
        });
        !self.stopped.contains(host)
            && (manual || mark.backoff_until_ms.is_none_or(|until| now_ms >= until))
    }

    pub(super) fn answered(&mut self, host: &str) {
        self.answered.insert(host.to_owned());
    }

    /// Whether `error` takes the host out. After another repository on it answered, a missing
    /// login is that one repository's account, and only it backs off.
    pub(super) fn stops(
        &mut self,
        host: &str,
        error: &ForgeHostError,
        now_ms: i64,
        batch: &mut HarvestBatch,
    ) -> bool {
        let Some(mark) = self.marks.get_mut(host) else {
            return false;
        };
        let until = match error {
            ForgeHostError::RateLimited { retry_at } => retry_at
                .and_then(|at| i64::try_from(at).ok())
                .filter(|at| *at > now_ms)
                .unwrap_or(now_ms + HOST_COOLDOWN_MS),
            ForgeHostError::Unavailable(_) if !self.answered.contains(host) => {
                mark.consecutive_failures = mark.consecutive_failures.saturating_add(1);
                now_ms + host_cooldown_ms(mark.consecutive_failures)
            }
            _ => return false,
        };
        mark.backoff_until_ms = Some(until);
        mark.updated_at_ms = now_ms;
        self.stopped.insert(host.to_owned());
        batch.incomplete_sources.push(format!("github:{host}"));
        batch.pending_watermarks.push(mark.clone());
        true
    }

    /// A host that answered and was not limited starts again from zero.
    pub(super) fn finish(self, now_ms: i64, batch: &mut HarvestBatch) {
        for (host, mark) in self.marks {
            if self.answered.contains(&host)
                && !self.stopped.contains(&host)
                && (mark.consecutive_failures > 0 || mark.backoff_until_ms.is_some())
            {
                batch.pending_watermarks.push(SourceWatermark {
                    consecutive_failures: 0,
                    backoff_until_ms: None,
                    updated_at_ms: now_ms,
                    ..mark
                });
            }
        }
    }
}

fn github_item(
    cause_key: String,
    urgency: ProactiveUrgencyTier,
    repo: &str,
    project_id: &str,
    url: &str,
    at: i64,
) -> ProactiveBriefingItem {
    ProactiveBriefingItem {
        cause_key,
        source_kind: ProactiveSourceKind::Github,
        urgency,
        title: String::new(),
        summary: String::new(),
        source_label: repo.to_owned(),
        mute_source_id: repo.to_owned(),
        updated_at_ms: at,
        thread_id: None,
        external_url: Some(url.to_owned()),
        repo: Some(repo.to_owned()),
        project_id: Some(project_id.to_owned()),
        draft_id: None,
        why_surfaced: String::new(),
        watch: None,
    }
}

fn megabytes(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / 1_000_000.0)
}

fn extension(name: &str) -> &str {
    name.rsplit_once('.').map_or("", |(_, ext)| ext)
}

/// The largest file, with how it changed since the release before it.
fn size_note(release: &HarvestedRelease, before: Option<&HarvestedRelease>) -> Option<String> {
    let asset = release.assets.iter().max_by_key(|a| a.size)?;
    let mut note = format!("{} is {}", asset.name, megabytes(asset.size));
    let earlier = before.and_then(|b| {
        let same = b
            .assets
            .iter()
            .filter(|a| extension(&a.name) == extension(&asset.name))
            .max_by_key(|a| a.size)?;
        Some((b, same.size))
    });
    if let Some((before, size)) = earlier
        && size.abs_diff(asset.size) >= 100_000
    {
        let sign = if asset.size > size { '+' } else { '-' };
        note.push_str(&format!(
            " ({sign}{} since {})",
            megabytes(size.abs_diff(asset.size)),
            before.tag
        ));
    }
    Some(note)
}

pub(super) fn push_releases(
    releases: &[HarvestedRelease],
    repo: &str,
    project_id: &str,
    since_ms: i64,
    batch: &mut HarvestBatch,
) {
    let mut newest_first: Vec<(i64, &HarvestedRelease)> = releases
        .iter()
        .filter(|r| !r.draft)
        .filter_map(|r| Some((parse_rfc3339_ms(&r.published_at)?, r)))
        .collect();
    newest_first.sort_by_key(|(at, _)| std::cmp::Reverse(*at));
    for (n, (at, release)) in newest_first.iter().enumerate() {
        if *at < since_ms {
            break;
        }
        let before = newest_first.get(n + 1).map(|(_, r)| *r);
        let urgency = if release.prerelease {
            ProactiveUrgencyTier::Digest
        } else {
            ProactiveUrgencyTier::Nudge
        };
        let mut item = github_item(
            format!("github_release:{repo}:{}", release.tag),
            urgency,
            repo,
            project_id,
            &release.html_url,
            *at,
        );
        item.title = truncate_chars(&format!("Release {}", release.tag), 96);
        item.summary = size_note(release, before).unwrap_or_else(|| "New release".into());
        item.why_surfaced = "New release published".into();
        batch.items.push(item);
    }
}

pub(super) fn push_failed_runs(
    runs: &[HarvestedWorkflowRun],
    repo: &str,
    project_id: &str,
    since_ms: i64,
    batch: &mut HarvestBatch,
) {
    for run in runs {
        let Some(at) = parse_rfc3339_ms(&run.updated_at).filter(|at| *at >= since_ms) else {
            continue;
        };
        let mut item = github_item(
            format!("github_release_ci:{repo}:{}", run.run_id),
            ProactiveUrgencyTier::Interrupt,
            repo,
            project_id,
            &run.html_url,
            at,
        );
        item.title = truncate_chars(&format!("{} failed", run.workflow_name), 96);
        item.summary = truncate_chars(
            &format!(
                "{} ended as {} on {}",
                run.run_name,
                run.conclusion,
                run.head_ref.as_deref().unwrap_or("an unknown ref")
            ),
            180,
        );
        item.why_surfaced = if run.is_release {
            "A release workflow failed".into()
        } else {
            "A workflow failed on the default branch".into()
        };
        batch.items.push(item);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_host_forge::host::HarvestedReleaseAsset;

    const MINUTE: i64 = 60_000;

    fn sweep(
        store: &ProactiveStore,
        manual: bool,
        now: i64,
        error: Option<&ForgeHostError>,
    ) -> usize {
        let mut hosts = HostBreaker::default();
        let mut batch = HarvestBatch::default();
        let mut asked = 0;
        for _repo in 0..15 {
            if !hosts.may_ask(store, "github.com", manual, now) {
                continue;
            }
            asked += 1;
            match error {
                Some(e) => assert!(hosts.stops("github.com", e, now, &mut batch)),
                None => hosts.answered("github.com"),
            }
        }
        hosts.finish(now, &mut batch);
        for mark in &batch.pending_watermarks {
            store.upsert_watermark(mark).expect("save");
        }
        asked
    }

    #[test]
    fn proactive_signed_out_host_is_tried_once_per_window_for_fifteen_repositories() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = ProactiveStore::open(dir.path()).expect("open");
        let gone = ForgeHostError::Unavailable("not signed in".into());
        let mut now = 1_000_000;
        for wait in [15, 30, 60, 120, 240, 240] {
            assert_eq!(sweep(&store, false, now, Some(&gone)), 1);
            assert_eq!(
                sweep(&store, false, now + wait * MINUTE - 1, Some(&gone)),
                0
            );
            now += wait * MINUTE;
        }
        // The person signs in and presses Run now: every repository is read, and the wait is over.
        assert_eq!(sweep(&store, true, now - 1, None), 15);
        assert_eq!(sweep(&store, false, now, None), 15);
        assert_eq!(sweep(&store, false, now, Some(&gone)), 1);
        assert_eq!(sweep(&store, false, now + 15 * MINUTE, None), 15);
    }

    #[test]
    fn proactive_rate_limit_waits_until_the_time_the_host_named() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = ProactiveStore::open(dir.path()).expect("open");
        let limited = ForgeHostError::RateLimited {
            retry_at: Some(9_000_000),
        };
        assert_eq!(sweep(&store, false, 1_000_000, Some(&limited)), 1);
        assert_eq!(sweep(&store, false, 8_999_999, None), 0);
        assert_eq!(sweep(&store, false, 9_000_000, None), 15);
    }

    #[test]
    fn proactive_one_repository_without_a_login_does_not_stop_the_others() {
        let dir = tempfile::tempdir().expect("tempdir");
        let store = ProactiveStore::open(dir.path()).expect("open");
        let mut hosts = HostBreaker::default();
        let mut batch = HarvestBatch::default();
        assert!(hosts.may_ask(&store, "github.com", false, 1));
        hosts.answered("github.com");
        let gone = ForgeHostError::Unavailable("no such account".into());
        assert!(!hosts.stops("github.com", &gone, 1, &mut batch));
        assert!(hosts.may_ask(&store, "github.com", false, 1));
    }

    fn release(tag: &str, at: &str, size: u64) -> HarvestedRelease {
        HarvestedRelease {
            tag: tag.into(),
            name: None,
            published_at: at.into(),
            html_url: format!("https://github.com/acme/web/releases/tag/{tag}"),
            draft: false,
            prerelease: false,
            assets: vec![HarvestedReleaseAsset {
                name: format!("app-{tag}.dmg"),
                size,
            }],
        }
    }

    #[test]
    fn proactive_release_reports_size_change_and_skips_old_ones() {
        let all = [
            release("v1", "2026-12-01T00:00:00Z", 100_000_000),
            release("v2", "2026-12-22T00:00:00Z", 112_500_000),
        ];
        let since = parse_rfc3339_ms("2026-12-21T00:00:00Z").expect("time");
        let mut batch = HarvestBatch::default();
        push_releases(&all, "acme/web", "p", since, &mut batch);
        assert_eq!(batch.items.len(), 1);
        assert_eq!(batch.items[0].title, "Release v2");
        assert_eq!(
            batch.items[0].summary,
            "app-v2.dmg is 112.5 MB (+12.5 MB since v1)"
        );
    }

    #[test]
    fn proactive_failed_release_run_interrupts_under_one_stable_key() {
        let run = HarvestedWorkflowRun {
            run_id: 9,
            run_name: "v2".into(),
            workflow_name: "Sign and publish".into(),
            head_ref: Some("v2".into()),
            html_url: "https://github.com/acme/web/actions/runs/9".into(),
            conclusion: "failure".into(),
            updated_at: "2026-12-22T00:00:00Z".into(),
            is_default_branch: false,
            is_release: true,
        };
        let mut batch = HarvestBatch::default();
        push_failed_runs(&[run], "acme/web", "p", 0, &mut batch);
        let item = &batch.items[0];
        assert_eq!(item.cause_key, "github_release_ci:acme/web:9");
        assert_eq!(item.urgency, ProactiveUrgencyTier::Interrupt);
        assert_eq!(item.why_surfaced, "A release workflow failed");
    }
}
