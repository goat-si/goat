//! `MemoryStore` remember, episodic appends and pruning, and forget.

use super::*;
use crate::paths::validate_slug;
use crate::taxonomy;
use goat2_contracts::{MemoryCategory, MemoryTaskStatus};

impl MemoryStore {
    /// Remembers a structured fact into the scoped target file (and today's episodic shard for
    /// synced shared targets). User scope with [RememberTaxonomy] files the fact into
    /// `entities/`, `work/`, `playbooks/` or `tasks/` (or the bot-private copy) when it classifies,
    /// else `MEMORY.md`.
    pub fn remember(&mut self, req: RememberRequest) -> Result<MemoryRememberResult, MemoryError> {
        self.remember_with_project_name(req, None)
    }

    /// Same atomic edit as remember, with an optional host catalog name for project pages.
    pub fn remember_with_project_name(
        &mut self,
        req: RememberRequest,
        project_name: Option<&str>,
    ) -> Result<MemoryRememberResult, MemoryError> {
        let raw_text = req.text.trim().to_owned();
        if raw_text.is_empty() {
            return Err(MemoryError::InvalidRequest(
                "remember text cannot be empty".to_owned(),
            ));
        }

        if let Err(rules) = scan_for_secrets(&raw_text) {
            return Err(MemoryError::SecretRefused { rules });
        }

        let target = self.plan_remember_target(&req, &raw_text)?;
        let target_path = target.path.clone();
        let text = target.text.clone();

        let existing =
            safe_read_to_string(&self.root, Path::new(&target_path))?.unwrap_or_default();

        // Without an explicit id, a fact already stored verbatim as a current block is left as it
        // is: minting a fresh id would append a second copy and inflate the L1 prompt slot on every
        // repeat, and rewriting the block would drop its stored provenance and pins.
        let explicit_id = req
            .memory_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(sanitize_slug);
        let mut reused_id = if explicit_id.is_none() {
            find_memory_id_for_text(&existing, &text)
        } else {
            None
        };
        let mut is_repeat = reused_id.is_some();
        // Taxonomy pages also dedup on the normalized fact (case, spacing, punctuation, task
        // markup): a repeat is left alone, a task whose state changed is rewritten in place.
        if explicit_id.is_none()
            && reused_id.is_none()
            && let Some(route) = target.route.as_ref()
            && let Some((id, current)) =
                taxonomy::find_block_by_key(&existing, &taxonomy::fact_key(&text))
        {
            is_repeat = !(route.category == taxonomy::TaxonomyCategory::Task && current != text);
            reused_id = Some(id);
        }
        let memory_id = explicit_id
            .or(reused_id)
            .unwrap_or_else(|| crate::io::generated_hex_id("m-"));

        // Anti-resurrection check against `forgotten.jsonl` (both the stored and the given wording).
        let tombstones = read_tombstones(&self.root)?;
        for candidate in [text.as_str(), raw_text.as_str()] {
            if let Some(ts) = check_anti_resurrection(
                &tombstones,
                Some(&target_path),
                Some(&memory_id),
                req.source_id.as_deref(),
                candidate,
            ) {
                return Err(MemoryError::Forgotten {
                    tombstone_id: ts.tombstone_id.clone(),
                });
            }
        }
        if is_repeat {
            let doc = self.read_file(&target_path, false)?;
            return Ok(MemoryRememberResult {
                memory_id,
                path: doc.path,
                revision: doc.revision,
                scope: req.scope,
                replaced: true,
                category: target.category,
            });
        }

        let mut meta = format!("<!-- mem:{memory_id}");
        if let Some(src) = req
            .source_id
            .as_deref()
            .map(sanitize_comment_token)
            .filter(|s| !s.is_empty())
        {
            meta.push_str(&format!(" src:{src}"));
        }
        if let Some(prov) = req
            .provenance
            .as_deref()
            .map(sanitize_comment_token)
            .filter(|s| !s.is_empty())
        {
            meta.push_str(&format!(" provenance:{prov}"));
        }
        meta.push_str(" -->");
        let block = format!("{meta}\n- {text}");

        let base = match target.route.as_ref() {
            Some(route) if existing.trim().is_empty() => taxonomy::page_skeleton(route),
            _ => existing,
        };
        let (mut new_content, replaced) = upsert_memory_block(&base, &memory_id, &block);
        if target
            .route
            .as_ref()
            .is_some_and(|r| r.category == taxonomy::TaxonomyCategory::Task)
        {
            new_content = taxonomy::archive_resolved_tasks(&new_content).0;
        }

        // The first fact filed into a shared taxonomy folder seeds the filing guide.
        if target.route.is_some()
            && !target.bot_private
            && safe_read_to_string(&self.root, Path::new("TAXONOMY.md"))?.is_none()
        {
            self.write_file(EditRequest {
                path: "TAXONOMY.md".to_owned(),
                content: taxonomy::DEFAULT_TAXONOMY_MD.to_owned(),
                base_revision: None,
                require_base_if_exists: true,
                allow_shrink: false,
                actor: req.actor.clone(),
                source: None,
            })?;
        }

        crate::labels::name_project_page(&target_path, &mut new_content, project_name);
        let edit_res = self.write_file(EditRequest {
            path: target_path.clone(),
            content: new_content,
            base_revision: None,
            require_base_if_exists: false,
            allow_shrink: true,
            actor: req.actor.clone(),
            source: req.source_id.clone(),
        })?;

        // Append to today's per-device synced episodic shard ONLY when the target path itself is
        // synced and shared (never leak `threads/*`, `projects/local-*` or a bot-private page into
        // the shared episodic shards).
        let target_is_synced = classify_path(&target_path).is_ok_and(|info| info.synced);
        if target_is_synced && !target.bot_private {
            let date = today_utc_date();
            let rec = EpisodicRecord {
                id: memory_id.clone(),
                at: now_rfc3339(),
                device_id: self.device_id.clone(),
                actor: req.actor,
                scope: scope_to_str(req.scope).to_owned(),
                path: Some(target_path.clone()),
                source_id: req.source_id,
                text,
            };
            let _ = self.append_episodic_internal(&date, &rec);
        }

        Ok(MemoryRememberResult {
            memory_id,
            path: edit_res.path,
            revision: edit_res.revision,
            scope: req.scope,
            replaced,
            category: target.category,
        })
    }

    /// Target page, stored wording and taxonomy route of a remember request.
    fn plan_remember_target(
        &self,
        req: &RememberRequest,
        text: &str,
    ) -> Result<RememberTarget, MemoryError> {
        let plain = |path: String, category: Option<MemoryCategory>| RememberTarget {
            path,
            category,
            route: None,
            text: text.to_owned(),
            bot_private: false,
        };
        match req.scope {
            MemoryScope::Project => {
                let pk = req
                    .project_key
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        MemoryError::InvalidRequest(
                            "project_key is required for project-scoped remember".to_owned(),
                        )
                    })?;
                Ok(plain(format!("projects/{}.md", sanitize_slug(pk)), None))
            }
            MemoryScope::Thread => {
                let tid = req
                    .thread_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        MemoryError::InvalidRequest(
                            "thread_id is required for thread-scoped remember".to_owned(),
                        )
                    })?;
                Ok(plain(format!("threads/{}.md", sanitize_slug(tid)), None))
            }
            MemoryScope::User => match req.taxonomy.as_ref() {
                None => Ok(plain("MEMORY.md".to_owned(), None)),
                Some(tax) => self.plan_taxonomy_target(tax, text),
            },
        }
    }

    fn plan_taxonomy_target(
        &self,
        tax: &RememberTaxonomy,
        text: &str,
    ) -> Result<RememberTarget, MemoryError> {
        let bot = tax
            .bot_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        if let Some(b) = bot {
            validate_slug(b, &format!("bots/{b}"))?;
        }
        let due = match tax.due.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(d) if NaiveDate::parse_from_str(d, "%Y-%m-%d").is_ok() => Some(d.to_owned()),
            Some(_) => {
                return Err(MemoryError::InvalidRequest(
                    "due must be a date in YYYY-MM-DD form".to_owned(),
                ));
            }
            None => None,
        };
        let rules = || RememberTarget {
            path: "MEMORY.md".to_owned(),
            category: Some(MemoryCategory::Rules),
            route: None,
            text: text.to_owned(),
            bot_private: false,
        };
        const BOT_UNFILED: &str = "an isolated bot files memory only under its own entities/, work/, playbooks/ or tasks/; pass category and subject, edit bots/<botId>/MEMORY.md, or use scope:\"thread\"";
        let index = taxonomy::TaxonomyIndex::load(&self.root, bot)?;
        let mut route = match tax.category {
            MemoryCategory::Rules => {
                if bot.is_some() {
                    return Err(MemoryError::InvalidRequest(BOT_UNFILED.to_owned()));
                }
                return Ok(rules());
            }
            MemoryCategory::Auto => match taxonomy::classify(text, &index) {
                Some(route) => route,
                None if bot.is_some() => {
                    return Err(MemoryError::InvalidRequest(BOT_UNFILED.to_owned()));
                }
                None => return Ok(rules()),
            },
            MemoryCategory::Entity
            | MemoryCategory::Work
            | MemoryCategory::Playbook
            | MemoryCategory::Task => {
                let category = match tax.category {
                    MemoryCategory::Entity => taxonomy::TaxonomyCategory::Entity,
                    MemoryCategory::Work => taxonomy::TaxonomyCategory::Work,
                    MemoryCategory::Playbook => taxonomy::TaxonomyCategory::Playbook,
                    _ => taxonomy::TaxonomyCategory::Task,
                };
                taxonomy::route_for_category(category, tax.subject.as_deref(), text, &index)
                    .map_err(MemoryError::InvalidRequest)?
            }
        };
        if route.category == taxonomy::TaxonomyCategory::Entity
            && let Some(kind) = tax.entity_kind.as_deref().map(clean_entity_kind)
            && !kind.is_empty()
        {
            route.entity_kind = Some(kind);
        }
        if due.is_some() {
            route.due = due;
        }
        let path = match bot {
            Some(b) => format!("bots/{b}/{}", route.path),
            None => route.path.clone(),
        };
        classify_path(&path)?;
        let category = Some(match route.category {
            taxonomy::TaxonomyCategory::Entity => MemoryCategory::Entity,
            taxonomy::TaxonomyCategory::Work => MemoryCategory::Work,
            taxonomy::TaxonomyCategory::Playbook => MemoryCategory::Playbook,
            taxonomy::TaxonomyCategory::Task => MemoryCategory::Task,
        });
        let stored = if route.category == taxonomy::TaxonomyCategory::Task {
            let state = match tax.status {
                Some(MemoryTaskStatus::Done) => taxonomy::TaskState::Done,
                Some(MemoryTaskStatus::Cancelled) => taxonomy::TaskState::Cancelled,
                Some(MemoryTaskStatus::Open) | None => taxonomy::TaskState::Open,
            };
            taxonomy::format_task_text(text, route.due.as_deref(), state, &today_utc_date())
        } else {
            text.to_owned()
        };
        Ok(RememberTarget {
            path,
            category,
            route: Some(route),
            text: stored,
            bot_private: bot.is_some(),
        })
    }

    /// Appends one record directly to today's (or `date`'s) per-device episodic shard
    /// `episodic/YYYY-MM-DD/<deviceId>.jsonl`, enforcing shard cap (256 KiB) and file budget.
    pub fn append_episodic_record(
        &mut self,
        date: &str,
        record: EpisodicRecord,
    ) -> Result<String, MemoryError> {
        if let Err(rules) = scan_for_secrets(&record.text) {
            return Err(MemoryError::SecretRefused { rules });
        }
        let tombstones = read_tombstones(&self.root)?;
        if let Some(ts) = check_anti_resurrection(
            &tombstones,
            record.path.as_deref(),
            Some(&record.id),
            record.source_id.as_deref(),
            &record.text,
        ) {
            return Err(MemoryError::Forgotten {
                tombstone_id: ts.tombstone_id.clone(),
            });
        }
        self.append_episodic_internal(date, &record)
    }

    pub(super) fn append_episodic_internal(
        &mut self,
        date: &str,
        record: &EpisodicRecord,
    ) -> Result<String, MemoryError> {
        let shard_path = episodic::shard_logical_path(date, &self.device_id)?;
        let old_bytes = safe_read_to_string(&self.root, Path::new(&shard_path))?
            .map_or(0u64, |s| s.len() as u64);
        let line_len = serde_json::to_string(record)?.len() as u64 + 1;
        check_file_write_budget(
            &self.root,
            old_bytes,
            old_bytes.saturating_add(line_len),
            self.config.files_hard_bytes,
        )?;

        let (rel_path, line_json, _) = append_record(
            &self.root,
            date,
            &self.device_id,
            record,
            self.config.episodic_shard_max_bytes,
        )?;

        // Re-index the virtual merged view for this date.
        self.bump_mutation_epoch();
        self.reindex_episodic_date(date)?;

        // Emit AppendEpisodic sync op.
        let sha = sha256_hex(line_json.as_bytes());
        self.sync_db.append_local_op(
            &rel_path,
            MemoryOpKind::AppendEpisodic,
            Some(sha),
            Some(line_json),
            None,
            None,
            now_ms(),
        )?;

        Ok(rel_path)
    }

    /// Indexes and syncs Markdown episodic entries that the host's post-session extractor already
    /// appended to `shard_path` (`episodic/YYYY-MM-DD/<device>.md` or
    /// `bots/<botId>/episodic/YYYY-MM-DD/<device>.md`): re-indexes the shard (the merged day view
    /// for shared shards) and, for synced shards, emits an `AppendEpisodic` op whose body is the
    /// appended Markdown so peers merge the same entries.
    pub fn record_local_episodic_append(
        &mut self,
        shard_path: &str,
        appended_markdown: &str,
    ) -> Result<(), MemoryError> {
        let info = classify_path(shard_path)?;
        if info.kind != MemoryFileKind::Episodic || !info.path.ends_with(".md") {
            return Err(MemoryError::InvalidPath {
                path: info.path,
                reason: "episodic append must target a Markdown episodic shard".to_owned(),
            });
        }
        self.bump_mutation_epoch();
        self.reindex_episodic_shard_path(&info.path)?;
        if info.synced && !appended_markdown.trim().is_empty() {
            let sha = sha256_hex(appended_markdown.as_bytes());
            self.sync_db.append_local_op(
                &info.path,
                MemoryOpKind::AppendEpisodic,
                Some(sha),
                Some(appended_markdown.to_owned()),
                None,
                None,
                now_ms(),
            )?;
        }
        Ok(())
    }

    /// Prunes expired `episodic/YYYY-MM-DD/` and `bots/<botId>/episodic/YYYY-MM-DD/` shards
    /// strictly older than `retention` (`30d` or `90d`), replacing each expired shard with a
    /// compact provenance stub, appending a whole-path deletion tombstone to `forgotten.jsonl`,
    /// emitting Pen 2 `Forget` + stub `Put` sync ops so peers converge without resurrecting raw
    /// entries, and reindexing affected dates/bot shards.
    pub fn prune_expired_episodic(
        &mut self,
        retention: MemoryEpisodicRetention,
        now: DateTime<Utc>,
    ) -> Result<PruneExpiredEpisodicResult, MemoryError> {
        let (retain_days, retention_label): (u64, &str) = match retention {
            MemoryEpisodicRetention::Never => return Ok(PruneExpiredEpisodicResult::default()),
            MemoryEpisodicRetention::Days30 => (30, "30d"),
            MemoryEpisodicRetention::Days90 => (90, "90d"),
        };
        let Some(cutoff) = now.date_naive().checked_sub_days(Days::new(retain_days)) else {
            return Ok(PruneExpiredEpisodicResult::default());
        };

        let candidates = collect_expired_episodic_shards(&self.root, cutoff)?;
        if candidates.is_empty() {
            return Ok(PruneExpiredEpisodicResult::default());
        }

        self.bump_mutation_epoch();
        let today = now.format("%Y-%m-%d").to_string();
        let now_ts = now.to_rfc3339_opts(SecondsFormat::Millis, true);
        let ts_ms = now.timestamp_millis().max(0) as u64;

        let mut result = PruneExpiredEpisodicResult::default();
        let mut touched_shared_dates: BTreeSet<String> = BTreeSet::new();

        for (rel_path, date_str, fname, is_bot_shard) in candidates {
            let Some(raw) = safe_read_to_string(&self.root, Path::new(&rel_path))? else {
                continue;
            };
            if is_pruned_stub(&raw) {
                continue;
            }
            let original_entries = if fname.ends_with(".jsonl") {
                raw.lines().filter(|l| !l.trim().is_empty()).count()
            } else {
                raw.lines()
                    .filter(|l| l.trim().starts_with("<!-- e:"))
                    .count()
                    .max(
                        raw.lines()
                            .filter(|l| {
                                let t = l.trim_start();
                                t.starts_with("- ") || t.starts_with("* ")
                            })
                            .count(),
                    )
            };

            let content_hash = sha256_hex(raw.as_bytes());
            let id_seed = format!("{rel_path}\n{content_hash}");
            let id_hash = sha256_hex(id_seed.as_bytes());
            let tombstone_id = format!("ret-{date_str}-{}", &id_hash[..12]);

            let stub = format!(
                "# Episodic Log — {date_str} (pruned {today})\n<!-- pruned:{today} retention:{retention_label} original_entries:{original_entries} -->\n- [pruned] Daily notes retired under {retention_label} retention policy; provenance stub preserved.\n"
            );

            let mut purged_devices = BTreeSet::new();
            purged_devices.insert(self.device_id.clone());

            let tombstone = ForgetTombstone {
                tombstone_id: tombstone_id.clone(),
                memory_id: None,
                sentence: None,
                source_id: None,
                path: Some(rel_path.clone()),
                page_id: None,
                salt: None,
                shingle_hashes: Vec::new(),
                redacted_label: Some(format!("[retention-pruned episodic shard {date_str}]")),
                content_sha256: Some(content_hash.clone()),
                hlc: None,
                origin: None,
                purged_devices,
                at: now_ts.clone(),
                actor: "memory-retention".to_owned(),
            };

            // 1. Purge any unACKed AppendEpisodic ops targeting this expired shard.
            let _ = self.sync_db.purge_for_tombstone(&tombstone)?;

            // 2. Emit Pen 2 whole-path Forget op so peers drop expired raw content and record
            //    anti-resurrection tombstone.
            let forget_op = self.sync_db.append_local_op(
                &rel_path,
                MemoryOpKind::Forget,
                Some(content_hash),
                None,
                Some(tombstone.to_target()),
                None,
                ts_ms,
            )?;

            // 3. Persist causally-stamped tombstone to `forgotten.jsonl`.
            let mut stamped = tombstone.redacted_for_disk();
            stamped.hlc = Some(forget_op.hlc);
            stamped.origin = Some(forget_op.origin.clone());
            let _ = append_tombstone(&self.root, &stamped)?;

            // 4. Write provenance stub atomically on disk.
            atomic_write(&self.root, Path::new(&rel_path), stub.as_bytes())?;

            // 5. Emit Pen 2 Put op carrying the provenance stub (chained onto `forget_op` so
            //    peers apply it conflict-free right after purging the expired shard).
            let stub_sha = sha256_hex(stub.as_bytes());
            let put_op = self.sync_db.append_local_op(
                &rel_path,
                MemoryOpKind::Put,
                Some(stub_sha.clone()),
                Some(stub),
                None,
                Some((forget_op.hlc, forget_op.origin)),
                ts_ms,
            )?;
            self.sync_db.set_lww(&LwwRecord {
                path: rel_path.clone(),
                hlc: put_op.hlc,
                origin: self.device_id.clone(),
                content_sha256: stub_sha,
                deleted: false,
            })?;

            if is_bot_shard {
                self.reindex_regular_file(&rel_path)?;
                if self.vector_index.is_available() {
                    let _ = self.vector_index.remove_path(&rel_path);
                }
            } else {
                touched_shared_dates.insert(date_str);
            }

            result.pruned_shards = result.pruned_shards.saturating_add(1);
            result.modified_paths.push(rel_path);
            result.tombstone_ids.push(tombstone_id);
        }

        for date in touched_shared_dates {
            self.reindex_episodic_date(&date)?;
            if self.vector_index.is_available()
                && let Ok(vpath) = episodic::virtual_logical_path(&date)
            {
                let _ = self.vector_index.remove_path(&vpath);
            }
        }

        result.modified_paths.sort();
        Ok(result)
    }

    /// Forgets and purges matching content across L1, scoped pages, episodic shards, conflicts,
    /// `.history/`, `.index/`, and unACKed sync journal/inbox ops. Emits a synced `Forget` op.
    /// ALWAYS allowed even when over the 64 MiB hard file budget!
    pub fn forget(&mut self, req: ForgetRequest) -> Result<MemoryForgetResult, MemoryError> {
        self.forget_with_bot_scope(req, BotPurgeScope::All)
    }

    /// Executes a permanent forget constrained by `bot_scope` so MCP callers cannot scrub or
    /// delete another bot's private `bots/<otherBotId>/*` files or history via unscoped selectors.
    pub fn forget_with_bot_scope(
        &mut self,
        req: ForgetRequest,
        bot_scope: BotPurgeScope<'_>,
    ) -> Result<MemoryForgetResult, MemoryError> {
        let path = match req.path.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(p) => {
                let info = classify_path(p)?;
                Some(info.path)
            }
            None => None,
        };
        let memory_id = req
            .memory_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let sentence = req
            .sentence
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let source_id = req
            .source_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);

        let existing_for_path = if let Some(ref p) = path {
            safe_read_to_string(&self.root, Path::new(p)).ok().flatten()
        } else {
            None
        };
        let is_whole_path =
            path.is_some() && memory_id.is_none() && sentence.is_none() && source_id.is_none();
        let content_sha256 = if is_whole_path {
            existing_for_path.as_ref().map(|c| sha256_hex(c.as_bytes()))
        } else {
            None
        };
        let page_id = path
            .as_deref()
            .zip(existing_for_path.as_deref())
            .map(|(p, c)| page_id_for_doc(p, c));

        let mut purged_devices = BTreeSet::new();
        purged_devices.insert(self.device_id.clone());

        let mut tombstone = ForgetTombstone {
            tombstone_id: crate::io::generated_hex_id("fg-"),
            memory_id,
            sentence,
            source_id,
            path: path.clone(),
            page_id,
            salt: None,
            shingle_hashes: Vec::new(),
            redacted_label: None,
            content_sha256,
            hlc: None,
            origin: None,
            purged_devices,
            at: now_rfc3339(),
            actor: req.actor,
        };
        tombstone.populate_salted_shingles_from_sentence();

        if !tombstone.has_selector() {
            return Err(MemoryError::InvalidRequest(
                "forget requires at least one selector (memory_id, sentence, source_id, or path)"
                    .to_owned(),
            ));
        }

        // Keep forgets targeting strictly unsynced paths (`threads/*`, `projects/local-*`) local
        // so private thread/local paths and sentences never leak into synced `forgotten.jsonl` or
        // Pen 2 sync ops.
        let unsynced_path_target = path
            .as_deref()
            .is_some_and(|p| classify_path(p).is_ok_and(|info| !info.synced));

        let thread_scope = match req.caller_thread_id.as_deref() {
            Some(tid) => ThreadPurgeScope::OnlyThread(tid),
            None => ThreadPurgeScope::All,
        };
        let mut res = self.execute_forget_scoped(
            &tombstone,
            !unsynced_path_target,
            !unsynced_path_target,
            thread_scope,
            bot_scope,
            None,
            now_ms(),
        )?;

        // Forgetting a whole page forgets the whole logical page: every part and history page
        // existing now gets its own whole-path tombstone (own HLC and content hash), so each member
        // keeps the same causal checks as any page against delayed Puts, snapshots and newer
        // writes, and no content the page moved into a member survives the forget.
        if is_whole_path
            && let Some(main) = path.as_deref()
            && parts::member_page_path(main, parts::FamilyMember::History).is_some()
        {
            for (_, member) in parts::list_family_members(&self.root, main)? {
                let sub = self.forget_with_bot_scope(
                    ForgetRequest {
                        path: Some(member),
                        actor: tombstone.actor.clone(),
                        caller_thread_id: req.caller_thread_id.clone(),
                        ..ForgetRequest::default()
                    },
                    bot_scope,
                )?;
                res.removed_files.extend(sub.removed_files);
                res.updated_files.extend(sub.updated_files);
                res.scrubbed_history_entries = res
                    .scrubbed_history_entries
                    .saturating_add(sub.scrubbed_history_entries);
                res.purged_ops = res.purged_ops.saturating_add(sub.purged_ops);
                res.removed_conflicts = res.removed_conflicts.saturating_add(sub.removed_conflicts);
                res.noop &= sub.noop;
            }
        }
        Ok(res)
    }

    pub(super) fn execute_forget(
        &mut self,
        tombstone: &ForgetTombstone,
        persist_tombstone: bool,
        emit_sync_op: bool,
        thread_scope: ThreadPurgeScope<'_>,
        remote_stamp: Option<(MemoryHlc, String)>,
        ts_ms: u64,
    ) -> Result<MemoryForgetResult, MemoryError> {
        self.execute_forget_scoped(
            tombstone,
            persist_tombstone,
            emit_sync_op,
            thread_scope,
            BotPurgeScope::All,
            remote_stamp,
            ts_ms,
        )
    }

    #[allow(clippy::too_many_arguments)] // reason: each argument is one part of a single scoped forget (moved unchanged)
    pub(super) fn execute_forget_scoped(
        &mut self,
        tombstone: &ForgetTombstone,
        persist_tombstone: bool,
        emit_sync_op: bool,
        thread_scope: ThreadPurgeScope<'_>,
        bot_scope: BotPurgeScope<'_>,
        remote_stamp: Option<(MemoryHlc, String)>,
        ts_ms: u64,
    ) -> Result<MemoryForgetResult, MemoryError> {
        // 1. Determine if a remote/snapshot whole-path tombstone is superseded by a strictly newer
        // distinct local write (commutation: newer distinct Put wins over older whole-path Forget,
        // while exact forgotten content hash is always purged).
        let preserve_canonical_path: Option<String> = if !emit_sync_op
            && tombstone.is_whole_path_tombstone()
            && let Some(tp) = tombstone.path.as_deref()
        {
            let disk_matches_forgotten = tombstone.content_sha256.as_deref().is_some_and(|h| {
                safe_read_to_string(&self.root, Path::new(tp))
                    .ok()
                    .flatten()
                    .is_some_and(|c| sha256_hex(c.as_bytes()) == h)
            });
            if disk_matches_forgotten {
                None
            } else if let Some((del_hlc, ref del_origin)) = remote_stamp {
                match self.sync_db.get_lww(tp)? {
                    Some(cur)
                        if !cur.deleted
                            && crate::hlc::compare_hlc_origin(
                                &del_hlc,
                                del_origin,
                                &cur.hlc,
                                &cur.origin,
                            ) == std::cmp::Ordering::Less =>
                    {
                        Some(tp.to_owned())
                    }
                    _ => None,
                }
            } else if tombstone.content_sha256.is_some()
                && safe_read_to_string(&self.root, Path::new(tp))?.is_some()
            {
                // Snapshot replay of an historical whole-path tombstone whose forgotten hash
                // does not match the distinct file currently on disk.
                Some(tp.to_owned())
            } else {
                None
            }
        } else {
            None
        };

        // 2. Purge files, episodic shards, conflicts, and `.history/*.jsonl`
        let file_outcome = purge_files_and_history_with_bot_scope(
            &self.root,
            tombstone,
            thread_scope,
            bot_scope,
            preserve_canonical_path.as_deref(),
        )?;

        // 3. Update `.index/fts.sqlite` and `.index/bekko-vectors.*` immediately
        self.bump_mutation_epoch();
        for removed in &file_outcome.removed_files {
            self.index.remove_doc(removed)?;
            if self.vector_index.is_available() {
                let _ = self.vector_index.remove_path(removed);
            }
        }
        for updated in &file_outcome.updated_files {
            if !updated.starts_with("episodic/") {
                self.reindex_regular_file(updated)?;
            }
            if self.vector_index.is_available() {
                let _ = self.vector_index.remove_path(updated);
            }
        }
        for date in &file_outcome.touched_episodic_dates {
            self.reindex_episodic_date(date)?;
            if self.vector_index.is_available()
                && let Ok(vpath) = episodic::virtual_logical_path(date)
            {
                let _ = self.vector_index.remove_path(&vpath);
            }
        }

        // 4. Purge unACKed matching ops in `.sync/sync.sqlite` (sync_ops + sync_inbox)
        let purged_ops = self.sync_db.purge_for_tombstone(tombstone)?;

        // 5. Emit synced `MemoryOpKind::Forget` op so peers converge and purge too
        let stamp = if emit_sync_op {
            let target = tombstone.to_target();
            let op_path = tombstone
                .path
                .clone()
                .unwrap_or_else(|| FORGOTTEN_PATH.to_owned());
            let op = self.sync_db.append_local_op(
                &op_path,
                MemoryOpKind::Forget,
                tombstone.content_sha256.clone(),
                None,
                Some(target),
                None,
                ts_ms,
            )?;
            Some((op.hlc, op.origin))
        } else {
            remote_stamp
        };

        // 6. Persist redacted salted-shingle tombstone to `forgotten.jsonl` with causal stamp
        // (only for synced scope).
        if persist_tombstone {
            let mut stamped = tombstone.redacted_for_disk();
            stamped.purged_devices.insert(self.device_id.clone());
            if let Some((hlc, ref origin)) = stamp {
                stamped.hlc = Some(hlc);
                stamped.origin = Some(origin.clone());
            }
            let _ = append_tombstone(&self.root, &stamped)?;
        }

        // 6. Keep a causal `deleted = true` LWW tombstone record on removed synced paths so
        // pre-forget stale Puts arriving later are rejected while post-forget fresh Puts sync.
        if let Some((del_hlc, del_origin)) = stamp {
            let is_lww_tracked = |p: &str| {
                classify_path(p).is_ok_and(|info| {
                    info.synced
                        && (info.writable_by_edit
                            || (info.kind == MemoryFileKind::Episodic && !info.virtual_merged))
                })
            };
            let mut deleted_paths: BTreeSet<String> = file_outcome
                .removed_files
                .iter()
                .filter(|p| is_lww_tracked(p))
                .cloned()
                .collect();
            if tombstone.is_whole_path_tombstone()
                && let Some(tp) = tombstone.path.as_deref()
                && is_lww_tracked(tp)
            {
                deleted_paths.insert(tp.to_owned());
            }
            for p in deleted_paths {
                let should_stamp = match self.sync_db.get_lww(&p)? {
                    Some(cur) => {
                        crate::hlc::compare_hlc_origin(&del_hlc, &del_origin, &cur.hlc, &cur.origin)
                            != std::cmp::Ordering::Less
                    }
                    None => true,
                };
                if should_stamp {
                    self.sync_db.set_lww(&LwwRecord {
                        path: p,
                        hlc: del_hlc,
                        origin: del_origin.clone(),
                        content_sha256: String::new(),
                        deleted: true,
                    })?;
                }
            }
        }

        // 7. Old page images in the SQLite write-ahead logs still hold the forgotten text after
        // the rows are deleted; fold them into the main files (whose freed pages
        // secure_delete zeroes) and truncate the logs. If a reader blocks that, the forget still
        // completes (local and synced forgets alike); the failure stays in pending_wal_purge for
        // the caller to report and maintenance retries the purge.
        let _purged_or_pending = self.purge_wals();

        let noop = file_outcome.removed_files.is_empty()
            && file_outcome.updated_files.is_empty()
            && file_outcome.scrubbed_history_entries == 0
            && purged_ops == 0
            && file_outcome.removed_conflicts == 0;

        Ok(MemoryForgetResult {
            external_untouched: Vec::new(),
            tombstone_id: tombstone.tombstone_id.clone(),
            removed_files: file_outcome.removed_files,
            updated_files: file_outcome.updated_files,
            scrubbed_history_entries: file_outcome.scrubbed_history_entries,
            purged_ops,
            removed_conflicts: file_outcome.removed_conflicts,
            noop,
        })
    }
}

/// Target of one remember: page, stored wording and taxonomy route.
struct RememberTarget {
    path: String,
    category: Option<MemoryCategory>,
    route: Option<taxonomy::TaxonomyRoute>,
    text: String,
    bot_private: bool,
}

/// Entity kind as written into frontmatter: lower-case letters, digits and dashes, at most 24.
fn clean_entity_kind(raw: &str) -> String {
    raw.trim()
        .to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric() || *c == '-')
        .take(24)
        .collect()
}
