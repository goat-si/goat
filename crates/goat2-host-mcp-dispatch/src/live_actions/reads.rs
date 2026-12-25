//! A closed set of UI projections. No arbitrary MCP paths, absolute paths,
//! caller-selected hosts or command arguments enter these reads.
use super::*;
use crate::files::{
    file_io,
    policy::{AccessPurpose, is_sensitive_path},
};
use goat2_contracts::{McpServerConfig, MemoryScope, ProjectSearchEntriesInput, ProjectText};
use goat2_host_kit::fenced_files::FencedCaller;
use goat2_host_ports::mcp::workspace_path::PrivateData;
use goat2_host_search::repo_map::{RepoMapRequest, RepoMapService, cache_dir};

const FAST: Duration = Duration::from_millis(650);

// PR 1 carries the explicit tool path and optional argument in the goal.
// Unknown text is never promoted to a read by guessing or prefix matching.
pub(super) fn explicit(text: &str) -> Option<(&str, &str)> {
    let text = text.trim();
    let (path, arg) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
    match path {
        "thread.list"
        | "thread.search"
        | "thread.status"
        | "thread.read"
        | "thread.observe"
        | "host.status"
        | "memory.search"
        | "repo.map"
        | "workspace.list"
        | "workspace.search"
        | "workspace.read"
        | "pull_request.list"
        | "pull_request.read"
        | "pull_request.checks"
        | "mcp_server.list"
        | "mcp_server.status" => Some((path, arg.trim())),
        _ => None,
    }
}

pub(super) fn query(s: &LiveScope, path: &str, arg: &str) -> LiveResult<LiveRead> {
    match path {
        "thread.status" | "thread.read" | "thread.observe"
            if !arg.is_empty() && arg != s.selected.as_str() =>
        {
            return Err(Code::NotAllowed);
        }
        "thread.observe" => return Ok(LiveRead::Observe(s.selected.clone())),
        "thread.list" | "host.status" | "repo.map" | "mcp_server.list" if !arg.is_empty() => {
            return Err(Code::InvalidFrame);
        }
        "workspace.read" | "workspace.search" | "memory.search" if arg.is_empty() => {
            return Err(Code::InvalidFrame);
        }
        "pull_request.read" | "pull_request.checks" | "pull_request.list"
            if !arg.is_empty() && arg.parse::<std::num::NonZeroU32>().is_err() =>
        {
            return Err(Code::InvalidFrame);
        }
        _ => {}
    }
    Input::new(format!("{path} {arg}").trim_end())
        .map(LiveRead::Find)
        .ok_or(Code::InvalidFrame)
}

impl Bridge {
    pub(super) async fn project(
        &self,
        s: &LiveScope,
        request: LiveRead,
        event: Option<(&Id, String)>,
    ) -> LiveResult<Work> {
        let mut stop = self.with_call(s, |c| Ok(c.stop.subscribe()))?;
        let permit = self
            .reads
            .clone()
            .try_acquire_owned()
            .map_err(|_| Code::Overloaded)?;
        let bridge = self.clone();
        let scope = s.clone();
        if let LiveRead::CheckWork(id) = request {
            let key = id.clone();
            let mut worker = tokio::spawn(async move {
                let _permit = permit;
                if !bridge.with_call(&scope, |c| Ok(c.jobs.contains_key(&key)))? {
                    let record = bridge
                        .journal(key.as_str().into(), true, None)
                        .await?
                        .ok_or(Code::NotAllowed)?;
                    return bridge.recover(&scope, record).await;
                }
                bridge.refresh(&scope).await?;
                bridge.with_call(&scope, |c| {
                    c.expire(Instant::now());
                    c.jobs
                        .get(&key)
                        .map(|j| j.work.clone())
                        .ok_or(Code::NotAllowed)
                })
            });
            return match tokio::time::timeout(FAST, &mut worker).await {
                Ok(result) => result.map_err(|_| Code::HostOffline)?,
                // Only expose a card after this scope acquired it. A journal
                // lookup in progress cannot authorize an arbitrary job id.
                Err(_) => self.with_call(s, |c| {
                    c.jobs
                        .get(&id)
                        .map(|j| j.work.clone())
                        .ok_or(Code::Overloaded)
                }),
            };
        }
        let mut job = Job::new(s, "thread.read", Activity::ThreadRead)?;
        job.transition(State::Running, "Reading");
        let id = job.work.job_id.clone();
        // Reserve event and job together before spawning, so two concurrent
        // proposals share one execution and one subscription update stream.
        let initial = self.with_call(s, |c| {
            if let Some((event, fingerprint)) = event {
                if let Some(previous) = c.prior(event, &fingerprint)? {
                    return Ok(previous);
                }
                let work = c.insert(job)?;
                c.events
                    .insert(event.clone(), (fingerprint, work.job_id.clone()));
                Ok(work)
            } else {
                c.insert(job)
            }
        })?;
        if initial.job_id != id {
            return Ok(initial);
        }
        let worker = tokio::spawn(async move {
            let _permit = permit;
            let result = tokio::select! {
                biased;
                _=stop.changed()=>return Err(Code::Revoked),
                result=bridge.projection(&scope,request)=>result,
            };
            bridge.with_call(&scope, |c| {
                let j = c.jobs.get_mut(&id).ok_or(Code::Revoked)?;
                match result {
                    Ok((title, summary, links)) => {
                        j.work.title = input(title)?;
                        j.work.activity = Some(match title {
                            "thread.search" | "thread.list" => Activity::ThreadSearch,
                            "thread.read" | "thread.status" => Activity::ThreadRead,
                            "memory.search" => Activity::Memory,
                            _ => Activity::Tool,
                        });
                        j.transition(State::Succeeded, &summary);
                        if !links.is_empty() {
                            j.work.actions.push(Action::Open)
                        }
                        j.work.links = links;
                    }
                    Err(code) => {
                        j.transition(State::Failed, "Read unavailable");
                        c.notify();
                        return Err(code);
                    }
                }
                let work = j.work.clone();
                c.notify();
                Ok(work)
            })
        });
        self.fast_or_job(s, initial, worker).await
    }

    pub(super) async fn fast_or_job(
        &self,
        s: &LiveScope,
        initial: Work,
        mut worker: tokio::task::JoinHandle<LiveResult<Work>>,
    ) -> LiveResult<Work> {
        match tokio::time::timeout(FAST, &mut worker).await {
            Ok(done) => done.map_err(|_| Code::HostOffline)?,
            Err(_) => self.with_call(s, |_| Ok(initial)),
        }
    }

    async fn projection(
        &self,
        s: &LiveScope,
        request: LiveRead,
    ) -> LiveResult<(&'static str, String, Vec<LiveV2Link>)> {
        let (path, arg) = match &request {
            LiveRead::Find(query) => {
                let q = query.as_str().trim();
                explicit(q).unwrap_or(("thread.search", q))
            }
            LiveRead::Open(target) | LiveRead::Observe(target) if target == &s.selected => {
                ("thread.read", "")
            }
            _ => return Err(Code::NotAllowed),
        };
        if matches!(request, LiveRead::Observe(_)) {
            self.with_call(s, |c| {
                c.observing = true;
                Ok(())
            })?;
        }
        let (card, _, _) = self.target(&s.selected)?;
        let mut links = vec![];
        let (title, summary) = match path {
            "thread.list" | "thread.search" if s.host.as_str() == "local" => {
                let host = self.host.clone();
                let q = arg.to_lowercase();
                let cards = tokio::task::spawn_blocking(move || {
                    host.store()
                        .cards()
                        .into_iter()
                        .filter(|c| {
                            c.archived_at.is_none()
                                && c.machine.is_none()
                                && c.fenced.is_none()
                                && matches!(c.kind, ThreadKind::User | ThreadKind::Worker)
                                && (q.is_empty()
                                    || c.title.to_lowercase().contains(&q)
                                    || c.latest_answer_excerpt.to_lowercase().contains(&q))
                        })
                        .take(3)
                        .collect::<Vec<_>>()
                })
                .await
                .map_err(|_| Code::HostOffline)?;
                for c in cards {
                    links.push(link(&c)?)
                }
                (
                    if path == "thread.list" {
                        "thread.list"
                    } else {
                        "thread.search"
                    },
                    format!("{} results shown", links.len()),
                )
            }
            "thread.read" | "thread.status" => {
                links.push(link(&card)?);
                if path == "thread.status" {
                    ("thread.status", card.status.as_str().to_owned())
                } else {
                    (
                        "thread.read",
                        format!(
                            "{} · {}\n{}",
                            card.title,
                            card.status.as_str(),
                            card.latest_answer_excerpt
                        ),
                    )
                }
            }
            "host.status" if s.host.as_str() == "local" => (
                "host.status",
                format!("{} busy threads on this host", self.host.busy_threads()),
            ),
            "pull_request.list" | "pull_request.read" | "pull_request.checks" => {
                let rows = card
                    .pull_requests
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|p| arg.is_empty() || arg == p.number.to_string())
                    .take(3)
                    .map(|p| {
                        format!(
                            "{} #{} {} · {} · {}",
                            p.repository,
                            p.number,
                            p.title,
                            p.checks_state.map_or_else(
                                || "checks unknown".to_string(),
                                |c| c.as_str().to_owned()
                            ),
                            p.updated_at.as_deref().unwrap_or("cached")
                        )
                    })
                    .collect::<Vec<_>>();
                let title = match path {
                    "pull_request.list" => "pull_request.list",
                    "pull_request.read" => "pull_request.read",
                    _ => "pull_request.checks",
                };
                (title, rows.join("\n"))
            }
            // The files, settings and memory UI surfaces have separate phone
            // permission policies. A speech grant alone cannot enable them.
            _ if !scope::writable(s) => return Err(Code::NotAllowed),
            "mcp_server.list" | "mcp_server.status" => {
                let settings = self.host.settings_store().get();
                let rows = settings
                    .mcp_servers
                    .iter()
                    .filter(|(name, _)| arg.is_empty() || name.as_str() == arg)
                    .take(5)
                    .map(|(name, c)| {
                        let (McpServerConfig::Stdio { enabled, .. }
                        | McpServerConfig::Http { enabled, .. }) = c;
                        format!(
                            "{name} · {}",
                            if *enabled {
                                "enabled, connection unverified"
                            } else {
                                "disabled"
                            }
                        )
                    })
                    .collect::<Vec<_>>();
                (
                    if path == "mcp_server.list" {
                        "mcp_server.list"
                    } else {
                        "mcp_server.status"
                    },
                    if rows.is_empty() {
                        "No matching configuration".into()
                    } else {
                        rows.join("\n")
                    },
                )
            }
            "memory.search" if !arg.is_empty() && s.kind == Kind::Thread => {
                let result = self
                    .host
                    .memory()
                    .search(goat2_memory::SearchRequest {
                        query: arg.into(),
                        scope: Some(MemoryScope::Thread),
                        thread_id: Some(card.id.as_str().into()),
                        project_key: None,
                        limit: Some(3),
                        byte_budget: Some(128 * 1024),
                        time_budget_ms: Some(500),
                    })
                    .await
                    .map_err(|_| Code::NotAllowed)?;
                let mut rows = result
                    .hits
                    .iter()
                    .map(|h| format!("{}:{}", h.path, h.line))
                    .collect::<Vec<_>>();
                if result.incomplete {
                    rows.insert(0, "Partial results".into())
                }
                ("memory.search", rows.join("\n"))
            }
            _ if s.kind == Kind::Thread => self.workspace(&card, path, arg).await?,
            _ => return Err(Code::NotAllowed),
        };
        Ok((title, summary, links))
    }

    async fn workspace(
        &self,
        card: &ThreadCard,
        path: &str,
        arg: &str,
    ) -> LiveResult<(&'static str, String)> {
        let cwd = card.resolved_cwd_option().ok_or(Code::NotAllowed)?;
        let data = self.host.options().data_dir.clone();
        let files = self.host.files();
        // The words of a person's call can come from what the thread's agent wrote, so its fence holds here too.
        let fence = FencedCaller::of(card.id.as_str());
        let (root, private, fenced) = tokio::task::spawn_blocking(move || {
            let root = file_io::canonical_workspace_cwd(&cwd).ok_or(Code::NotAllowed)?;
            let private = PrivateData::new(&data).map_err(|_| Code::NotAllowed)?;
            if root.parent().is_none()
                || data.starts_with(&root)
                || private.contains(&root, &root)
                || is_sensitive_path(&root, AccessPurpose::WorkspaceConfined)
            {
                return Err(Code::NotAllowed);
            }
            let fenced = match fence {
                None => None,
                Some(caller) => {
                    let files = caller.files().map_err(|_| Code::NotAllowed)?;
                    Some(files.work_folder(&root).map_err(|_| Code::NotAllowed)?)
                }
            };
            Ok((root, private, fenced))
        })
        .await
        .map_err(|_| Code::HostOffline)??;
        let data = self.host.options().data_dir.clone();
        if path == "repo.map" {
            let req = RepoMapRequest {
                root: root.clone(),
                path: None,
                budget_tokens: Some(256),
                focus_files: vec![],
                focus_idents: vec![],
                exclude_unranked: false,
                max_files: Some(10),
            };
            let hidden = match fenced {
                None => None,
                Some(work) => {
                    let hidden = tokio::task::spawn_blocking(move || work.skip_list()).await;
                    let hidden = hidden.map_err(|_| Code::HostOffline)?;
                    Some(hidden.map_err(|_| Code::NotAllowed)?)
                }
            };
            let deny = Arc::new(move |p: &std::path::Path, dir: bool| {
                is_sensitive_path(p, AccessPurpose::WorkspaceConfined)
                    || (dir && private.contains(&root, p))
                    || hidden.as_ref().is_some_and(|hidden| hidden.skips(p))
            });
            let result = RepoMapService::shared()
                .map(req, deny, &cache_dir(&data))
                .await
                .map_err(|_| Code::NotAllowed)?;
            return Ok(("repo.map", result.map));
        }
        let arg = arg.to_string();
        let path = path.to_string();
        tokio::task::spawn_blocking(move || {
            let cwd = root.to_str().ok_or(Code::NotAllowed)?;
            let safe =
                |p: &str| !is_sensitive_path(&root.join(p), AccessPurpose::WorkspaceConfined);
            match path.as_str() {
                "workspace.list"
                    if goat2_host_ports::mcp::workspace_path::valid_agent_relative_path(
                        &arg, true,
                    ) && safe(&arg) =>
                {
                    let out = match &fenced {
                        Some(work) => files
                            .list_fenced(work, &arg)
                            .map_err(|_| Code::NotAllowed)?,
                        None => files
                            .list_excluding(cwd, &arg, Some(&data))
                            .map_err(|_| Code::NotAllowed)?,
                    };
                    Ok((
                        "workspace.list",
                        out.entries
                            .into_iter()
                            .map(|e| e.path)
                            .filter(|p| safe(p))
                            .take(5)
                            .collect::<Vec<_>>()
                            .join("\n"),
                    ))
                }
                "workspace.search" if !arg.is_empty() && arg.len() <= 256 => {
                    let req = ProjectSearchEntriesInput {
                        cwd: ProjectText::parse(cwd).map_err(|_| Code::NotAllowed)?,
                        query: arg,
                        limit: 5,
                        kind: None,
                        image_only: None,
                    };
                    let out = match &fenced {
                        Some(work) => files.search_entries_fenced(&req, work),
                        None => files.search_entries_excluding(&req, Some(&data)),
                    }
                    .map_err(|_| Code::NotAllowed)?;
                    Ok((
                        "workspace.search",
                        out.entries
                            .iter()
                            .map(|e| e.path.as_str())
                            .filter(|p| safe(p))
                            .collect::<Vec<_>>()
                            .join("\n"),
                    ))
                }
                "workspace.read"
                    if goat2_host_ports::mcp::workspace_path::valid_agent_relative_path(
                        &arg, false,
                    ) && safe(&arg) =>
                {
                    let target = goat2_host_ports::mcp::workspace_path::agent_workspace_path(
                        &root, &arg, false,
                    )
                    .map_err(|_| Code::NotAllowed)?;
                    if private.contains(&root, &target.path)
                        || is_sensitive_path(&target.path, AccessPurpose::WorkspaceConfined)
                    {
                        return Err(Code::NotAllowed);
                    }
                    let range = goat2_contracts::workspace_files::WorkspaceFileRange {
                        offset: 0,
                        length: 1024,
                    };
                    let out = match &fenced {
                        None => file_io::read_anchored(&root, &arg, Some(range), Some(&data), 4096),
                        Some(work) => {
                            // Links are not followed here, as without the fence.
                            let mut file = work
                                .read(std::path::Path::new(&arg))
                                .map_err(|_| Code::NotAllowed)?;
                            file_io::read_opened(&mut file, &arg, Some(range), 4096)
                        }
                    };
                    let out = out
                        .and_then(file_io::checked_preview)
                        .map_err(|_| Code::NotAllowed)?;
                    Ok(("workspace.read", out.contents))
                }
                _ => Err(Code::NotAllowed),
            }
        })
        .await
        .map_err(|_| Code::HostOffline)?
    }
}

pub(super) fn link(card: &ThreadCard) -> LiveResult<LiveV2Link> {
    let label = goat2_secret_redaction::redact_text(&card.title)
        .chars()
        .take(80)
        .collect::<String>();
    Ok(LiveV2Link {
        kind: LiveV2LinkKind::Thread,
        target_ref: Id::new(match (&card.kind, &card.bot_id) {
            (ThreadKind::Bot, Some(bot)) => {
                format!("bot:{}:thread:{}", bot.as_str(), card.id.as_str())
            }
            _ => format!("thread:{}", card.id.as_str()),
        })
        .ok_or(Code::Limit)?,
        label: Input::new(label)
            .or_else(|| Input::new("Thread"))
            .ok_or(Code::InvalidFrame)?,
    })
}
