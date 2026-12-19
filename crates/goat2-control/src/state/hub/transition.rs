use super::*;

type Checked<T = ()> = Result<T, &'static str>;

fn require(ok: bool, reason: &'static str) -> Checked {
    if ok { Ok(()) } else { Err(reason) }
}

fn next(value: u64) -> Checked<u64> {
    value.checked_add(1).ok_or("Hub counter exhausted")
}

impl ControlState {
    pub(super) fn next_hub(
        &self,
        cmd: &HubCommand,
        members: &[(u64, &str, bool)],
    ) -> Checked<HubState> {
        if let HubCommand::Initialize {
            owner,
            node,
            roster,
        } = cmd
        {
            let claim = self.pool.main.as_ref().ok_or("missing main claim")?;
            let main = pool_member_key(owner, &claim.bot_id);
            require(
                *node != 0
                    && machine_id(owner)
                    && self.home.as_ref() == Some(owner)
                    && claim.machine == *owner
                    && !self.pool_is_worker(owner)
                    && (members.is_empty() || members.contains(&(*node, owner.as_str(), true)))
                    && roster.get(&main) == Some(&claim.bot_id)
                    && roster_ok(roster, &main)
                    && roster.iter().all(|(k, v)| *k == pool_member_key(owner, v)),
                "invalid initial roster or owner",
            )?;
            if let Some(h) = &self.hub {
                require(
                    h.generation == 1
                        && h.roster_revision == 1
                        && h.owner == *owner
                        && h.reservations.get(owner) == Some(node)
                        && h.roster == *roster,
                    "already initialized",
                )?;
                return Ok(h.clone());
            }
            let mut h = HubState {
                v: 1,
                generation: 1,
                roster_revision: 1,
                owner: owner.clone(),
                roster: roster.clone(),
                tombstones: BTreeMap::new(),
                main,
                reservations: [(owner.clone(), *node)].into(),
                revision: 0,
                dirty: None,
                clean: None,
                transfer: None,
                grant: None,
                import: None,
                imports: BTreeMap::new(),
                assignment: None,
                pinned: false,
                publication: None,
                cancelled: BTreeSet::new(),
            };
            h.bind_members(members)?;
            return Ok(h);
        }
        let mut h = self.hub.clone().ok_or("Hub not initialized")?;
        require(h.v == 1, "unsupported Hub version")?;
        // At apply, use the replicated membership bound to this log position. The stand-alone
        // pure state API has no Raft membership and checks the reservation instead.
        let admitted = |machine: &str, voter: bool| {
            members.is_empty()
                || members.iter().any(|(node, addr, is_voter)| {
                    *addr == machine
                        && (!voter || *is_voter)
                        && h.reservations.get(machine) == Some(node)
                        && self.entry_format_of(*node) >= HUB_ENTRY_VERSION
                })
        };
        match cmd {
            HubCommand::Initialize { .. } => unreachable!(),
            HubCommand::Assign { generation, digest } => {
                require(
                    *generation == h.generation
                        && digest_ok(digest)
                        && h.assignment.as_ref().is_none_or(|a| a == digest),
                    "assignment conflict",
                )?;
                h.assignment = Some(digest.clone());
            }
            HubCommand::Reserve {
                generation,
                machine,
                candidate,
            } => {
                require(
                    *generation == h.generation
                        && machine_id(machine)
                        && *candidate != 0
                        && h.assignment.is_some(),
                    "invalid reservation",
                )?;
                h.bind_members(members)?;
                if !h.reservations.contains_key(machine) {
                    require(h.ready() && h.grant.is_none(), "migration in progress")?;
                    let taken: BTreeSet<_> = h.reservations.values().copied().collect();
                    let mut node = *candidate;
                    while taken.contains(&node) {
                        node = node.wrapping_add(1).max(1);
                    }
                    h.reservations.insert(machine.clone(), node);
                }
            }
            HubCommand::Roster {
                generation,
                roster_revision,
                roster,
            } => {
                require(
                    *generation == h.generation
                        && *roster_revision == h.roster_revision
                        && h.ready()
                        && h.dirty.is_none()
                        && roster_ok(roster, &h.main)
                        && roster.iter().all(|(k, v)| match h.roster.get(k) {
                            Some(old) => v == old,
                            None => {
                                h.tombstones.contains_key(k) || *k == pool_member_key(&h.owner, v)
                            }
                        }),
                    "stale or invalid roster",
                )?;
                h.roster_revision = next(h.roster_revision)?;
                for key in h.roster.keys().filter(|k| !roster.contains_key(*k)) {
                    h.tombstones.insert(key.clone(), h.roster_revision);
                }
                h.tombstones.retain(|key, _| !roster.contains_key(key));
                h.roster = roster.clone();
                h.clean = None;
            }
            HubCommand::Grant { grant: g } | HubCommand::ImportBegin { grant: g, .. } => {
                require(
                    g.destination == self.lineage
                        && g.source.is_auto()
                        && g.source != self.lineage
                        && segment(&g.source.id)
                        && digest_ok(&g.digest)
                        && g.generation == h.generation
                        && g.machine != h.owner
                        && !self.pool_is_worker(&g.machine)
                        && h.reservations.get(&g.machine) == Some(&g.node)
                        && !h.pinned
                        && h.operation_available(&g.operation)
                        && h.assignment.is_some(),
                    "invalid adoption grant",
                )?;
                let retry = h.grant.as_ref() == Some(g);
                if !retry {
                    require(h.ready() && h.grant.is_none(), "grant conflict")?;
                    h.grant = Some(g.clone());
                }
                h.begin_import(cmd, retry)?;
            }
            HubCommand::ImportBatch { .. } => {
                h.import_batch(self, cmd)?;
            }
            HubCommand::Dirty { dirty } => {
                // An empty set records an unprotected write. Only the sole voting
                // owner may do this when all standby learners are offline, checked at this log index.
                if dirty.replicas.is_empty() {
                    require(
                        members.len() >= 2
                            && members.iter().filter(|m| m.2).count() == 1
                            && members.iter().any(|&(id, name, voter)| {
                                voter && name == h.owner && h.reservations.get(name) == Some(&id)
                            }),
                        "sole Hub voter required",
                    )?;
                }
                require(
                    dirty.replicas.iter().all(|r| admitted(r, false)),
                    "replica is not admitted",
                )?;
                h.mark_dirty(self, dirty)?;
            }
            HubCommand::Clean { clean } => {
                require(
                    clean.receipts.iter().all(|r| admitted(&r.replica, false)),
                    "replica is not admitted",
                )?;
                h.mark_clean(self, clean)?;
            }
            HubCommand::Prepare { transfer: t } => {
                require(
                    t.generation == h.generation
                        && t.roster_revision == h.roster_revision
                        && t.source == h.owner
                        && t.target != h.owner
                        && h.reservations.contains_key(&t.target)
                        && admitted(&t.target, false)
                        && h.dirty
                            .as_ref()
                            .is_none_or(|d| d.replicas.contains(&t.target))
                        && !self.pool_is_worker(&t.target)
                        && h.operation_available(&t.operation)
                        && h.import_complete()
                        && h.grant
                            .as_ref()
                            .is_none_or(|g| g.machine == t.target && g.operation == t.operation)
                        && (h.ready() || h.transfer.as_ref() == Some(t)),
                    "invalid transfer",
                )?;
                h.transfer = Some(t.clone());
            }
            HubCommand::Abort {
                generation,
                operation,
            } => {
                require(
                    *generation == h.generation
                        && (h
                            .transfer
                            .as_ref()
                            .is_some_and(|t| t.operation == *operation)
                            || h.grant.as_ref().is_some_and(|g| g.operation == *operation)
                            || h.cancelled.contains(operation)),
                    "unknown operation",
                )?;
                if h.cancelled.insert(operation.clone()) {
                    h.grant = None;
                    h.import = None;
                    h.transfer = None;
                }
            }
            HubCommand::Commit {
                generation,
                operation,
                digest,
                roster,
                main,
            } => {
                if generation.checked_add(1) == Some(h.generation)
                    && h.publication
                        .as_ref()
                        .is_some_and(|p| p.operation == *operation && p.digest == *digest)
                    && *roster == h.roster
                    && *main == h.main
                {
                    return Ok(h);
                }
                require(*generation == h.generation, "stale generation")?;
                require(
                    h.transfer
                        .as_ref()
                        .is_some_and(|t| admitted(&t.target, true)),
                    "target is not a voter",
                )?;
                h.commit(self, operation, digest, roster, main)?;
            }
            HubCommand::Installed {
                generation,
                operation,
                digest,
            } => {
                let p = h.publication.as_mut().ok_or("no publication")?;
                require(
                    *generation == h.generation && p.operation == *operation && p.digest == *digest,
                    "wrong publication",
                )?;
                p.installed = true;
            }
        }
        Ok(h)
    }
}

impl HubState {
    pub(super) fn operation_available(&self, operation: &str) -> bool {
        segment(operation)
            && !self.cancelled.contains(operation)
            && self
                .publication
                .as_ref()
                .is_none_or(|p| p.operation != operation)
    }

    fn bind_members(&mut self, members: &[(u64, &str, bool)]) -> Checked {
        for &(id, machine, _) in members {
            require(
                id != 0
                    && machine_id(machine)
                    && self.reservations.get(machine).is_none_or(|n| *n == id)
                    && self
                        .reservations
                        .iter()
                        .all(|(m, n)| *n != id || m == machine),
                "membership reservation conflict",
            )?;
            self.reservations.insert(machine.to_owned(), id);
        }
        Ok(())
    }

    fn mark_dirty(&mut self, state: &ControlState, d: &HubDirty) -> Checked {
        require(
            self.ready()
                && d.generation == self.generation
                && d.roster_revision == self.roster_revision
                && segment(&d.operation)
                && state.pool.brain_lease.as_ref().is_some_and(|l| {
                    l.fence == d.fence
                        && l.holder_machine == self.owner
                        && l.live_at(state.clock_ms)
                })
                && !state.pool_is_worker(&self.owner)
                && d.replicas.iter().all(|r| {
                    r != &self.owner
                        && self.reservations.contains_key(r)
                        && !state.pool_is_worker(r)
                }),
            "invalid protected write",
        )?;
        if self.dirty.as_ref() == Some(d) {
            return Ok(());
        }
        // A new fence or receiver set requires another committed revision.
        // No receipt from the previous reservation can satisfy the new one.
        require(
            self.revision == d.previous_revision
                && self.dirty.as_ref().is_none_or(|old| {
                    old.operation == d.operation
                        && (old.fence != d.fence || old.replicas != d.replicas)
                }),
            "revision conflict",
        )?;
        self.revision = next(self.revision)?;
        self.clean = None;
        self.dirty = Some(d.clone());
        Ok(())
    }

    fn mark_clean(&mut self, state: &ControlState, clean: &HubClean) -> Checked {
        let mut clean = clean.clone();
        clean.receipts.sort_by(|a, b| a.replica.cmp(&b.replica));
        if self.clean.as_ref() == Some(&clean) {
            return Ok(());
        }
        let d = self.dirty.as_ref().ok_or("no dirty revision")?;
        require(
            self.valid_clean(&clean)
                && state.pool.brain_lease.as_ref().is_some_and(|l| {
                    l.fence == d.fence
                            && l.holder_machine == self.owner
                            // Prepare drains writers and deliberately stops renewal.
                            && (self.transfer.is_some() || l.live_at(state.clock_ms))
                })
                && clean
                    .receipts
                    .iter()
                    .map(|r| &r.replica)
                    .eq(d.replicas.iter())
                && clean.receipts.iter().all(|r| {
                    r.operation == d.operation
                        && r.fence == d.fence
                        && !state.pool_is_worker(&r.replica)
                }),
            "receipt mismatch",
        )?;
        self.dirty = None;
        self.clean = Some(clean);
        Ok(())
    }

    fn commit(
        &mut self,
        state: &ControlState,
        operation: &str,
        digest: &str,
        roster: &BTreeMap<String, String>,
        main: &str,
    ) -> Checked {
        let t = self.transfer.as_ref().ok_or("not preparing")?;
        require(
            t.operation == operation
                && !state.pool_is_worker(&t.target)
                && self.dirty.is_none()
                && state
                    .pool
                    .brain_lease
                    .as_ref()
                    .is_some_and(|l| !l.live_at(state.clock_ms))
                && roster_ok(roster, main),
            "transfer fenced",
        )?;
        let clean = self.clean.as_ref().ok_or("missing clean manifest")?;
        require(
            clean.receipts.iter().any(|r| {
                r.replica == t.target
                    && r.generation == self.generation
                    && r.roster_revision == self.roster_revision
                    && r.revision == self.revision
                    && (self.grant.is_some() || r.digest == digest)
            }),
            "missing target receipt",
        )?;
        if let Some(g) = &self.grant {
            require(self.import_complete(), "incomplete inventory")?;
            require(
                g.generation == self.generation
                    && g.operation == operation
                    && g.machine == t.target
                    && g.digest == digest
                    && roster.keys().all(|k| {
                        k.split_once('/')
                            .is_some_and(|(origin, _)| origin == g.machine)
                    }),
                "adoption mismatch",
            )?;
            // The incumbent archive is preserved separately. Its removed profiles are
            // outside the incoming solo's logical namespace.
            self.tombstones.clear();
        } else {
            require(
                self.main == main && self.roster.keys().eq(roster.keys()),
                "logical roster mismatch",
            )?;
        }
        self.generation = next(self.generation)?;
        self.roster_revision = next(self.roster_revision)?;
        self.owner = t.target.clone();
        self.pinned |= t.pin;
        self.roster = roster.clone();
        self.main = main.to_owned();
        self.publication = Some(HubPublication {
            operation: operation.to_owned(),
            digest: digest.to_owned(),
            installed: false,
        });
        self.transfer = None;
        self.clean = None;
        self.grant = None;
        self.import = None;
        self.cancelled.clear();
        Ok(())
    }
}
