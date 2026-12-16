use super::*;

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
        let thread = raw.strip_prefix("thread:").unwrap_or(raw);
        let mut card = self.host.store().card(&ThreadId::new(thread));
        if card.is_none() && !raw.starts_with("thread:") {
            let bot = self
                .host
                .bots()
                .into_iter()
                .find(|b| b.bot_id.as_str() == raw.strip_prefix("bot:").unwrap_or(raw))
                .ok_or(Code::NotAllowed)?;
            card = self.host.store().card(&bot.session_thread_id);
        }
        let card = self.host.with_fence(card.ok_or(Code::NotAllowed)?);
        if card.archived_at.is_some() || card.fenced.is_some() || card.machine.is_some() {
            return Err(Code::NotAllowed);
        }
        let mut owner = None;
        let kind = match card.kind {
            ThreadKind::User | ThreadKind::Worker => Kind::Thread,
            ThreadKind::Bot => {
                let bot = card
                    .bot_id
                    .as_ref()
                    .and_then(|id| self.host.bot(id))
                    .ok_or(Code::NotAllowed)?;
                if bot.archived_at.is_some()
                    || bot.session_thread_id != card.id
                    || !self.host.bot_event_visible(&bot.bot_id)
                {
                    return Err(Code::NotAllowed);
                }
                if self.host.hub_managed() {
                    let p = self
                        .host
                        .host_status()
                        .and_then(|s| s.pool_owner)
                        .ok_or(Code::NotAllowed)?;
                    if !p.roster.values().any(|b| b == bot.bot_id.as_str())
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
            cwd: card.effective_cwd.clone().unwrap_or_default(),
            engine: card.engine.clone(),
        };
        Ok((card, kind, binding))
    }

    fn lookup(
        &self,
        p: &LivePrincipal,
        revision: u32,
        target: &Id,
    ) -> LiveResult<(LiveScope, Binding)> {
        let (card, kind, binding) = self.target(target)?;
        // The loopback instance is fixed even while mesh identity initializes.
        let host = "local";
        let scope = LiveScope {
            principal: p.clone(),
            revision,
            selected: target.clone(),
            target: Id::new(card.id.as_str()).ok_or(Code::Limit)?,
            host: Id::new(host).ok_or(Code::Limit)?,
            project: match card.project_id {
                Some(id) => Some(Id::new(id.as_str()).ok_or(Code::Limit)?),
                None => None,
            },
            kind,
        };
        Ok((scope, binding))
    }

    pub(super) fn bind(
        &self,
        p: &LivePrincipal,
        revision: u32,
        target: &Id,
    ) -> LiveResult<LiveScope> {
        let mut calls = self.calls.lock().map_err(|_| Code::HostOffline)?;
        let authority = caller_authority::current();
        let local = p.subject.as_str() == "loopback"
            && caller_authority::origin() == caller_authority::CallerOrigin::Local;
        let phone = p
            .subject
            .as_str()
            .strip_prefix("phone:")
            .is_some_and(|id| !id.trim().is_empty())
            && authority.is_some();
        if !(local || phone) || !allowed(&authority) {
            return Err(Code::NotAllowed);
        }
        if let Some(old) = calls.get(&p.session) {
            if &old.scope.principal != p {
                return Err(Code::Revoked);
            }
            if !allowed(&old.authority) {
                calls.remove(&p.session);
                return Err(Code::Revoked);
            }
            if revision == old.scope.revision && *target == old.scope.selected {
                let (scope, binding) = self.lookup(p, revision, target)?;
                if scope != old.scope || binding != old.binding {
                    return Err(Code::ScopeChanged);
                }
                return Ok(scope);
            }
            if old.scope.revision.checked_add(1) != Some(revision) {
                return Err(Code::ScopeChanged);
            }
        } else if revision != 1 {
            return Err(Code::ScopeChanged);
        } else if calls.len() >= 64 {
            return Err(Code::Overloaded);
        }
        let (scope, binding) = self.lookup(p, revision, target)?;
        calls.insert(
            p.session.clone(),
            Call {
                scope: scope.clone(),
                binding,
                authority,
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
        let mut calls = self.calls.lock().map_err(|_| Code::HostOffline)?;
        let key = &s.principal.session;
        let c = calls.get_mut(key).ok_or(Code::Revoked)?;
        c.scope.check(&s.principal, s.revision)?;
        if &c.scope != s {
            return Err(Code::NotAllowed);
        }
        if !allowed(&c.authority)
            || !self
                .lookup(&s.principal, s.revision, &s.selected)
                .is_ok_and(|(scope, b)| scope == *s && b == c.binding)
        {
            calls.remove(key);
            return Err(Code::Revoked);
        }
        f(c)
    }
    pub(super) fn release(&self, p: &LivePrincipal) {
        if let Ok(mut calls) = self.calls.lock() {
            calls.retain(|_, c| c.scope.principal != *p);
        }
    }
}
