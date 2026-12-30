//! [SecretRequests::answer]'s body: storing a person's answer behind a one-use ref.

use super::*;

impl SecretRequests {
    pub(super) async fn answer_inner(
        &self,
        input: SecretRequestAnswerInput,
        from_other_vault: bool,
    ) -> Result<(), SecretRequestError> {
        let SecretRequestAnswerInput {
            thread_id,
            request_id,
            mut answer,
        } = input;
        let entry = self
            .ledger
            .load(&thread_id, &request_id)
            .await
            .map_err(|_| Reason::LoadFailed)?
            .ok_or(Reason::NotFound)?;
        let item = entry.request;
        if item.status != SecretRequestStatus::Pending {
            return Err(Reason::AlreadyAnswered.into());
        }
        let matches = match (&item.kind, &answer) {
            (_, SecretRequestAnswer::Decline) => true,
            (SecretRequestKind::Login, a) => matches!(a, SecretRequestAnswer::SaveLogin { .. }),
            (SecretRequestKind::Card, a) => matches!(a, SecretRequestAnswer::SaveCard { .. }),
            // A saved item holds no codes.
            (SecretRequestKind::Code, a) if a.picks_saved_item() => false,
            (SecretRequestKind::Code | SecretRequestKind::Secret, a) => matches!(
                a,
                SecretRequestAnswer::Save { .. } | SecretRequestAnswer::Reference { .. }
            ),
            // A kind from a newer build: nothing but a decline is understood.
            (SecretRequestKind::Unknown(_), _) => false,
        };
        if !matches {
            return Err(Reason::AnswerMismatch.into());
        }
        let card = match &answer {
            SecretRequestAnswer::SaveCard {
                number,
                expiry_month,
                expiry_year,
                cvc,
                name,
            } => Some(normalize_card_details(CardDetails {
                number: number.clone(),
                expiry_month: expiry_month.clone(),
                expiry_year: expiry_year.clone(),
                cvc: cvc.clone(),
                name: name.clone(),
            })),
            _ => None,
        };
        let code_setup = match &answer {
            SecretRequestAnswer::SaveLogin {
                authenticator_setup_key: Some(key),
                ..
            } => Some(parse_setup_key(key).ok_or(Reason::InvalidAuthenticatorSetupKey)?),
            _ => None,
        };
        if code_setup.is_some() && item.site_origin.is_none() {
            return Err(Reason::OriginRequired.into());
        }
        let card = match card {
            Some(None) => return Err(Reason::InvalidCard.into()),
            Some(Some(card)) => Some(card),
            None => None,
        };
        if card.is_some() && item.site_origin.is_none() {
            return Err(Reason::OriginRequired.into());
        }
        match &answer {
            SecretRequestAnswer::SaveLogin { password, .. }
                if utf16_len(password) < SIGN_IN_SECRET_MIN_LENGTH =>
            {
                return Err(Reason::TooShortForSignIn.into());
            }
            SecretRequestAnswer::Save { secret }
                if item.site_origin.is_some() && utf16_len(secret) < SIGN_IN_SECRET_MIN_LENGTH =>
            {
                return Err(Reason::TooShortForSignIn.into());
            }
            _ => {}
        }
        if !entry.asker_active {
            return Err(Reason::AgentStopped.into());
        }
        let reference_value = match &answer {
            SecretRequestAnswer::Reference { reference } => {
                let value = if answer.picks_saved_item() {
                    let items = self.saved_items.as_ref();
                    let items = items.ok_or(Reason::ReferenceUnreadable)?;
                    let site = item.site_origin.as_deref();
                    items.picked(&thread_id, &reference.reference, site).await
                } else {
                    let reader = self.reader.as_deref().ok_or(Reason::ReferenceUnreadable)?;
                    self.admission.read(reader, reference).await
                }
                .map_err(|()| Reason::ReferenceUnreadable)?;
                if value.expose().trim_matches(is_js_space).is_empty() {
                    return Err(Reason::ReferenceUnreadable.into());
                }
                if item.site_origin.is_some()
                    && utf16_len(value.expose()) < SIGN_IN_SECRET_MIN_LENGTH
                {
                    return Err(Reason::TooShortForSignIn.into());
                }
                Some(value)
            }
            _ => None,
        };
        let request_key = self.request_key(&thread_id, &item.request_id);
        // This answer's own ref, whatever an earlier answer had.
        let name = SecretRef::random()
            .store_name()
            .ok_or(Reason::StoreFailed)?;
        // A value of another machine's Vault goes into a page and nowhere else.
        if from_other_vault && (item.delivery.is_some() || item.site_origin.is_none()) {
            return Err(Reason::AnswerMismatch.into());
        }
        // One answer per request at a time from here to the recording and its cleanup (final
        // review 5), with the status checked again under the lock: a second answer then sees the
        // first one's status, so it can neither recreate a value already handed out nor delete a
        // value another answer recorded. Provider reads above stay concurrent (v1 admission).
        let slot = AnswerSlot::take(request_key.clone());
        let _answering = slot.lock.lock().await;
        let current = self
            .ledger
            .load(&thread_id, &item.request_id)
            .await
            .map_err(|_| Reason::LoadFailed)?
            .ok_or(Reason::NotFound)?;
        if current.request.status != SecretRequestStatus::Pending {
            return Err(Reason::AlreadyAnswered.into());
        }
        if !current.asker_active {
            return Err(Reason::AgentStopped.into());
        }
        let declined = matches!(answer, SecretRequestAnswer::Decline);
        // Before the guard below, so that a failed value goes first and its hold after it.
        let mut hold =
            from_other_vault.then(|| super::held::Answering::new(&self.held, &name, &thread_id));
        // Until this answer is recorded and confirmed, a stored value is removed on every way out,
        // including this future being dropped mid-await (final review 6): nothing is left behind
        // for a later decline or retry to find.
        let mut unconfirmed = UnconfirmedValue {
            service: self,
            name: &name,
            armed: false,
        };
        if declined {
            // An earlier answer cancelled or crashed between storing and recording may have left a
            // value; a decline removes it, and is not recorded while it cannot (final review 7), so
            // the request stays open for another answer.
            let _guard = self.lock();
            // Only a leftover no answer confirmed goes; a confirmed value belongs to a recorded
            // answer (round 8 P2).
            let earlier = self.answers_to(&request_key);
            if earlier.confirmed().is_some() {
                return Err(Reason::AlreadyAnswered.into());
            }
            let gone = |answer: &refs::StoredAnswer| self.remove_logged(&answer.name);
            // Another value that cannot be read may be a leftover too, but an unconfirmed one is never used.
            if earlier.own_unread || !earlier.found.iter().all(gone) {
                return Err(Reason::StoreFailed.into());
            }
        }
        let mut encoded_written = Vec::new();
        // Created before recording, so the request never shows saved before storage. Under the
        // answer lock with the request still pending, a value already there is one an earlier
        // answer left without a record (a crash, or a removal that failed): it goes, and this
        // answer's value gets a ref of its own (final review 6; v1 kept the old one, :244-245).
        if !declined {
            let value = match &mut answer {
                SecretRequestAnswer::Reference { .. } => reference_value
                    .ok_or(Reason::ReferenceUnreadable)?
                    .into_inner(),
                SecretRequestAnswer::Save { secret } => std::mem::take(secret),
                SecretRequestAnswer::SaveLogin {
                    username, password, ..
                } => serde_json::to_string(&LoginItem {
                    username: std::mem::take(username),
                    password: std::mem::take(password),
                })
                .map_err(|_| Reason::StoreFailed)?,
                SecretRequestAnswer::SaveCard { .. } => {
                    let card = card.ok_or(Reason::InvalidCard)?;
                    serde_json::to_string(&CardItem {
                        number: card.number,
                        expiry_month: card.expiry_month,
                        expiry_year: card.expiry_year,
                        cvc: card.cvc,
                        name: card.name,
                    })
                    .map_err(|_| Reason::StoreFailed)?
                }
                // No request kind accepts it above, because this host stores no cards in its Vault yet.
                SecretRequestAnswer::UseSavedCard { .. } => {
                    return Err(Reason::AnswerMismatch.into());
                }
                SecretRequestAnswer::Decline => unreachable!("declined above"),
            };
            let is_login = matches!(item.kind, SecretRequestKind::Login);
            let is_card = matches!(item.kind, SecretRequestKind::Card);
            let is_code = matches!(item.kind, SecretRequestKind::Code);
            let scope = self.scope_of(Some(&name), &thread_id).await?;
            let stored = StoredSecret {
                scope,
                value,
                saved_at: (self.now)(),
                origin: item.site_origin.clone(),
                login_thread_id: is_login.then(|| thread_id.as_str().to_owned()),
                card_thread_id: is_card.then(|| thread_id.as_str().to_owned()),
                login_in_flight: None,
                login_consumed: None,
                is_code: is_code.then_some(true),
                code_setup,
                code_fills: None,
                code_expires_at: None,
                password_expires_at: None,
                unconfirmed: Some(true),
                request_key: Some(request_key.clone()),
            };
            let encoded = serde_json::to_vec(&stored).map_err(|_| Reason::StoreFailed)?;
            encoded_written.clone_from(&encoded);
            let stored = {
                let _guard = self.lock();
                let earlier = self.answers_to(&request_key);
                // Only a leftover no answer confirmed is replaced; a confirmed value belongs
                // to a recorded answer.
                if earlier.confirmed().is_some() {
                    return Err(Reason::AlreadyAnswered.into());
                }
                // A leftover that cannot be deleted is emptied. The sweep takes what is left of it.
                let wiped = earlier.found.iter().all(|leftover| {
                    self.remove_logged(&leftover.name)
                        || self.store.set(&leftover.name, b"").is_ok()
                });
                if !wiped {
                    return Err(Reason::StoreFailed.into());
                }
                unconfirmed.armed = true;
                self.store.create(&name, &encoded)
            };
            if let Err(error) = stored {
                tracing::warn!(
                    target: "goat2_host_secrets::requests",
                    error_tag = error.kind(),
                    "Could not store a secret answer"
                );
                return Err(Reason::StoreFailed.into());
            }
        }
        let status = if declined {
            SecretRequestStatus::Declined
        } else {
            SecretRequestStatus::Saved
        };
        let record = SecretRequest {
            status: status.clone(),
            ..item.clone()
        };
        if self.ledger.record(&thread_id, &record).await.is_err() {
            // Failed saves are cleared (the guard) so the pending card can be answered again
            // (:302-307).
            return Err(Reason::RecordFailed.into());
        }
        if declined {
            return Ok(());
        }
        // The wait may have closed the card, or the asker stopped while this answer was being
        // recorded; delete unrecorded answers because no one receives their refs (:310-323). A
        // request that is gone counts as not recorded (final review 6).
        let recorded = self
            .ledger
            .load(&thread_id, &item.request_id)
            .await
            .map_err(|_| Reason::RecordFailed)?
            .ok_or(Reason::RecordFailed)?;
        if recorded.request.status != SecretRequestStatus::Saved || !recorded.asker_active {
            return Err(Reason::AgentStopped.into());
        }
        // Confirmed: the value becomes usable. Under the lock, and only if it is still the
        // envelope this answer wrote.
        let confirmed_code = {
            let _guard = self.lock();
            match self.store.get(&name) {
                Ok(Some(bytes)) if bytes == encoded_written => {
                    let mut confirmed: StoredSecret =
                        serde_json::from_slice(&bytes).map_err(|_| Reason::StoreFailed)?;
                    confirmed.unconfirmed = None;
                    self.write_ref(&name, &confirmed)?;
                    if confirmed.is_code == Some(true) {
                        confirmed
                            .origin
                            .clone()
                            .map(|origin| (origin, SecretValue::new(confirmed.value.clone())))
                    } else {
                        None
                    }
                }
                _ => return Err(Reason::StoreFailed.into()),
            }
        };
        if let Some((origin, code_value)) = confirmed_code {
            let ttl = std::time::Duration::from_millis(CODE_AFTER_LOGIN_MS.max(1) as u64);
            if let Ok(handle) = self.otp_handles.issue(&thread_id, &origin, code_value, ttl) {
                self.request_otp_handles
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .insert(
                        (
                            thread_id.as_str().to_owned(),
                            item.request_id.as_str().to_owned(),
                        ),
                        handle,
                    );
            }
        }
        unconfirmed.armed = false;
        if let Some(hold) = &mut hold {
            hold.stored = true;
        }
        Ok(())
    }
}
