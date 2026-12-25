//! The library's own changes (archive, purpose, opened) and summaries. None of them makes a version
//! or moves `updated_at_ms`.

use goat2_contracts::{
    ARTIFACT_PREVIEWS_MAX, ArtifactPreview, ArtifactPreviewsValue, ArtifactPurpose,
    ArtifactSearchIn, ArtifactSort, ArtifactView, ClientFrame, CommandValue,
};

use super::{extract, purpose as rules, *};

/// What the purpose rules decide from, for an artifact neither a person nor an agent filed.
pub(super) struct RuleInput {
    pub artifact_id: ArtifactId,
    pub version: u32,
    pub version_id: String,
    pub title_key: String,
    pub kind: ArtifactKind,
    pub storage: bool,
    pub rule: Option<String>,
}

/// The artifact as the rules see it; `None` when it is gone or a person or an agent chose.
pub(super) fn load_rule_input(
    conn: &Connection,
    artifact_id: &ArtifactId,
) -> Result<Option<RuleInput>, ArtifactStoreError> {
    conn.prepare_cached("SELECT latest_version, latest_version_id, title_key, kind, capabilities_json, purpose_rule FROM artifacts WHERE artifact_id = ?1 AND purpose_source = 'rule'")
        .and_then(|mut stmt| {
            stmt.query_row(params![artifact_id.as_str()], |r| {
                let kind: String = r.get(3)?;
                let caps: String = r.get(4)?;
                Ok(RuleInput {
                    artifact_id: artifact_id.clone(),
                    version: r.get(0)?,
                    version_id: r.get(1)?,
                    title_key: r.get(2)?,
                    kind: serde_json::from_value(serde_json::Value::String(kind))
                        .unwrap_or(ArtifactKind::Unknown(String::new())),
                    storage: serde_json::from_str::<ArtifactCapabilities>(&caps)
                        .is_ok_and(|caps| caps.storage),
                    rule: r.get(5)?,
                })
            })
        })
        .optional()
        .map_err(sql)
}

/// Files the artifact by the rules, unless it changed since `input` was read: a person's or an
/// agent's choice, another title and a newer version all win. Answers whether it was filed.
pub(super) fn store_rule(
    conn: &Connection,
    input: &RuleInput,
    interactive: bool,
) -> Result<bool, ArtifactStoreError> {
    let (purpose, rule) =
        rules::classify(&input.title_key, &input.kind, interactive || input.storage);
    conn.prepare_cached("UPDATE artifacts SET purpose = ?4, purpose_rule = ?5 WHERE artifact_id = ?1 AND purpose_source = 'rule' AND latest_version_id = ?2 AND title_key = ?3")
        .and_then(|mut stmt| {
            stmt.execute(params![
                input.artifact_id.as_str(),
                input.version_id,
                input.title_key,
                purpose.as_str(),
                rule
            ])
        })
        .map(|changed| changed > 0)
        .map_err(sql)
}

impl ArtifactStore {
    /// Archives an artifact or brings it back. Archiving twice keeps the first time.
    pub fn set_archived(
        &self,
        artifact_id: &ArtifactId,
        archived: bool,
    ) -> Result<ArtifactDetailValue, ArtifactStoreError> {
        let now = archived.then(|| to_i64(self.now()));
        self.change_library(
            artifact_id,
            "UPDATE artifacts SET archived_at_ms = ?2 WHERE artifact_id = ?1 AND (archived_at_ms IS NULL) = (?2 IS NOT NULL)",
            now,
        )
    }

    /// A person opened the artifact now.
    pub fn mark_opened(
        &self,
        artifact_id: &ArtifactId,
    ) -> Result<ArtifactDetailValue, ArtifactStoreError> {
        self.change_library(
            artifact_id,
            "UPDATE artifacts SET last_opened_at_ms = ?2 WHERE artifact_id = ?1",
            to_i64(self.now()),
        )
    }

    /// Sets the purpose as a person; `None` gives it back to the rules.
    pub fn set_purpose(
        &self,
        artifact_id: &ArtifactId,
        purpose: Option<&ArtifactPurpose>,
    ) -> Result<ArtifactDetailValue, ArtifactStoreError> {
        if purpose.is_some_and(|p| !p.is_known()) {
            return Err(err(Code::InvalidRequest, "unknown artifact purpose"));
        }
        let person = purpose.is_some();
        let detail = self.change_library(
            artifact_id,
            "UPDATE artifacts SET purpose = COALESCE(?2, 'other'), purpose_source = IIF(?2 IS NULL, 'rule', 'person'), purpose_rule = NULL WHERE artifact_id = ?1",
            purpose.map(ArtifactPurpose::as_str),
        )?;
        if person {
            return Ok(detail);
        }
        self.apply_rules(artifact_id);
        self.detail(artifact_id)
    }

    /// Runs the purpose rules on one artifact whose `purpose_rule` was just cleared. Best effort: a
    /// row it cannot settle (its text cannot be read now, or a writer changed it meanwhile) keeps no rule
    /// id, and the sweep comes back to it.
    pub(super) fn apply_rules(&self, artifact_id: &ArtifactId) {
        for _ in 0..2 {
            let input = self
                .reader()
                .and_then(|conn| load_rule_input(&conn, artifact_id));
            let Ok(Some(input)) = input else { return };
            let Ok(interactive) = self.is_interactive(&input) else {
                return;
            };
            if store_rule(&self.writer(), &input, interactive).unwrap_or(false) {
                return;
            }
        }
    }

    /// Reads the text only when the rules need it. A damaged one counts as a plain page; one that
    /// cannot be read now is an error, so the artifact is not filed without it.
    pub(super) fn is_interactive(&self, input: &RuleInput) -> Result<bool, ArtifactStoreError> {
        if !rules::needs_text(&input.title_key, &input.kind) {
            return Ok(false);
        }
        match self.read(&input.artifact_id, Some(input.version)) {
            Ok(content) => Ok(rules::is_interactive(&input.kind, &content.text)),
            Err(e) if e.code == Code::Corrupt => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// Runs one single-row update; a missing artifact is `not_found` through [Self::detail].
    fn change_library(
        &self,
        artifact_id: &ArtifactId,
        statement: &str,
        value: impl rusqlite::ToSql,
    ) -> Result<ArtifactDetailValue, ArtifactStoreError> {
        let _permit = self.inner.writes.try_acquire()?;
        self.writer()
            .execute(statement, params![artifact_id.as_str(), value])
            .map_err(sql)?;
        self.detail(artifact_id)
    }

    /// Summaries of versions, in the asked order; a version that is gone or damaged is left out.
    pub fn previews(
        &self,
        version_ids: &[ArtifactVersionId],
    ) -> Result<ArtifactPreviewsValue, ArtifactStoreError> {
        if version_ids.is_empty()
            || version_ids.len() > ARTIFACT_PREVIEWS_MAX
            || version_ids.iter().any(|id| !id.is_well_formed())
        {
            return Err(err(
                Code::InvalidRequest,
                "invalid artifact preview request",
            ));
        }
        let mut previews = Vec::with_capacity(version_ids.len());
        for version_id in version_ids {
            if let Some(preview) = self.preview(version_id)? {
                previews.push(preview);
            }
        }
        Ok(ArtifactPreviewsValue { previews })
    }

    fn preview(
        &self,
        version_id: &ArtifactVersionId,
    ) -> Result<Option<ArtifactPreview>, ArtifactStoreError> {
        let found: Option<(String, u32)> = self
            .reader()?
            .prepare_cached(
                "SELECT artifact_id, version FROM artifact_versions WHERE version_id = ?1",
            )
            .and_then(|mut stmt| {
                stmt.query_row(params![version_id.as_str()], |r| Ok((r.get(0)?, r.get(1)?)))
            })
            .optional()
            .map_err(sql)?;
        let Some((artifact_id, version)) = found else {
            return Ok(None);
        };
        if let Some((text, truncated)) =
            search::stored_summary(&*self.reader()?, version_id.as_str(), &artifact_id)?
        {
            return Ok(Some(ArtifactPreview {
                artifact_id: ArtifactId::new(artifact_id),
                version_id: version_id.clone(),
                text,
                truncated,
            }));
        }
        let content = match self.read(&ArtifactId::new(artifact_id), Some(version)) {
            Ok(content) => content,
            Err(e) if e.code == Code::Busy => return Err(e),
            Err(_) => return Ok(None),
        };
        let (text, truncated) = extract::summary(&content.artifact.kind, &content.text);
        Ok(Some(ArtifactPreview {
            artifact_id: content.artifact.artifact_id,
            version_id: version_id.clone(),
            text,
            truncated,
        }))
    }

    /// Answers a library read frame (`artifact_query`, `artifact_facets`, `artifact_previews`).
    pub fn library_read(&self, frame: ClientFrame) -> Result<CommandValue, ArtifactStoreError> {
        let mut value = CommandValue::default();
        match frame {
            ClientFrame::ArtifactQuery {
                view,
                query,
                search_in,
                kind,
                purpose,
                project_id,
                thread_id,
                source_kind,
                sort,
                limit,
                cursor,
                ..
            } => {
                let page = self.query(&LibraryQuery {
                    filter: LibraryFilter {
                        view: view.unwrap_or(ArtifactView::All),
                        query,
                        search_in: search_in.unwrap_or(ArtifactSearchIn::Title),
                        kind,
                        purpose,
                        project_id,
                        thread_id,
                        source_kind,
                    },
                    sort: sort.unwrap_or(ArtifactSort::Updated),
                    limit,
                    cursor,
                })?;
                value.artifact_query = Some(Box::new(page));
            }
            ClientFrame::ArtifactFacets {
                view,
                query,
                search_in,
                kind,
                purpose,
                project_id,
                thread_id,
                source_kind,
                ..
            } => {
                let facets = self.facets(&LibraryFilter {
                    view: view.unwrap_or(ArtifactView::All),
                    query,
                    search_in: search_in.unwrap_or(ArtifactSearchIn::Title),
                    kind,
                    purpose,
                    project_id,
                    thread_id,
                    source_kind,
                })?;
                value.artifact_facets = Some(Box::new(facets));
            }
            ClientFrame::ArtifactPreviews { version_ids, .. } => {
                value.artifact_previews = Some(Box::new(self.previews(&version_ids)?));
            }
            _ => return Err(err(Code::InvalidRequest, "not a library read")),
        }
        Ok(value)
    }

    /// Runs a library change frame and answers the artifact as it is now.
    pub fn library_write(
        &self,
        frame: ClientFrame,
    ) -> Result<ArtifactDetailValue, ArtifactStoreError> {
        match frame {
            ClientFrame::ArtifactSetArchived {
                artifact_id,
                archived,
                ..
            } => self.set_archived(&artifact_id, archived),
            ClientFrame::ArtifactSetPurpose {
                artifact_id,
                purpose,
                ..
            } => self.set_purpose(&artifact_id, purpose.as_ref()),
            ClientFrame::ArtifactMarkOpened { artifact_id, .. } => self.mark_opened(&artifact_id),
            _ => Err(err(Code::InvalidRequest, "not a library change")),
        }
    }
}
