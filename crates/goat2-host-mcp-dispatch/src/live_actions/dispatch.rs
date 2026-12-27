//! A proposal authorizes only the text shown in its confirmation card.
//! Worker operations are delegated to that ordinary thread's engine. It
//! discovers tools and obtains grants through the same path as any other turn.
use super::*;
use receipts::{Receipt, Record, digest};

pub(super) struct Proposal {
    approval: LiveV2Approval,
    request: Id,
    selected: Id,
    text: String,
    mode: InputMode,
    pub(super) deadline: Instant,
    record: Record,
}

fn route(goal: &str) -> (&str, Activity, InputMode, bool) {
    let path = goal.split_whitespace().next().unwrap_or_default();
    let activity = match path {
        "thread.send:steer" => return (path, Activity::ThreadSend, InputMode::Steer, false),
        "thread.send:queue" => return (path, Activity::ThreadSend, InputMode::Followup, false),
        "thread.launch" | "task.create" => Activity::ThreadDispatch,
        "screen.run" | "device.open" | "screen.phone" | "screen.app" => Activity::ComputerUse,
        "screen.tab" => Activity::Browser,
        "goat_call" | "goat_describe" | "goat_run" | "mcp.call" => Activity::McpCall,
        p if p.starts_with("board.") => Activity::Tool,
        _ => {
            return (
                "thread.send:queue",
                Activity::ThreadSend,
                InputMode::Followup,
                false,
            );
        }
    };
    (path, activity, InputMode::Followup, true)
}

/// The exact thing a person approves: this request, on this target, by this action, with this text.
fn seal(
    request: &Id,
    selected: &Id,
    action: &str,
    mode: &InputMode,
    text: &str,
) -> LiveResult<LiveV2Approval> {
    let mode = match mode {
        InputMode::Steer => "steer",
        _ => "queue",
    };
    let digest = digest(&[
        "live-approval-v1",
        request.as_str(),
        selected.as_str(),
        action,
        mode,
        text,
    ]);
    Ok(LiveV2Approval {
        action: Id::new(action).ok_or(Code::InvalidFrame)?,
        text: input(text)?,
        digest: Id::new(digest).ok_or(Code::Limit)?,
    })
}

impl Proposal {
    /// Seal what is about to be sent again. It must be what the person approved.
    fn unchanged(&self) -> bool {
        seal(
            &self.request,
            &self.selected,
            self.approval.action.as_str(),
            &self.mode,
            &self.text,
        )
        .is_ok_and(|now| now == self.approval)
    }
}

/// Characters that make shown text differ from sent text: controls, direction overrides, invisible
/// separators and blank letters. Joiners stay, because emoji and several scripts need them. The web
/// refuses the same set (liveVoiceByokChannel.ts), so the model hears of a refusal at once.
fn deceptive(c: char) -> bool {
    (c.is_control() && c != '\n' && c != '\t')
        || matches!(c, '\u{ad}' | '\u{034f}' | '\u{061c}' | '\u{115f}' | '\u{1160}' | '\u{180e}'
            | '\u{200b}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}' | '\u{3164}' | '\u{feff}' | '\u{ffa0}'
            | '\u{e0000}'..='\u{e007f}')
}

impl Call {
    pub(super) fn prior(&self, event: &Id, args: &str) -> LiveResult<Option<Work>> {
        match self.events.get(event) {
            Some((old, job)) if old == args => self
                .jobs
                .get(job)
                .map(|j| Some(j.work.clone()))
                .ok_or(Code::InvalidFrame),
            Some(_) => Err(Code::NotAllowed),
            None => Ok(None),
        }
    }
    pub(super) fn expire(&mut self, now: Instant) {
        for j in self.jobs.values_mut() {
            if j.pending.as_ref().is_some_and(|p| p.deadline <= now) {
                j.pending = None;
                j.transition(State::Expired, "Confirmation expired");
            }
        }
    }
}

impl Bridge {
    fn check_worker(&self, s: &LiveScope, goal: &str) -> LiveResult<()> {
        let (path, activity, _, delegated) = route(goal);
        if !delegated {
            return Ok(());
        }
        let (card, _, _) = self.target(&s.selected)?;
        let instance = card.engine.provider_instance_id.as_str();
        let registry = self.host.provider_registry();
        let (factory, _, _) = registry
            .factory_for_start(instance)
            .map_err(|_| Code::NotAllowed)?;
        if !factory.capabilities().tools.supports_mcp_tools
            || (matches!(activity, Activity::ComputerUse | Activity::Browser)
                && !factory.screen_approval_identity())
        {
            return Err(Code::NotAllowed);
        }
        if path == "mcp.call" {
            let mut args = goal.split_whitespace().skip(1);
            let server = args.next().ok_or(Code::InvalidFrame)?;
            let _tool = args.next().ok_or(Code::InvalidFrame)?;
            let provider = registry.instance(instance).ok_or(Code::NotAllowed)?;
            if !scope::writable(s)
                || private_provider(&provider)
                || goat2_contracts::is_reserved_mcp_server_name(server)
            {
                return Err(Code::NotAllowed);
            }
            let settings = self.host.settings_store();
            if !settings.is_authoritative()
                || !matches!(
                    settings.get().mcp_servers.get(server),
                    Some(
                        goat2_contracts::McpServerConfig::Http { enabled: true, .. }
                            | goat2_contracts::McpServerConfig::Stdio { enabled: true, .. }
                    )
                )
            {
                return Err(Code::NotAllowed);
            }
        }
        Ok(())
    }

    pub(super) async fn prepare(
        &self,
        s: &LiveScope,
        event: &Id,
        goal: &Input,
    ) -> LiveResult<Work> {
        // Phone and peer scopes can propose allowlisted reads only. The
        // current UI send command cannot recheck a phone grant at append.
        if !scope::writable(s) {
            return Err(Code::NotAllowed);
        }
        let goal = goal.as_str().trim();
        if goal.chars().count() > 240
            || goal.lines().count() > 5
            || goat2_secret_redaction::redact_text(goal) != goal
            || goal.chars().any(deceptive)
        {
            return Err(Code::InvalidFrame);
        }
        let (mut title, activity, mode, delegated) = route(goal);
        let explicit = matches!(
            goal.split_whitespace().next(),
            Some("thread.send:queue" | "thread.send:steer")
        );
        // A bot's actor decides using live steering support and deferred
        // provider changes. The UI command cannot pin an explicit mode.
        if s.kind == Kind::Bot {
            if explicit {
                return Err(Code::NotAllowed);
            }
            if !delegated {
                title = "thread.send:bot";
            }
        }
        let text = if explicit {
            goal[title.len()..].trim()
        } else {
            goal
        };
        if text.is_empty() {
            return Err(Code::InvalidFrame);
        }
        let key = digest(&[s.principal.subject.as_str(), event.as_str()]);
        let args = digest(&[goal]);
        let delivery = digest(&[text]);
        let target = self.with_call(s, |c| Ok(Record::target(s, &c.binding.epoch)))?;
        if let Some(old) = self.journal(key.clone(), false, None).await? {
            if old.args != args || old.target != target || old.delegated != delegated {
                return Err(Code::NotAllowed);
            }
            return self.recover(s, old).await;
        }
        self.check_worker(s, goal)?;
        let label = reads::link(&self.target(&s.selected)?.0)?;
        self.with_call(s, |c| {
            c.expire(Instant::now());
            let fingerprint = digest(&[title, &args]);
            if let Some(old) = c.prior(event, &fingerprint)? {
                return Ok(old);
            }
            let mut j = Job::new(s, title, activity)?;
            let job = j.work.job_id.clone();
            j.transition(State::NeedsConfirmation, text);
            let request = fresh()?;
            let approval = seal(&request, &s.selected, title, &mode, text)?;
            j.work.request_id = Some(request.clone());
            j.work.approval = Some(Box::new(approval.clone()));
            j.work.actions = vec![Action::Approve, Action::Decline];
            j.work.links.push(label);
            j.pending = Some(Proposal {
                approval,
                request,
                selected: s.selected.clone(),
                text: text.to_owned(),
                mode,
                deadline: Instant::now() + Duration::from_secs(90),
                record: Record {
                    key,
                    args,
                    delivery,
                    job: job.clone(),
                    target,
                    delegated,
                    after: 0,
                },
            });
            let w = c.insert(j)?;
            c.events.insert(event.clone(), (fingerprint, job));
            Ok(w)
        })
    }

    pub(super) async fn confirm(
        &self,
        s: &LiveScope,
        event: &Id,
        request: &Id,
        decision: LiveDecision,
    ) -> LiveResult<Work> {
        let (approve, shown) = match &decision {
            LiveDecision::Decline => (false, None),
            LiveDecision::Approve(digest) => (true, digest.as_ref()),
        };
        let fingerprint = digest(&[
            "decision",
            request.as_str(),
            if approve { "yes" } else { "no" },
            shown.map_or("", Id::as_str),
        ]);
        let (work, proposal) = self.with_call(s, |c| {
            if let Some(w) = c.prior(event, &fingerprint)? {
                return Ok((w, None));
            }
            let j = c
                .jobs
                .values_mut()
                .find(|j| j.work.request_id.as_ref() == Some(request))
                .ok_or(Code::NotAllowed)?;
            // Check before consuming: an approval of anything else leaves the request open.
            if approve
                && j.pending
                    .as_ref()
                    .is_some_and(|p| shown != Some(&p.approval.digest))
            {
                return Err(Code::NotAllowed);
            }
            let p = j.pending.take().ok_or(Code::NotAllowed)?;
            let next = if p.deadline <= Instant::now() {
                j.transition(State::Expired, "Confirmation expired");
                None
            } else if !approve {
                j.transition(State::Declined, "Message declined");
                None
            } else {
                j.transition(State::Proposed, "Checking delivery");
                Some(p)
            };
            let w = j.work.clone();
            c.events
                .insert(event.clone(), (fingerprint, w.job_id.clone()));
            c.notify();
            Ok((w, next))
        })?;
        let Some(p) = proposal else { return Ok(work) };
        // A dropped transport must not interrupt an already submitted command.
        let bridge = self.clone();
        let scope = s.clone();
        let id = work.job_id.clone();
        tokio::spawn(async move {
            let result = bridge.enqueue(&scope, p).await;
            if result.is_err() {
                let _ = bridge.with_call(&scope, |c| {
                    if let Some(j) = c.jobs.get_mut(&id)
                        && j.work.state == State::Proposed
                    {
                        j.transition(State::Unknown, "Delivery uncertain");
                        c.notify()
                    }
                    Ok(())
                });
            }
            result
        })
        .await
        .map_err(|_| Code::HostOffline)?
    }

    async fn enqueue(&self, s: &LiveScope, p: Proposal) -> LiveResult<Work> {
        if s.selected != p.selected || !p.unchanged() {
            return Err(Code::NotAllowed);
        }
        let mut r = p.record;
        r.after = self
            .host
            .store()
            .last_seq(&ThreadId::new(s.target.as_str()))
            .ok_or(Code::Revoked)?;
        if r.delegated {
            self.check_worker(s, &p.text)?;
        }
        self.journal(r.key.clone(), false, Some(r.clone())).await?;
        let (owner, authority) = self.with_call(s, |c| {
            if p.deadline <= Instant::now() {
                if let Some(job) = c.jobs.get_mut(&r.job) {
                    job.transition(State::Expired, "Confirmation expired");
                    c.notify();
                }
                return Err(Code::NotAllowed);
            }
            Ok((c.binding.owner.clone(), c.authority.clone()))
        })?;
        let command = ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: Uuid::new_v4().to_string(),
            client_request_id: r.command(),
            thread_id: ThreadId::new(s.target.as_str()),
            text: p.text,
            mode: p.mode,
            attachments: None,
            workspace_strategy: None,
            expected_pool_owner: owner.map(Box::new),
            model_override: None,
            quoted_message: None,
        };
        let reply = match authority {
            Some(a) => a.scope(self.host.command(command)).await,
            None => self.host.command(command).await,
        };
        self.with_call(s, |c| {
            let j = c.jobs.get_mut(&r.job).ok_or(Code::Revoked)?;
            j.acknowledge(r, reply);
            let work = j.work.clone();
            c.notify();
            Ok(work)
        })
    }

    pub(super) async fn cancel_job(&self, s: &LiveScope, event: &Id, job: &Id) -> LiveResult<Work> {
        let args = digest(&["cancel", job.as_str()]);
        let (work, queued) = self.with_call(s, |c| {
            if let Some(w) = c.prior(event, &args)? {
                return Ok((w, None));
            }
            let j = c.jobs.get_mut(job).ok_or(Code::NotAllowed)?;
            let queued = if j.pending.take().is_some() {
                j.transition(State::Cancelled, "Proposal cancelled");
                None
            } else if matches!(j.work.state, State::Accepted | State::NeedsInput) {
                Some(
                    j.receipt
                        .as_ref()
                        .and_then(|r| r.input.clone())
                        .ok_or(Code::NotAllowed)?,
                )
            } else {
                return Err(Code::NotAllowed);
            };
            let work = j.work.clone();
            c.events.insert(event.clone(), (args, job.clone()));
            c.notify();
            Ok((work, queued))
        })?;
        let Some(input_id) = queued else {
            return Ok(work);
        };
        self.refresh(s).await?;
        let thread_id = ThreadId::new(s.target.as_str());
        let queue = self
            .host
            .queue_snapshot(&thread_id)
            .ok_or(Code::NotAllowed)?;
        let row = queue
            .queued_inputs
            .iter()
            .find(|q| q.input_id == input_id)
            .ok_or(Code::NotAllowed)?;
        let authority = self.with_call(s, |c| {
            let receipt = c
                .jobs
                .get(job)
                .and_then(|j| j.receipt.as_ref())
                .ok_or(Code::NotAllowed)?;
            if !receipt.matches_queue(row) {
                return Err(Code::NotAllowed);
            }
            Ok(c.authority.clone())
        })?;
        let command = ClientFrame::CancelQueued {
            thread_id,
            machine: None,
            input_id,
            expected_queue_revision: Some(queue.queue_revision),
            client_request_id: format!("live-cancel-{}", job.as_str()),
            req_id: Uuid::new_v4().to_string(),
        };
        match authority {
            Some(a) => a.scope(self.host.command(command)).await,
            None => self.host.command(command).await,
        }
        .map_err(|_| Code::NotAllowed)?;
        self.refresh(s).await?;
        self.with_call(s, |c| Ok(c.jobs[job].work.clone()))
    }
}

pub(super) fn private_provider(p: &crate::providers::ProviderInstance) -> bool {
    p.config
        .get(crate::providers::settings::GROK_PRIVATE_INFERENCE)
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("true"))
        || p.environment
            .iter()
            .chain(&p.sign_in_environment)
            .any(|k| k == "CLAUDE_CODE_USE_BEDROCK")
}

impl Job {
    pub(super) fn acknowledge(&mut self, r: Record, reply: crate::api::CommandReply) {
        let mut receipt = Receipt::new(r);
        match reply {
            Ok(v) if v.input_id.is_some() => {
                receipt.input = v.input_id;
                self.transition(State::Accepted, "Message accepted");
                self.work.actions = vec![Action::Open, Action::Cancel];
            }
            Ok(_) => self.transition(State::Unknown, "Checking delivery"),
            Err(e) if e.code == goat2_contracts::AgentSurfaceErrorCode::UnknownOutcome => {
                self.transition(State::Unknown, "Checking delivery")
            }
            Err(_) => self.transition(State::Failed, "Host refused the message"),
        }
        self.receipt = Some(receipt);
    }
}
