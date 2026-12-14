use super::*;

impl ControlState {
    pub(super) fn apply_inner(
        &mut self,
        index: u64,
        entry: &ControlEntry,
        members: &[(u64, &str, bool)],
    ) -> Response {
        if let Some(origin) = entry.origin.as_ref().filter(|o| **o != self.lineage) {
            return Response::OtherLineage {
                origin: origin.clone(),
                current: self.lineage.clone(),
            };
        }
        // Every token below derives from this (see token()).
        let index = self.token(index);
        let Some(cmd) = entry.command() else {
            return Response::Unsupported;
        };
        let before = self.clock_ms;
        self.clock_ms = self.clock_ms.max(entry.at_ms);
        if self.term_start_pending {
            self.term_start_pending = false;
            // Another command can only precede TermStart in a race; it grants no look-back.
            let leaderless_ms = match cmd {
                Command::TermStart { leaderless_ms } => leaderless_ms,
                _ => 0,
            };
            self.start_term_grace(before, leaderless_ms);
        }
        let now = self.clock_ms;
        if self.lineage.is_auto() && !self.auto_allows(&cmd) {
            return hub::refused("automatic Hub authority required");
        }
        match &cmd {
            Command::Hub { command } => self.apply_hub(index, command, members),
            Command::TermStart { .. } => Response::TermStarted,
            Command::FenceCheck { key, fence, holder } => Response::Fence {
                live: self.lease_live(key, holder.as_deref(), *fence, now),
            },
            Command::LeaseAcquire {
                key,
                holder,
                ttl_ms,
            } => self.lease_acquire(index, now, key, holder, *ttl_ms),
            Command::LeaseRenew {
                key,
                holder,
                fence,
                ttl_ms,
            } => self.lease_renew(now, key, holder, *fence, *ttl_ms),
            Command::LeaseRelease { key, holder, fence } => match self.leases.get(key) {
                Some(l) if l.fence == *fence && &l.holder == holder => {
                    if let Some(removed) = self.leases.remove(key) {
                        self.adjust_budget(0, lease_bytes(key, &removed.holder));
                    }
                    Response::LeaseReleased
                }
                other => Response::StaleFence {
                    current: other.map(|l| l.fence),
                },
            },
            Command::PlacementResolve {
                owner_key,
                target,
                payload_json,
            } => {
                if payload_json.len() > MAX_INLINE_PAYLOAD_BYTES {
                    return Response::PayloadTooLarge {
                        max_bytes: MAX_INLINE_PAYLOAD_BYTES,
                        actual_bytes: payload_json.len(),
                    };
                }
                self.placement_resolve(index, now, owner_key, target, payload_json)
            }
            Command::PlacementStarted {
                owner_key,
                attempt,
                thread_id,
                run_id,
            } => {
                if thread_id.len() > MAX_METADATA_STRING_BYTES {
                    return Response::PayloadTooLarge {
                        max_bytes: MAX_METADATA_STRING_BYTES,
                        actual_bytes: thread_id.len(),
                    };
                }
                if let Some(rid) = run_id
                    && rid.len() > MAX_METADATA_STRING_BYTES
                {
                    return Response::PayloadTooLarge {
                        max_bytes: MAX_METADATA_STRING_BYTES,
                        actual_bytes: rid.len(),
                    };
                }
                let Some(a) = self
                    .attempt_ref(owner_key, *attempt)
                    .filter(|a| a.state == AttemptState::Unknown)
                else {
                    return Response::PlacementRecorded { changed: false };
                };
                let old_bytes = attempt_bytes(a);
                let new_thread = Some(thread_id.clone());
                let new_bytes = 224usize
                    .saturating_add(json_str_len(&a.target))
                    .saturating_add(json_str_len(&a.payload_json))
                    .saturating_add(opt_json_str_len(&new_thread))
                    .saturating_add(opt_json_str_len(run_id))
                    .saturating_add(opt_json_str_len(&a.rerun_by));
                let net_added = new_bytes.saturating_sub(old_bytes);
                if let Some(full) = self.check_budget(net_added) {
                    return full;
                }
                let changed = self.with_unknown(owner_key, *attempt, |a| {
                    a.state = AttemptState::Started;
                    a.thread_id = new_thread;
                    a.run_id = run_id.clone();
                });
                if changed {
                    self.adjust_budget(new_bytes, old_bytes);
                }
                Response::PlacementRecorded { changed }
            }
            Command::PlacementNotStarted {
                owner_key,
                attempt,
                thread_id,
            } => {
                if let Some(tid) = thread_id
                    && tid.len() > MAX_METADATA_STRING_BYTES
                {
                    return Response::PayloadTooLarge {
                        max_bytes: MAX_METADATA_STRING_BYTES,
                        actual_bytes: tid.len(),
                    };
                }
                let Some(a) = self
                    .attempt_ref(owner_key, *attempt)
                    .filter(|a| a.state == AttemptState::Unknown)
                else {
                    return Response::PlacementRecorded { changed: false };
                };
                let old_bytes = attempt_bytes(a);
                let new_bytes = 224usize
                    .saturating_add(json_str_len(&a.target))
                    .saturating_add(json_str_len(&a.payload_json))
                    .saturating_add(opt_json_str_len(thread_id))
                    .saturating_add(opt_json_str_len(&a.run_id))
                    .saturating_add(opt_json_str_len(&a.rerun_by));
                let net_added = new_bytes.saturating_sub(old_bytes);
                if let Some(full) = self.check_budget(net_added) {
                    return full;
                }
                let changed = self.with_unknown(owner_key, *attempt, |a| {
                    a.state = AttemptState::NotStarted;
                    a.thread_id = thread_id.clone();
                });
                if changed {
                    self.adjust_budget(new_bytes, old_bytes);
                }
                Response::PlacementRecorded { changed }
            }
            Command::PlacementRunAgain {
                owner_key,
                attempt,
                decided_by,
            } => {
                if decided_by.len() > MAX_METADATA_STRING_BYTES {
                    return Response::PayloadTooLarge {
                        max_bytes: MAX_METADATA_STRING_BYTES,
                        actual_bytes: decided_by.len(),
                    };
                }
                let Some(a) = self
                    .attempt_ref(owner_key, *attempt)
                    .filter(|a| a.state == AttemptState::Unknown && a.rerun_by.is_none())
                else {
                    return Response::PlacementRecorded { changed: false };
                };
                let old_bytes = attempt_bytes(a);
                let new_rerun = Some(decided_by.clone());
                let new_bytes = 224usize
                    .saturating_add(json_str_len(&a.target))
                    .saturating_add(json_str_len(&a.payload_json))
                    .saturating_add(opt_json_str_len(&a.thread_id))
                    .saturating_add(opt_json_str_len(&a.run_id))
                    .saturating_add(opt_json_str_len(&new_rerun));
                let net_added = new_bytes.saturating_sub(old_bytes);
                if let Some(full) = self.check_budget(net_added) {
                    return full;
                }
                let changed = self.attempt_mut(owner_key, *attempt).is_some_and(|a| {
                    let open = a.state == AttemptState::Unknown && a.rerun_by.is_none();
                    if open {
                        a.rerun_by = new_rerun;
                    }
                    open
                });
                if changed {
                    self.adjust_budget(new_bytes, old_bytes);
                }
                Response::PlacementRecorded { changed }
            }
            Command::DesiredSet {
                key,
                spec_json,
                expected,
            } => {
                if spec_json.len() > MAX_INLINE_PAYLOAD_BYTES {
                    return Response::PayloadTooLarge {
                        max_bytes: MAX_INLINE_PAYLOAD_BYTES,
                        actual_bytes: spec_json.len(),
                    };
                }
                let current = self.desired.get(key).map(|d| d.generation);
                if current != *expected {
                    return Response::DesiredConflict {
                        generation: current,
                    };
                }
                let new_entry_bytes = desired_bytes(key, spec_json);
                let old_entry_bytes = self
                    .desired
                    .get(key)
                    .map_or(0, |old| desired_bytes(key, &old.spec_json));
                let net_added = new_entry_bytes.saturating_sub(old_entry_bytes);
                if let Some(full) = self.check_budget(net_added) {
                    return full;
                }
                let generation = index;
                let spec_json = spec_json.clone();
                self.desired.insert(
                    key.clone(),
                    Desired {
                        spec_json,
                        generation,
                    },
                );
                self.adjust_budget(new_entry_bytes, old_entry_bytes);
                Response::Desired { generation }
            }
            Command::DesiredRemove { key, expected } => {
                let current = self.desired.get(key).map(|d| d.generation);
                if current != Some(*expected) {
                    return Response::DesiredConflict {
                        generation: current,
                    };
                }
                if let Some(removed) = self.desired.remove(key) {
                    self.adjust_budget(0, desired_bytes(key, &removed.spec_json));
                }
                Response::Desired {
                    generation: *expected,
                }
            }
            Command::ScheduleFire {
                task_id,
                occurrence,
                firing_id,
            } => {
                // Text order must be time order for the dropped-history watermark below.
                if !canonical_occurrence(occurrence) {
                    return Response::BadOccurrence;
                }
                // A firing id names one firing (v1's primary key): a repeat gets that firing back.
                let taken = self
                    .schedules
                    .values()
                    .flatten()
                    .find(|f| &f.firing_id == firing_id);
                if let Some(f) = taken {
                    return Response::AlreadyFired {
                        firing_id: f.firing_id.clone(),
                        dispatch: f.dispatch,
                    };
                }
                if let Some(f) = self
                    .schedules
                    .get(task_id)
                    .and_then(|firings| firings.iter().find(|f| &f.occurrence == occurrence))
                {
                    return Response::AlreadyFired {
                        firing_id: f.firing_id.clone(),
                        dispatch: f.dispatch,
                    };
                }
                if let Some(through) = self.fired_through.get(task_id)
                    && occurrence <= through
                {
                    return Response::OccurrencePassed {
                        through: through.clone(),
                    };
                }
                let new_task_bytes = if !self.schedules.contains_key(task_id) {
                    json_str_len(task_id).saturating_add(16)
                } else {
                    0
                };
                let added_firing = firing_bytes(firing_id, occurrence);
                // Conservative: account for a potential new fired_through entry on prune as well.
                let watermark_headroom = if !self.fired_through.contains_key(task_id) {
                    json_str_len(task_id)
                        .saturating_add(json_str_len(occurrence))
                        .saturating_add(16)
                } else {
                    0
                };
                let check_added = new_task_bytes
                    .saturating_add(added_firing)
                    .saturating_add(watermark_headroom);
                if let Some(full) = self.check_budget(check_added) {
                    return full;
                }
                let firings = self.schedules.entry(task_id.clone()).or_default();
                firings.insert(
                    0,
                    Firing {
                        firing_id: firing_id.clone(),
                        occurrence: occurrence.clone(),
                        fence: index,
                        fired_at_ms: now,
                        dispatch: Dispatch::Dispatching,
                    },
                );
                let (dropped, pruned_bytes) = prune_firings(firings);
                let mut total_added = new_task_bytes.saturating_add(added_firing);
                let mut total_removed = pruned_bytes;
                if let Some(dropped) = dropped {
                    match self.fired_through.get_mut(task_id) {
                        Some(through) => {
                            if *through < dropped {
                                total_removed = total_removed.saturating_add(json_str_len(through));
                                total_added = total_added.saturating_add(json_str_len(&dropped));
                                *through = dropped;
                            }
                        }
                        None => {
                            total_added = total_added.saturating_add(
                                json_str_len(task_id)
                                    .saturating_add(json_str_len(&dropped))
                                    .saturating_add(16),
                            );
                            self.fired_through.insert(task_id.clone(), dropped);
                        }
                    }
                }
                self.adjust_budget(total_added, total_removed);
                Response::Fired { fence: index }
            }
            Command::ScheduleReceipt {
                firing_id,
                dispatch,
            } => {
                let found = self
                    .schedules
                    .values_mut()
                    .flatten()
                    .find(|f| &f.firing_id == firing_id);
                let Some(firing) = found else {
                    return Response::NotFound;
                };
                let changed = receipt_moves(firing.dispatch, *dispatch);
                if changed {
                    firing.dispatch = *dispatch;
                }
                Response::Receipt {
                    dispatch: firing.dispatch,
                    changed,
                }
            }
            Command::InboxPut {
                item_id,
                kind,
                machine,
                thread_id,
            } => {
                if let Some(e) = self.inbox.get(item_id) {
                    return Response::InboxSeq { seq: e.seq };
                }
                let added = inbox_bytes(item_id, kind, machine, thread_id);
                if let Some(full) = self.check_budget(added) {
                    return full;
                }
                self.inbox_next_seq += 1;
                let seq = self.inbox_next_seq;
                self.inbox.insert(
                    item_id.clone(),
                    InboxEntry {
                        seq,
                        kind: kind.clone(),
                        machine: machine.clone(),
                        thread_id: thread_id.clone(),
                    },
                );
                self.adjust_budget(added, 0);
                Response::InboxSeq { seq }
            }
            Command::InboxRemove { item_id } => match self.inbox.remove(item_id) {
                Some(e) => {
                    self.adjust_budget(0, inbox_bytes(item_id, &e.kind, &e.machine, &e.thread_id));
                    Response::InboxSeq { seq: e.seq }
                }
                None => Response::NotFound,
            },
            Command::SetHome { machine } => {
                let new_len = json_str_len(machine);
                let old_len = self.home.as_deref().map_or(0, json_str_len);
                let net_added = new_len.saturating_sub(old_len);
                if let Some(full) = self.check_budget(net_added) {
                    return full;
                }
                self.home = Some(machine.clone());
                self.adjust_budget(new_len, old_len);
                Response::HomeSet
            }
            Command::PoolMainClaim {
                bot_id,
                machine,
                node,
            } => self.pool_main_claim(index, now, bot_id, machine, *node),
            Command::PoolMemberImport {
                machine,
                machine_label,
                bot_id,
                name,
            } => self.pool_member_import(index, now, machine, machine_label, bot_id, name),
            Command::PoolBrainAcquire {
                machine,
                node,
                ttl_ms,
                wall_ms,
                waited_ms,
            } => self.pool_brain_acquire(
                index,
                now,
                pool_brain::BrainAsk {
                    machine,
                    node: *node,
                    ttl_ms: *ttl_ms,
                    wall_ms: *wall_ms,
                    waited_ms: *waited_ms,
                },
            ),
            Command::PoolBrainCheck {
                machine,
                fence,
                margin_ms,
                wall_ms,
            } => self.pool_brain_check(now, machine, *fence, *margin_ms, *wall_ms),
            Command::PoolPrimarySet { machine } => self.pool_primary_set(machine.as_deref()),
            Command::Unknown => Response::Unsupported,
        }
    }
}
