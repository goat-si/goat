use super::*;
use goat2_mesh::cards::CardChange;

pub(super) const OWNER: &str = "local:owner";

pub(super) fn writable(s: &LiveScope) -> bool {
    s.principal.subject.as_str() == OWNER && s.host.as_str() == "local"
}

fn component(value: &str) -> LiveResult<&str> {
    if value.is_empty() || value.contains(':') || value.trim() != value {
        return Err(Code::NotAllowed);
    }
    Ok(value)
}

#[derive(PartialEq, Eq)]
pub(super) struct Binding {
    pub epoch: goat2_contracts::Epoch,
    pub owner: Option<ExpectedPoolOwner>,
    cwd: String,
    engine: goat2_contracts::EngineConfig,
}

fn allowed(authority: &Option<CallerAuthority>) -> bool {
    authority
        .as_ref()
        .is_none_or(|a| a.clone().sync_scope(caller_authority::still_allowed))
}

impl Bridge {
    pub(super) fn target(&self, target: &Id) -> LiveResult<(ThreadCard, Kind, Binding)> {
        if self.host.is_shutting_down() {
            return Err(Code::HostOffline);
        }
        let raw = target.as_str();
        let (card, expected_bot) = if let Some(id) = raw.strip_prefix("thread:") {
            let id = ThreadId::new(component(id)?);
            let local = self.host.store().card(&id);
            let remote = self.peer_card(&id)?;
            let card = match (local, remote) {
                (Some(local), None) => self.host.with_fence(local),
                (None, Some(remote)) => remote,
                _ => return Err(Code::NotAllowed),
            };
            (card, None)
        } else if let Some(raw) = raw.strip_prefix("bot:") {
            let (name, tab) = raw
                .split_once(":thread:")
                .map_or((raw, None), |(name, tab)| (name, Some(tab)));
            let id = goat2_contracts::BotId::new(component(name)?);
            let bot = self.host.bot(&id).ok_or(Code::NotAllowed)?;
            let thread = match tab {
                Some(thread) => ThreadId::new(component(thread)?),
                None => bot.session_thread_id.clone(),
            };
            if bot.archived_at.is_some()
                || !bot.open_chats().contains(&thread)
                || !self.host.bot_event_visible(&id)
            {
                return Err(Code::NotAllowed);
            }
            let card = self.host.store().card(&thread).ok_or(Code::NotAllowed)?;
            (self.host.with_fence(card), Some(id))
        } else {
            return Err(Code::NotAllowed);
        };
        if card.archived_at.is_some() || card.fenced.is_some() {
            return Err(Code::NotAllowed);
        }
        let mut owner = None;
        let kind = match card.kind {
            ThreadKind::User | ThreadKind::Worker if expected_bot.is_none() => Kind::Thread,
            ThreadKind::Bot => {
                let bot = expected_bot.ok_or(Code::NotAllowed)?;
                if card.bot_id.as_ref() != Some(&bot) || card.machine.is_some() {
                    return Err(Code::NotAllowed);
                }
                if self.host.hub_managed() {
                    let p = self
                        .host
                        .host_status()
                        .and_then(|s| s.pool_owner)
                        .ok_or(Code::NotAllowed)?;
                    if !p.roster.values().any(|b| b == bot.as_str())
                        || self
                            .host
                            .this_machine()
                            .is_none_or(|m| m.node_id != p.node_id)
                    {
                        return Err(Code::NotAllowed);
                    }
                    owner = Some(ExpectedPoolOwner {
                        cluster_id: p.cluster_id,
                        generation: p.generation,
                        roster_revision: p.roster_revision,
                        node_id: p.node_id,
                    });
                }
                Kind::Bot
            }
            _ => return Err(Code::NotAllowed),
        };
        let binding = Binding {
            epoch: card.epoch.clone(),
            owner,
            cwd: card.resolved_cwd().to_owned(),
            engine: card.engine.clone(),
        };
        Ok((card, kind, binding))
    }

    // Only a single, synchronized and reachable projection can establish
    // peer ownership. Never use its paths, run IDs or cards as local inputs.
    fn peer_card(&self, thread: &ThreadId) -> LiveResult<Option<ThreadCard>> {
        let Some(hub) = self.host.remote_cards() else {
            return Ok(None);
        };
        let mut owners = hub
            .thread_machines(thread)
            .into_iter()
            .filter(|(_, held)| *held);
        let Some((machine, _)) = owners.next() else {
            return Ok(None);
        };
        if owners.next().is_some() {
            return Err(Code::NotAllowed);
        }
        let answer = hub
            .answer_one(&machine.node_id)
            .filter(|a| a.synced && a.reachable)
            .ok_or(Code::HostOffline)?;
        let card = answer
            .changes
            .into_iter()
            .find_map(|change| match change {
                CardChange::Changed(c)
                    if &c.id == thread
                        && c.machine
                            .as_ref()
                            .is_some_and(|m| m.node_id == machine.node_id) =>
                {
                    Some((*c).clone())
                }
                _ => None,
            })
            .ok_or(Code::NotAllowed)?;
        Ok(Some(card))
    }

    // The authenticated transport owns Noise proof and route permissions.
    // Pin the pairing too so reconnecting another device cannot inherit it.
    // POST binds before WS attachment. Presence may belong to an unrelated
    // socket, so use the call's retained authority for liveness in with_call.
    fn pairing(&self, p: &LivePrincipal) -> LiveResult<Option<String>> {
        if p.subject.as_str() == OWNER {
            return Ok(None);
        }
        let id = p
            .subject
            .as_str()
            .strip_prefix("phone:")
            .ok_or(Code::NotAllowed)?;
        let id = component(id)?;
        let phones = self.host.phones().ok_or(Code::NotAllowed)?;
        phones
            .rows()
            .into_iter()
            .find(|row| row.id == id)
            .map(|row| Some(row.paired_at))
            .ok_or(Code::Revoked)
    }

    fn lookup(
        &self,
        p: &LivePrincipal,
        revision: u32,
        target: &Id,
    ) -> LiveResult<(LiveScope, Binding, ThreadCard)> {
        let (card, kind, binding) = self.target(target)?;
        // The loopback instance is fixed even while mesh identity initializes.
        let host = card
            .machine
            .as_ref()
            .map_or_else(|| "local".to_owned(), |m| format!("peer:{}", m.node_id));
        let scope = LiveScope {
            principal: p.clone(),
            revision,
            selected: target.clone(),
            target: Id::new(card.id.as_str()).ok_or(Code::Limit)?,
            host: Id::new(host).ok_or(Code::Limit)?,
            project: match &card.project_id {
                Some(id) => Some(Id::new(id.as_str()).ok_or(Code::Limit)?),
                None => None,
            },
            kind,
        };
        Ok((scope, binding, card))
    }

    pub(super) fn bind(
        &self,
        p: &LivePrincipal,
        revision: u32,
        target: &Id,
    ) -> LiveResult<LiveScope> {
        let mut calls = self.calls.lock().map_err(|_| Code::HostOffline)?;
        let mut authority = caller_authority::current();
        if p.subject.as_str() != OWNER && !p.subject.as_str().starts_with("phone:") {
            return Err(Code::NotAllowed);
        }
        // Only the paired transport can bind a live Noise/gate and scope
        // predicate. The subject and phone list alone confer no permissions.
        if p.subject.as_str() != OWNER && authority.is_none() {
            return Err(Code::NotAllowed);
        }
        if (p.subject.as_str() == OWNER
            && caller_authority::origin() != caller_authority::CallerOrigin::Local)
            || !allowed(&authority)
        {
            return Err(Code::NotAllowed);
        }
        if !p
            .epoch
            .as_str()
            .parse::<u64>()
            .is_ok_and(|n| n != 0 && n.to_string() == p.epoch.as_str())
        {
            return Err(Code::NotAllowed);
        }
        let pairing = self.pairing(p);
        if let Some(old) = calls.get(&p.session) {
            if &old.scope.principal != p {
                return Err(Code::Revoked);
            }
            if !allowed(&old.authority) || pairing.as_ref().ok() != Some(&old.pairing) {
                calls.remove(&p.session);
                return Err(Code::Revoked);
            }
            // The original admission check belongs to the connection. A
            // switch outside its task-local context must not weaken it.
            if let Some(previous) = old.authority.clone() {
                authority = Some(previous);
            }
            if revision <= old.scope.revision {
                return Err(Code::ScopeChanged);
            }
        } else if revision == 0 {
            return Err(Code::ScopeChanged);
        } else if calls.len() >= 64 {
            return Err(Code::Overloaded);
        }
        let pairing = pairing?;
        let (scope, binding, _) = self.lookup(p, revision, target)?;
        calls.insert(
            p.session.clone(),
            Call {
                scope: scope.clone(),
                binding,
                authority,
                pairing,
                jobs: HashMap::new(),
                events: HashMap::new(),
                updates: None,
                observing: false,
                changes: watch::channel(0).0,
                stop: watch::channel(()).0,
            },
        );
        Ok(scope)
    }

    pub(super) fn with_call<T>(
        &self,
        s: &LiveScope,
        f: impl FnOnce(&mut Call) -> LiveResult<T>,
    ) -> LiveResult<T> {
        self.with_card(s, |call, _| f(call))
    }

    // Use the same card we validated. A second lookup could follow a bot tab switch.
    pub(super) fn with_card<T>(
        &self,
        s: &LiveScope,
        f: impl FnOnce(&mut Call, ThreadCard) -> LiveResult<T>,
    ) -> LiveResult<T> {
        let mut calls = self.calls.lock().map_err(|_| Code::HostOffline)?;
        let key = &s.principal.session;
        let c = calls.get_mut(key).ok_or(Code::Revoked)?;
        c.scope.check(&s.principal, s.revision)?;
        if &c.scope != s {
            return Err(Code::NotAllowed);
        }
        if !caller_authority::still_allowed()
            || !allowed(&c.authority)
            || (s.principal.subject.as_str() != OWNER && c.authority.is_none())
            || self.pairing(&s.principal).ok().as_ref() != Some(&c.pairing)
        {
            calls.remove(key);
            return Err(Code::Revoked);
        }
        match self.lookup(&s.principal, s.revision, &s.selected) {
            Ok((scope, binding, card)) if scope == *s && binding == c.binding => f(c, card),
            _ => {
                calls.remove(key);
                Err(Code::Revoked)
            }
        }
    }
    pub(super) fn release(&self, p: &LivePrincipal) {
        if let Ok(mut calls) = self.calls.lock() {
            calls.retain(|_, c| c.scope.principal != *p);
        }
    }
}
