//! Prompt blocks, `session/prompt`, settings and config writes.

use super::*;
use crate::agents::antigravity_recovery::quotes_a_tool;
use goat2_engine_api::tagged_section::{defuse_tag, tagged_section};

#[path = "inline_media.rs"]
mod inline_media;
use inline_media::read_inline_media;

/// Marks the session's instructions in the first prompt of an agent without a system prompt slot, so
/// they end where the message begins. No other text of a prompt can carry the tag.
const INSTRUCTIONS_TAG: &str = "goat_session_instructions";

/// Whether a prompt's text is a slash command: `/name` at its very start, ended by whitespace or the
/// text. A path (`/Users/sam/lib.rs`) or other text that starts with a slash is a message.
fn is_slash_command(text: &str) -> bool {
    let Some(command) = text.strip_prefix('/') else {
        return false;
    };
    let name = command
        .split(char::is_whitespace)
        .next()
        .unwrap_or_default();
    name.starts_with(|c: char| c.is_ascii_alphabetic())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b':' | b'-'))
}

/// What a failed prompt says about the account ([Shared::read_account_failure]).
struct AccountFailure {
    /// The flavor's own words for a refused sign-in.
    sign_in: Option<String>,
    /// The shared reading found a refused sign-in.
    refused: bool,
    /// The usage limit and the reset it named.
    usage_limit: Option<(String, Option<String>)>,
    /// The error repeats what a tool or an MCP server met, so it says nothing about the account.
    quoted: bool,
}

impl AccountFailure {
    fn is_sign_in(&self) -> bool {
        self.sign_in.is_some() || self.refused
    }
    /// What to ask the person, when the sign-in was refused.
    fn sign_in_request(&self) -> Option<String> {
        self.sign_in.clone().or_else(|| {
            self.refused
                .then(|| "Sign in to the agent to continue.".to_owned())
        })
    }
}

impl Shared {
    /// The prompt's content blocks, and whether `preamble` went in front of them.
    pub(super) fn prompt_blocks(
        &self,
        inputs: &[EngineInput],
        preamble: Option<String>,
    ) -> Result<(Vec<ContentBlock>, bool), String> {
        let (blocks, sent_preamble, _) =
            self.prompt_blocks_with_clarification(inputs, preamble, None)?;
        Ok((blocks, sent_preamble))
    }

    /// [Self::prompt_blocks] with an optional one-shot `resume_clarification` block prepended
    /// after `preamble` (still skipped on `/` slash commands and never counting as user content).
    pub(super) fn prompt_blocks_with_clarification(
        &self,
        inputs: &[EngineInput],
        preamble: Option<String>,
        resume_clarification: Option<String>,
    ) -> Result<(Vec<ContentBlock>, bool, bool), String> {
        let init = self.init.get().cloned().unwrap_or_default();
        let resolve =
            |a: &ChatAttachment| self.resolver.as_ref().and_then(|r| r(&self.thread_id, a));
        let slash_commands = self.flavor.defuses_untrusted_slash_commands().then(|| {
            let state = self.state();
            slash_defuse::collect_command_names(
                state.available_commands.as_deref(),
                self.flavor.untrusted_slash_command_fallbacks(),
            )
        });
        let mut text = if let Some(commands) = slash_commands.as_ref() {
            inputs
                .iter()
                .map(|i| slash_defuse::defuse_engine_input(i, commands))
                .collect::<Vec<_>>()
                .join("\n\n")
        } else {
            inputs
                .iter()
                .map(|i| i.text.as_str())
                .collect::<Vec<_>>()
                .join("\n\n")
        };
        text = self.flavor.rewrite_user_text(text);
        // A picked skill is written `$name`. One the agent lists as a tagged command
        // ([crate::probe::registry]) runs as `/name`. Where commands of untrusted text are defused,
        // only the author's own words may become one.
        let authored = match slash_commands {
            None => usize::MAX,
            Some(_) => (inputs.first())
                .and_then(|input| input.verified_authored_range().ok().flatten())
                .map_or(0, |range| if range.start == 0 { range.end } else { 0 }),
        };
        if let Some(rest) = text.strip_prefix('$')
            && let Some(name) = rest.split(char::is_whitespace).next()
            && name.len() < authored
            && let Some(command) = crate::probe::registry::skill_command(
                self.state()
                    .available_commands
                    .as_deref()
                    .unwrap_or_default(),
                name,
            )
        {
            text = format!("/{command}{}", &rest[name.len()..]);
        }
        let attachments: Vec<&ChatAttachment> =
            inputs.iter().flat_map(|i| i.attachments.iter()).collect();
        // v1 providerMessageTextWithAttachmentPaths (attachmentPrompt.ts:154-176).
        for attachment in &attachments {
            let kind = match attachment.kind {
                ChatAttachmentType::Image => "image",
                ChatAttachmentType::File => "file",
                ChatAttachmentType::Unknown(ref kind) => {
                    return Err(format!("Unsupported attachment type: {kind}"));
                }
            };
            let context = match resolve(attachment) {
                Some(path) => format!(
                    "[Attached {kind} \"{}\" is saved at: {}]",
                    attachment.name,
                    path.display()
                ),
                None => format!(
                    "[Attached {kind} \"{}\" is unavailable: could not resolve a saved path for attachment '{}'.]",
                    attachment.name, attachment.id
                ),
            };
            let context = match slash_commands.as_ref() {
                Some(commands) => slash_defuse::defuse_text(&context, commands),
                None => context,
            };
            text = if text.is_empty() {
                context
            } else {
                format!("{text}\n\n{context}")
            };
        }
        text = defuse_tag(&text, INSTRUCTIONS_TAG).into_owned();
        let mut blocks = Vec::new();
        // Slash commands must stay first: v1 acpAppContext.ts:63-64 skips the context for them and
        // does not commit it, so the next prompt still carries it (final review finding 10).
        let is_slash = is_slash_command(&text);
        let mut sent_preamble = false;
        let mut sent_clarification = false;
        if let Some(preamble) = preamble.filter(|p| !p.trim().is_empty())
            && !is_slash
        {
            let preamble = match slash_commands.as_ref() {
                Some(commands) => slash_defuse::defuse_text(&preamble, commands),
                None => preamble,
            };
            let section = tagged_section(INSTRUCTIONS_TAG, &preamble);
            blocks.push(ContentBlock::Text(TextContent::new(section)));
            sent_preamble = true;
        }
        if let Some(clarification) = resume_clarification.filter(|c| !c.trim().is_empty())
            && !is_slash
        {
            let clarification = match slash_commands.as_ref() {
                Some(commands) => slash_defuse::defuse_text(&clarification, commands),
                None => clarification,
            };
            blocks.push(ContentBlock::Text(TextContent::new(clarification)));
            sent_clarification = true;
        }
        let synthetic_prefix_len = blocks.len();
        if !text.is_empty() {
            blocks.push(ContentBlock::Text(TextContent::new(text)));
        }
        let resolved: Vec<(&ChatAttachment, Option<PathBuf>)> =
            attachments.iter().map(|a| (*a, resolve(a))).collect();
        {
            // The agent may read what was attached to it, and no other saved file.
            let mut files = self.attachment_files.lock().expect("attachments");
            for path in resolved.iter().filter_map(|(_, path)| path.clone()) {
                if !files.contains(&path) {
                    files.push(path);
                }
            }
            let excess = files.len().saturating_sub(MAX_READABLE_ATTACHMENTS);
            files.drain(..excess);
        }
        let prompt_attachments: Vec<PromptAttachment<'_>> = resolved
            .iter()
            .map(|(attachment, path)| PromptAttachment {
                attachment,
                path: path.as_deref(),
            })
            .collect();
        let (config_options, models) = {
            let state = self.state();
            (state.config_options.clone(), state.setup.models.clone())
        };
        if let Some(result) = self.flavor.prompt_attachment_blocks(
            &init,
            &config_options,
            models.as_ref(),
            &prompt_attachments,
        ) {
            for value in result? {
                blocks.push(
                    serde_json::from_value::<ContentBlock>(value)
                        .map_err(|e| format!("Invalid attachment content: {e}"))?,
                );
            }
        } else if self.flavor.supports_image_prompts(&init)
            || init.prompt_audio
            || init.prompt_embedded_context
        {
            const MAX_IMAGE_BYTES: u64 = 10 * 1024 * 1024;
            const MAX_MEDIA_BYTES: u64 = 20 * 1024 * 1024;
            const MAX_TOTAL_INLINE_BYTES: u64 = 30 * 1024 * 1024;
            use goat2_engine_api::audio::canonical_audio_mime;
            let mut entries = Vec::new();
            for (index, attachment) in attachments.iter().enumerate() {
                let mime = attachment
                    .mime_type
                    .split(';')
                    .next()
                    .unwrap_or_default()
                    .trim()
                    .to_ascii_lowercase();
                let is_image = attachment.kind == ChatAttachmentType::Image
                    && self.flavor.supports_image_prompts(&init)
                    && matches!(
                        mime.as_str(),
                        "image/gif" | "image/jpeg" | "image/png" | "image/webp"
                    );
                let declared = mime.starts_with("audio/");
                let canonical = canonical_audio_mime(&mime, &attachment.name, !declared);
                let is_audio = attachment.kind == ChatAttachmentType::File
                    && init.prompt_audio
                    && (declared || canonical.is_some());
                let inferred = is_audio && !declared;
                let is_pdf = attachment.kind == ChatAttachmentType::File
                    && init.prompt_embedded_context
                    && matches!(mime.as_str(), "application/pdf" | "application/x-pdf");
                if is_image || is_audio || is_pdf {
                    entries.push((
                        index,
                        *attachment,
                        mime,
                        canonical,
                        is_image,
                        is_audio,
                        is_pdf,
                        inferred,
                    ));
                }
            }
            // Admit strict/declared attachments before opportunistic extension-inferred audio so
            // inferred audio can never crowd out a previously valid strict prompt, then emit in
            // original attachment order.
            entries.sort_by_key(|(_, _, _, _, _, _, _, inferred)| u8::from(*inferred));
            let mut inline_total: u64 = 0;
            let mut slots: Vec<Option<ContentBlock>> = vec![None; attachments.len()];
            for (index, attachment, mime, canonical, is_image, is_audio, is_pdf, inferred) in
                entries
            {
                let limit = if is_image {
                    MAX_IMAGE_BYTES
                } else {
                    MAX_MEDIA_BYTES
                };
                let remaining = MAX_TOTAL_INLINE_BYTES.saturating_sub(inline_total);
                let (path, bytes) = match read_inline_media(
                    attachment,
                    resolve(attachment),
                    limit.min(remaining),
                    canonical,
                ) {
                    Ok(media) => media,
                    // Extension inference is opportunistic. These files were path-only before.
                    Err(_) if inferred => continue,
                    Err(reason) => return Err(reason),
                };
                let read_len = bytes.len() as u64;
                if is_pdf
                    && !bytes
                        .iter()
                        .take(1024)
                        .copied()
                        .collect::<Vec<_>>()
                        .windows(5)
                        .any(|w| w == b"%PDF-")
                {
                    return Err(format!(
                        "Attachment '{}' is not a valid PDF document.",
                        attachment.name
                    ));
                }
                inline_total = inline_total.saturating_add(read_len);
                use base64::Engine as _;
                let data = base64::engine::general_purpose::STANDARD.encode(&bytes);
                let block = if is_image {
                    ContentBlock::Image(ImageContent::new(data, mime))
                } else if is_audio {
                    serde_json::from_value::<ContentBlock>(json!({
                        "type": "audio",
                        "data": data,
                        "mimeType": canonical.unwrap_or(&mime),
                    }))
                    .map_err(|e| format!("Invalid attachment content: {e}"))?
                } else {
                    let uri = url::Url::from_file_path(&path)
                        .map_err(|_| format!("Invalid attachment '{}'", attachment.name))?
                        .to_string();
                    serde_json::from_value::<ContentBlock>(json!({
                        "type": "resource",
                        "resource": {
                            "uri": uri,
                            "mimeType": "application/pdf",
                            "blob": data,
                        }
                    }))
                    .map_err(|e| format!("Invalid attachment content: {e}"))?
                };
                slots[index] = Some(block);
            }
            blocks.extend(slots.into_iter().flatten());
        }
        if blocks.len() <= synthetic_prefix_len {
            return Err("A turn requires text or supported attachments.".into());
        }
        Ok((blocks, sent_preamble, sent_clarification))
    }

    /// Send one `session/prompt` for `turn_id`; its answer settles the turn in the background.
    /// With a gate (P0-01.8: the prompt carries the session's preamble or recalled memory) the
    /// prompt is written only under a permit of it, and this waits for the writer's verdict: a
    /// refused prompt is never written ([PromptNotSent::Refused]) and its answer is never awaited.
    /// `replay_id` is the message's [AcpFlavor::prompt_replay_id].
    pub(super) async fn send_prompt(
        self: &Arc<Self>,
        turn_id: String,
        prompt_seq: u64,
        blocks: Vec<ContentBlock>,
        gate: Option<Arc<dyn SendGate>>,
        run_id: Option<goat2_contracts::RunId>,
        replay_id: Option<String>,
    ) -> Result<(), PromptNotSent> {
        let failed = |e: &dyn std::fmt::Display| PromptNotSent::Failed(e.to_string());
        let conn = self.conn().map_err(|e| failed(&e))?.clone();
        self.flavor.prompt_sent(&self.session_id());
        let mut request = PromptRequest::new(self.session_id(), blocks);
        if let Some(meta) = meta_of(self.flavor.prompt_meta(&prompt_id_of(&turn_id, prompt_seq))) {
            request = request.meta(meta);
        }
        let message = UntypedMessage::new("session/prompt", request).map_err(|e| failed(&e))?;
        // v1 `watchPromptOutcome` (adapter.ts:6812-6830) starts before the prompt is sent.
        let watch = self
            .flavor
            .watch_prompt_outcome(&self.session_id(), &self.agent_env);
        let prepared = conn.prepare_request(message);
        let rpc_id = serde_json::to_string(prepared.raw_id()).unwrap_or_default();
        if let Some(turn) = self.state().turn.as_mut()
            && turn.turn_id == turn_id
        {
            turn.register_prompt_rpc_id(rpc_id.clone(), prompt_seq);
        }
        let before_write = run_id.map(|run_id| {
            let shared = Arc::downgrade(self);
            let turn_id = turn_id.clone();
            Box::new(move || {
                let Some(shared) = shared.upgrade() else {
                    return false;
                };
                let state = shared.state();
                if shared.closing.load(Ordering::SeqCst)
                    || shared.exited.load(Ordering::SeqCst)
                    || state.starting_stopped
                    || !state
                        .turn
                        .as_ref()
                        .is_some_and(|turn| turn.turn_id == turn_id && !turn.interrupted)
                {
                    return false;
                }
                emit(
                    &shared,
                    EngineEvent::TurnStarted {
                        run_id,
                        turn: goat2_contracts::EngineTurnRef {
                            driver: shared.flavor.engine_driver(),
                            id: turn_id,
                        },
                    },
                );
                true
            }) as Box<dyn FnOnce() -> bool + Send>
        });
        let gated = (gate.is_some() || before_write.is_some()).then(|| {
            let verdict = self
                .gated
                .register_before_write(rpc_id.clone(), gate, before_write);
            (rpc_id, verdict)
        });
        let mut response = Box::pin(prepared.block_task());
        let mut answered = None;
        if let Some((id, mut verdict)) = gated {
            tokio::select! {
                biased;
                sent = &mut verdict => match sent {
                    Ok(crate::send_gate::Sent::Written) => {}
                    Ok(crate::send_gate::Sent::Refused) => return Err(PromptNotSent::Refused),
                    Ok(crate::send_gate::Sent::Withdrawn) => return Err(PromptNotSent::Stopped),
                    Ok(crate::send_gate::Sent::WriteFailed) => {
                        return Err(PromptNotSent::Failed(
                            "the session/prompt write to the agent failed".into(),
                        ));
                    }
                    Err(_) => return Err(PromptNotSent::NotWritten),
                },
                // An answer means the prompt was written. A failure before the writer's
                // verdict (the connection closed, or the prompt was never published) counts as
                // written only when the writer already said so; otherwise the prompt is dropped
                // unwritten (the writer never writes a line whose caller stopped waiting).
                answer = &mut response => {
                    if answer.is_err() {
                        self.gated.forget(&id);
                        if let Some(not_sent) = failed_before_verdict(verdict.try_recv()) {
                            return Err(not_sent);
                        }
                    }
                    answered = Some(answer);
                }
            }
        }
        // Mark the steer sent BEFORE spawning the settlement task so a fast RPC response can
        // never settle and cancel the steer while `steer.sent` is still `false`.
        {
            let mut state = self.state();
            if let Some(turn) = state.turn.as_mut()
                && turn.turn_id == turn_id
            {
                turn.mark_steer_sent(prompt_seq);
            }
        }
        let shared = Arc::clone(self);
        let task_turn_id = turn_id.clone();
        let handle = tokio::spawn(async move {
            let answer = match answered {
                Some(answer) => answer,
                None => response.await,
            };
            let dropped = match &answer {
                Ok(response) => {
                    response.get("stopReason").and_then(Value::as_str) == Some("cancelled")
                }
                Err(error) => error.code == agent_client_protocol::ErrorCode::REQUEST_CANCELLED,
            };
            if shared.finish_withdrawal(&task_turn_id, prompt_seq, dropped) {
                return;
            }
            match answer {
                Ok(response) => {
                    let failure = match watch {
                        Some(check) => {
                            let seen = response.clone();
                            tokio::task::spawn_blocking(move || check.check(&seen))
                                .await
                                .ok()
                                .flatten()
                        }
                        None => None,
                    };
                    match failure {
                        // A failure the stop reason hid restarts the agent before the next turn.
                        Some(message) => {
                            let (reason, usage_limit) = shared.report_hidden_failure(message);
                            if shared.settle_with_options(
                                &task_turn_id,
                                prompt_seq,
                                Err(reason),
                                true,
                                usage_limit,
                            ) {
                                shared.terminate("restart after a failed prompt outcome".into());
                            }
                        }
                        None => {
                            if let Some(id) = &replay_id {
                                shared.flavor.prompt_answered(id);
                            }
                            let is_current = shared.state().turn.as_ref().is_some_and(|t| {
                                t.turn_id == task_turn_id && t.prompt_seq == prompt_seq
                            });
                            if is_current {
                                shared
                                    .capture_transcript_usage_before_settle(
                                        &task_turn_id,
                                        prompt_seq,
                                    )
                                    .await;
                            }
                            shared.settle(&task_turn_id, prompt_seq, Ok(response));
                        }
                    }
                }
                Err(error) => {
                    let prompt_error = PromptError {
                        code: error.code.into(),
                        message: error.message.clone(),
                        data: error.data.clone(),
                    };
                    let failure = shared.read_account_failure(&prompt_error);
                    if let Some(msg) = failure.sign_in_request() {
                        shared.auth_required(None, Some(msg));
                    }
                    shared.report_account_signal(&prompt_error, &failure);
                    // Where only the shared reading found it, the turn fails with the agent's words.
                    let formatted = failure
                        .sign_in
                        .or_else(|| {
                            let id = replay_id.as_deref()?;
                            shared.flavor.replayed_prompt_message(&prompt_error, id)
                        })
                        .or_else(|| {
                            shared
                                .flavor
                                .format_prompt_error_override(&prompt_error, &shared.extra_secrets)
                                .map(|m| {
                                    crate::stderr::sanitize_error_text(&m, &shared.extra_secrets)
                                })
                        })
                        .unwrap_or_else(|| {
                            format_prompt_rpc_error(
                                &error.message,
                                error.data.as_ref(),
                                &shared.extra_secrets,
                            )
                        });
                    // Compute UsageLimited payload; settle_with_options emits it atomically inside
                    // finalize_checked only when this prompt actually settles the turn as Failed
                    // (never when interrupted, superseded, or rolled back to a prior prompt).
                    let usage_limit = failure.usage_limit;
                    // v1 `restartRuntimeAfterPromptError` (adapter.ts:6982-6989).
                    let restart = shared.flavor.restart_after_prompt_error(&prompt_error);
                    let retire = shared
                        .flavor
                        .retire_session_after_prompt_error(&prompt_error);
                    if shared.settle_with_options(
                        &task_turn_id,
                        prompt_seq,
                        Err(formatted),
                        restart,
                        usage_limit,
                    ) {
                        if retire {
                            let session_id = shared.session_id();
                            if !session_id.is_empty() {
                                shared.flavor.retire_session(&session_id);
                            }
                            if let Some(id) = &replay_id {
                                shared.flavor.prompt_retired(&prompt_error, id);
                            }
                        }
                        if restart {
                            shared.terminate("restart after a prompt error".into());
                        }
                    }
                }
            }
        });
        let mut state = self.state();
        if let Some(turn) = state.turn.as_mut()
            && turn.turn_id == turn_id
            && turn.active_prompts.contains(&prompt_seq)
        {
            turn.prompt_aborts.push((prompt_seq, handle.abort_handle()));
        } else {
            handle.abort();
        }
        Ok(())
    }

    /// Reads a failed prompt for a refused sign-in or a used-up limit. The flavor's reading comes
    /// first. An agent whose flavor has none ([AcpFlavor::reads_account_failures]) is read by what ACP
    /// and HTTP define and by the error's words, but not where these repeat what a tool or an MCP
    /// server met. Quota words win over ACP's sign-in code, as in the account signal
    /// ([crate::usage_limit::prompt_account_signal]): servers also use it for errors of any kind.
    fn read_account_failure(&self, error: &PromptError) -> AccountFailure {
        const UNAUTHORIZED: i32 = 401;
        const TOO_MANY_REQUESTS: i32 = 429;
        const MAX_DATA_NODES: usize = 64;
        let mut read = AccountFailure {
            sign_in: self.flavor.is_prompt_auth_error(error),
            refused: false,
            usage_limit: self.flavor.prompt_usage_limit(error, &self.extra_secrets),
            quoted: false,
        };
        if read.is_sign_in() || read.usage_limit.is_some() || self.flavor.reads_account_failures() {
            return read;
        }
        if error.code == UNAUTHORIZED || self.states_refused_sign_in(&error.message) {
            read.refused = true;
            return read;
        }
        let mut texts = vec![error.message.clone()];
        if let Some(data) = &error.data {
            crate::usage_limit::collect_json_strings(data, 0, &mut { MAX_DATA_NODES }, &mut texts);
        }
        let quoted = quotes_a_tool(&texts.join("\n").to_ascii_lowercase());
        if error.code == TOO_MANY_REQUESTS || !quoted {
            let agent = match self.flavor.engine_driver() {
                goat2_contracts::EngineDriver::AcpRegistry { .. } => "ACP agent",
                _ => self.flavor.driver(),
            };
            read.usage_limit =
                crate::usage_limit::classify_prompt_usage_limit(agent, error, &self.extra_secrets);
        }
        read.refused = read.usage_limit.is_none()
            && error.code == i32::from(agent_client_protocol::ErrorCode::AUTH_REQUIRED);
        read.quoted = quoted && read.usage_limit.is_none() && !read.refused;
        read
    }

    /// Whether the message itself says that the sign-in was refused or has ended for good. The error's
    /// data does not count: it can hold the status of a request some tool made.
    fn states_refused_sign_in(&self, message: &str) -> bool {
        const INTERNAL_ERROR: i32 = -32603;
        if quotes_a_tool(&message.to_ascii_lowercase()) {
            return false;
        }
        // What follows the first sentence can name another condition, which the signal would put first.
        let first = message.split(['.', ',', '\n']).next().unwrap_or_default();
        [first, message].into_iter().any(|text| {
            let error = PromptError {
                code: INTERNAL_ERROR,
                message: text.to_owned(),
                data: None,
            };
            crate::usage_limit::prompt_account_signal(
                self.flavor.driver(),
                &error,
                true,
                None,
                goat2_engine_api::now_ms(),
            )
            .is_some_and(|signal| {
                signal.http_status == Some(401)
                    || signal.code == Some(goat2_engine_api::AccountErrorCode::CredentialsRevoked)
            })
        })
    }

    /// What a failed prompt tells the host about the account.
    fn report_account_signal(&self, error: &PromptError, failure: &AccountFailure) {
        if failure.quoted {
            return;
        }
        if let Some(signal) = crate::usage_limit::prompt_account_signal(
            self.flavor.driver(),
            error,
            failure.is_sign_in(),
            failure.usage_limit.as_ref(),
            goat2_engine_api::now_ms(),
        ) {
            emit(self, EngineEvent::AccountSignal { signal });
        }
    }

    /// A failure the stop reason hid ([AcpFlavor::watch_prompt_outcome]) says as much about the
    /// account as a `session/prompt` error: it asks for the sign-in and reports the account signal.
    /// Returns the turn's failure reason, and the usage limit for the settlement to report. Only its
    /// text is known here ([Self::read_account_failure]). The agent's own name stays out of
    /// what GOAT says: it is as untrusted as any other text of the agent, and the reason is cleaned
    /// as that of a prompt error is.
    fn report_hidden_failure(&self, message: String) -> (String, Option<(String, Option<String>)>) {
        const INTERNAL_ERROR: i32 = -32603;
        let error = PromptError {
            code: INTERNAL_ERROR,
            message,
            data: None,
        };
        let failure = self.read_account_failure(&error);
        if let Some(ask) = failure.sign_in_request() {
            self.auth_required(None, Some(ask));
        }
        self.report_account_signal(&error, &failure);
        let reason = failure
            .sign_in
            .unwrap_or_else(|| format_prompt_rpc_error(&error.message, None, &self.extra_secrets));
        (reason, failure.usage_limit)
    }

    pub(super) async fn apply_settings(&self, settings: &TurnSettings) -> Result<(), String> {
        let (mode_changed, interaction_changed, first_mode_write, model_changed) = {
            let state = self.state();
            (
                state.runtime_mode != Some(settings.runtime_mode.clone()),
                state.interaction_mode != Some(settings.interaction_mode.clone()),
                state.runtime_mode.is_none(),
                state.model_selection.as_ref() != Some(&settings.model_selection),
            )
        };
        if mode_changed || interaction_changed {
            let (modes, config_options, choices, current_mode, before_full_access, before_plan) = {
                let state = self.state();
                let (choices, current) = crate::registry::modes::mode_choices(
                    state.modes.as_ref(),
                    &state.config_options,
                );
                let before_fa = state
                    .full_access_write
                    .as_ref()
                    .filter(|(_, written)| current.as_deref() == Some(written.as_str()))
                    .map(|(before, _)| before.clone());
                let before_plan = state
                    .before_plan_write
                    .as_ref()
                    .filter(|(_, written)| current.as_deref() == Some(written.as_str()))
                    .map(|(before, _)| before.clone());
                (
                    state.modes.clone(),
                    state.config_options.clone(),
                    choices,
                    current,
                    before_fa,
                    before_plan,
                )
            };
            let context = ModeContext {
                modes: modes.as_ref(),
                config_options: &config_options,
                first_write: first_mode_write,
                before_full_access: before_full_access.as_deref(),
            };
            let plan_requested =
                settings.interaction_mode == goat2_contracts::ProviderInteractionMode::Plan;
            let desired_write = if plan_requested {
                match self.flavor.plan_session_mode(&choices) {
                    Some(plan_id) => crate::flavor::runtime_set_mode(&plan_id, &context),
                    None => ModeWrite::Unavailable(
                        "This ACP agent does not advertise a Plan session mode.".into(),
                    ),
                }
            } else {
                match self
                    .flavor
                    .mode_write(settings.runtime_mode.clone(), &context)
                {
                    ModeWrite::Keep => match before_plan.as_deref() {
                        Some(prior) => crate::registry::modes::restore_after_plan(
                            prior,
                            settings.runtime_mode.clone(),
                            &context,
                        ),
                        None => ModeWrite::Keep,
                    },
                    other => other,
                }
            };
            let written = match desired_write {
                ModeWrite::Keep => None,
                ModeWrite::Unavailable(message) => return Err(message),
                ModeWrite::SetMode(mode_id) => {
                    let request = SetSessionModeRequest::new(self.session_id(), mode_id.clone());
                    self.request(
                        "session/set_mode",
                        json_or_null(&request),
                        self.timeouts.request,
                    )
                    .await
                    .map_err(|e| format!("session/set_mode {mode_id}: {e}"))?;
                    if let Some(modes) = self.state().modes.as_mut() {
                        modes.current_mode_id = mode_id.clone();
                    }
                    Some(mode_id)
                }
                ModeWrite::Config(write) => {
                    self.write_config(&write).await?;
                    if let (Some(modes), Some(mode_id)) =
                        (self.state().modes.as_mut(), write.value.as_str())
                    {
                        modes.current_mode_id = mode_id.to_owned();
                    }
                    write.value.as_str().map(str::to_owned)
                }
            };
            self.policy.lock().expect("policy").runtime_mode = settings.runtime_mode.clone();
            let mut state = self.state();
            state.full_access_write = match (
                plan_requested,
                &settings.runtime_mode,
                current_mode.as_ref(),
                written.as_ref(),
            ) {
                (false, goat2_contracts::RuntimeMode::FullAccess, Some(before), Some(written))
                    if before != written =>
                {
                    Some((before.clone(), written.clone()))
                }
                _ => None,
            };
            state.before_plan_write = match (plan_requested, current_mode, written) {
                (true, Some(before), Some(written)) if before != written => Some((before, written)),
                (true, _, _) => state.before_plan_write.clone(),
                (false, _, _) => None,
            };
            state.runtime_mode = Some(settings.runtime_mode.clone());
            state.interaction_mode = Some(settings.interaction_mode.clone());
        }
        if model_changed {
            let setup = {
                let state = self.state();
                let mut setup = state.setup.clone();
                setup.config_options = state.config_options.clone();
                setup
            };
            let init = self.init.get().cloned().unwrap_or_default();
            let write = self
                .flavor
                .model_write_for(&settings.model_selection, &setup, &init);
            self.apply_model_write(write).await?;
            let mut state = self.state();
            // Another model has another window: the agent's last reported size no longer holds
            // until it reports again (the model table answers meanwhile).
            if state
                .model_selection
                .as_ref()
                .is_some_and(|m| m.model != settings.model_selection.model)
            {
                state.context_size = None;
            }
            state.model_selection = Some(settings.model_selection.clone());
        }
        Ok(())
    }

    /// Apply refreshed `configOptions` returned by `session/set_config_option` or
    /// `session/set_model`, keeping session state, model selection, and flavor observers in sync.
    fn apply_refreshed_config_options(&self, options: &[Value]) {
        {
            let mut state = self.state();
            state.config_options = options.to_vec();
            if let Some(current_model) = crate::wire::find_model_config_option(options)
                .and_then(|o| text_field(o, "currentValue"))
                && let Some(models) = state.setup.models.as_mut()
            {
                models.current_model_id = current_model;
            }
        }
        self.advertised.send_modify(|n| *n += 1);
        if self.probe || self.suppress_instance_notifications {
            self.flavor.config_options_updated(options);
        } else {
            self.flavor
                .config_options_updated_for_instance(&self.provider_instance_key, options);
        }
    }

    /// Run one [ModelWrite].
    pub(super) fn apply_model_write(&self, write: ModelWrite) -> BoxFuture<'_, Result<(), String>> {
        Box::pin(async move {
            match write {
                ModelWrite::Keep => {}
                ModelWrite::Unavailable { message } => return Err(message),
                ModelWrite::ConfigOption { config_id, value } => {
                    let request = json!({
                        "sessionId": self.session_id(),
                        "configId": config_id,
                        "value": value,
                    });
                    let response = self
                        .request("session/set_config_option", request, self.timeouts.request)
                        .await
                        .map_err(|e| {
                            format!("session/set_config_option {config_id}={value}: {e}")
                        })?;
                    if let Some(options) = response.get("configOptions").and_then(Value::as_array) {
                        self.apply_refreshed_config_options(options);
                    }
                }
                ModelWrite::SetModel { model_id, meta } => {
                    let mut params = json!({"sessionId": self.session_id(), "modelId": model_id});
                    if let Some(meta) = meta {
                        params["_meta"] = Value::Object(meta);
                    }
                    let response = self
                        .request("session/set_model", params, self.timeouts.request)
                        .await
                        .map_err(|e| format!("session/set_model {model_id}: {e}"))?;
                    if let Some(models) = self.state().setup.models.as_mut() {
                        models.current_model_id = model_id;
                    }
                    if let Some(options) = response.get("configOptions").and_then(Value::as_array) {
                        self.apply_refreshed_config_options(options);
                    }
                }
                ModelWrite::ConfigOptions(writes) => {
                    for write in &writes {
                        // The runtime mode is written before the model, and an earlier write can
                        // bring a mode option the flavor did not see when it chose these writes.
                        if write.optional && self.is_mode_option(&write.config_id) {
                            continue;
                        }
                        self.write_config(write).await?;
                    }
                }
                ModelWrite::Sequence(writes) => {
                    for write in writes {
                        self.apply_model_write(write).await?;
                    }
                }
                ModelWrite::OrElse(first, second) => {
                    if self.apply_model_write(*first).await.is_err() {
                        self.apply_model_write(*second).await?;
                    }
                }
                ModelWrite::OptionalConfigByCategory { category, value } => {
                    let option = self
                        .state()
                        .config_options
                        .iter()
                        .find(|o| {
                            str_field(o, "type") == Some("select")
                                && (str_field(o, "category") == Some(category.as_str())
                                    || (category == "thought_level"
                                        && crate::probe::models::is_thought_level_option(o)))
                        })
                        .cloned();
                    let Some(option) = option else {
                        return Ok(());
                    };
                    let offered = select_values(&option).iter().any(|(v, _)| *v == value);
                    if !offered || str_field(&option, "currentValue") == Some(value.as_str()) {
                        return Ok(());
                    }
                    let Some(config_id) = config_option_id(&option).map(str::to_owned) else {
                        return Ok(());
                    };
                    // A rejected effort is skipped and the agent's default applies.
                    let _ = self
                        .apply_model_write(ModelWrite::ConfigOption { config_id, value })
                        .await;
                }
            }
            Ok(())
        })
    }

    /// Whether the session offers this option as its mode, which only the runtime mode decides.
    fn is_mode_option(&self, id: &str) -> bool {
        self.state().config_options.iter().any(|option| {
            crate::wire::config_option_id(option) == Some(id)
                && str_field(option, "category") == Some("mode")
        })
    }

    /// v1 runtime `setConfigOption` (AcpSessionRuntime.ts:1023-1075, 1363-1420) and the
    /// `configureSession` option loop's skips (adapter.ts:6076-6113).
    pub(super) async fn write_config(&self, write: &ConfigWrite) -> Result<(), String> {
        let shown = match &write.value {
            Value::String(s) => s.clone(),
            other => other.to_string(),
        };
        let options = self.state().config_options.clone();
        let option = options
            .iter()
            .find(|o| crate::wire::config_option_id(o) == Some(write.config_id.as_str()));
        match option {
            None if write.optional => return Ok(()),
            None => {}
            Some(option) => {
                let kind = option.get("type").and_then(Value::as_str);
                if kind == Some("boolean") && !write.value.is_boolean() {
                    if write.optional {
                        return Ok(());
                    }
                    return Err(format!(
                        "Invalid value \"{shown}\" for session config option \"{}\": expected boolean",
                        write.config_id
                    ));
                }
                if kind != Some("boolean") {
                    let Some(value) = write.value.as_str() else {
                        if write.optional {
                            return Ok(());
                        }
                        return Err(format!(
                            "Invalid value {shown} for session config option \"{}\": expected string",
                            write.config_id
                        ));
                    };
                    let allowed: Vec<String> = crate::wire::select_values(option)
                        .into_iter()
                        .map(|(value, _)| value)
                        .collect();
                    if kind == Some("select") && !allowed.iter().any(|a| a == value) {
                        if write.optional {
                            return Ok(());
                        }
                        if !write.allow_unlisted {
                            return Err(format!(
                                "Invalid value \"{value}\" for session config option \"{}\": expected one of {}",
                                write.config_id,
                                allowed.join(", ")
                            ));
                        }
                    }
                }
                if !write.resend_current && option.get("currentValue") == Some(&write.value) {
                    return Ok(());
                }
            }
        }
        let mut request = json!({
            "sessionId": self.session_id(),
            "configId": write.config_id,
            "value": write.value,
        });
        if write.value.is_boolean() {
            request["type"] = json!("boolean");
        }
        match self
            .request("session/set_config_option", request, self.timeouts.request)
            .await
        {
            Ok(response) => {
                if let Some(options) = response.get("configOptions").and_then(Value::as_array) {
                    self.apply_refreshed_config_options(options);
                }
                Ok(())
            }
            Err(error)
                if write.optional
                    && error.code == agent_client_protocol::ErrorCode::INVALID_PARAMS =>
            {
                Ok(())
            }
            Err(error) => Err(format!(
                "session/set_config_option {}={shown}: {error}",
                write.config_id
            )),
        }
    }
}

/// Format an ACP JSON-RPC prompt error preserving structured `error.data` details while scrubbing
/// both explicit session/instance secrets and arbitrary provider credentials.
pub(super) fn format_prompt_rpc_error(
    message: &str,
    data: Option<&Value>,
    extra_secrets: &[String],
) -> String {
    let raw = crate::sign_in::error_text(message, data);
    crate::stderr::sanitize_error_text(&raw, extra_secrets)
}
