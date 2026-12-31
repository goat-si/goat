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
            (SecretRequestKind::Login, SecretRequestAnswer::Reference { .. }) => {
                answer.picks_saved_item()
            }
            (SecretRequestKind::Login, a) => matches!(a, SecretRequestAnswer::SaveLogin { .. }),
            (SecretRequestKind::Card, a) => matches!(
                a,
                SecretRequestAnswer::SaveCard { .. } | SecretRequestAnswer::UseSavedCard { .. }
            ),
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
        // A picked item answers like the same text typed by the person, so every rule below holds for both.
        let mut picked_setup = None;
        if answer.picks_saved_item() {
            if !entry.asker_active {
                return Err(Reason::AgentStopped.into());
            }
            let (id, cvc) = match &answer {
                SecretRequestAnswer::UseSavedCard { vault_item_id, cvc } => {
                    (vault_item_id.clone(), Some(Zeroizing::new(cvc.clone())))
                }
                SecretRequestAnswer::Reference { reference } => (reference.reference.clone(), None),
                _ => return Err(Reason::AnswerMismatch.into()),
            };
            let items = self.saved_items.as_ref();
            let items = items.ok_or(Reason::ReferenceUnreadable)?;
            let site = item.site_origin.as_deref();
            let picked = items.picked(&thread_id, &id, &item.kind, cvc, site);
            let (typed, setup) = picked.await.map_err(|()| Reason::ReferenceUnreadable)?;
            if matches!(&typed, SecretRequestAnswer::Save { secret } if secret.is_empty()) {
                return Err(Reason::ReferenceUnreadable.into());
            }
            (answer, picked_setup) = (typed, setup);
        }
        // Wiped on every way out, like the answer itself.
        let card = match &answer {
            SecretRequestAnswer::SaveCard {
                number,
                expiry_month,
                expiry_year,
                cvc,
                name,
            } => Some(
                normalize_card_details(CardDetails {
                    number: number.clone(),
                    expiry_month: expiry_month.clone(),
                    expiry_year: expiry_year.clone(),
                    cvc: cvc.clone(),
                    name: name.clone(),
                })
                .map(|card| {
                    let item = CardItem {
                        number: card.number,
                        expiry_month: card.expiry_month,
                        expiry_year: card.expiry_year,
                        name: card.name,
                    };
                    (item, Zeroizing::new(card.cvc))
                }),
            ),
            _ => None,
        };
        let code_setup = match &answer {
            SecretRequestAnswer::SaveLogin {
                authenticator_setup_key: Some(key),
                ..
            } => Some(parse_setup_key(key).ok_or(Reason::InvalidAuthenticatorSetupKey)?),
            _ => picked_setup,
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
                let reader = self.reader.as_deref().ok_or(Reason::ReferenceUnreadable)?;
                let value = self.admission.read(reader, reference).await;
                let value = value.map_err(|()| Reason::ReferenceUnreadable)?;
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
        let runs_before = self.ended_runs().get(&thread_id).copied();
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
        // Until this answer is recorded and confirmed, a stored value is removed on every way out,
        // including this future being dropped mid-await (final review 6): nothing is left behind
        // for a later decline or retry to find.
        let mut unconfirmed = UnconfirmedValue {
            service: self,
            name: &name,
            armed: false,
        };
        if declined {
            // An earlier answer cancelled between storing and recording may have left a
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
            if earlier.unread || !earlier.found.iter().all(gone) {
                return Err(Reason::StoreFailed.into());
            }
        }
        // Created before recording, so the request never shows saved before storage. Under the
        // answer lock with the request still pending, a value already there is one an earlier
        // answer left without a record (a removal that failed): it goes, and this
        // answer's value gets a ref of its own (final review 6; v1 kept the old one, :244-245).
        if !declined {
            // Before the value leaves its wiped place.
            let scope = if from_other_vault {
                self.ledger.other_vault_scope(&thread_id).await
            } else {
                self.ledger.scope(&thread_id).await
            };
            let scope = scope.map_err(|_| Reason::LoadFailed)?;
            let mut security_code = None;
            let value = match &mut answer {
                SecretRequestAnswer::Reference { .. } => reference_value
                    .ok_or(Reason::ReferenceUnreadable)?
                    .into_inner(),
                SecretRequestAnswer::Save { secret } => std::mem::take(secret),
                SecretRequestAnswer::SaveLogin {
                    username, password, ..
                } => json_text(&LoginItem {
                    username: std::mem::take(username),
                    password: std::mem::take(password),
                })?,
                SecretRequestAnswer::SaveCard { .. } => {
                    let (card, mut code) = card.ok_or(Reason::InvalidCard)?;
                    security_code = Some(std::mem::take(&mut *code));
                    json_text(&card)?
                }
                // Replaced above.
                SecretRequestAnswer::UseSavedCard { .. } => {
                    return Err(Reason::AnswerMismatch.into());
                }
                SecretRequestAnswer::Decline => unreachable!("declined above"),
            };
            let is_login = matches!(item.kind, SecretRequestKind::Login);
            let is_card = matches!(item.kind, SecretRequestKind::Card);
            let is_code = matches!(item.kind, SecretRequestKind::Code);
            let stored = StoredSecret {
                scope,
                value,
                saved_at: (self.now)(),
                origin: item.site_origin.clone(),
                login_thread_id: is_login.then(|| thread_id.as_str().to_owned()),
                card_thread_id: is_card.then(|| thread_id.as_str().to_owned()),
                security_code,
                login_in_flight: None,
                login_consumed: None,
                is_code: is_code.then_some(true),
                code_setup,
                code_fills: None,
                code_expires_at: None,
                password_expires_at: None,
                unconfirmed: Some(true),
                request_key: request_key.clone(),
            };
            let encoded = to_wiped_json(&stored).map_err(|_| Reason::StoreFailed)?;
            let life = stored.life_left(stored.saved_at);
            let stored = {
                let _guard = self.lock();
                // The run this answer was for ended, and with it every value another machine sent for it.
                if from_other_vault && self.ended_runs().get(&thread_id).copied() != runs_before {
                    return Err(Reason::AgentStopped.into());
                }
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
                self.store.create_held(&name, &encoded, &thread_id, life)
            };
            if is_card {
                self.wipe_security_code_later(&name);
            }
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
        // Confirmed: the value becomes usable. Under the lock, and only if this answer's envelope is still there: no
        // other answer has its name.
        let confirmed_code = {
            let _guard = self.lock();
            match self.stored(&name) {
                Ok(Some(mut confirmed)) if confirmed.unconfirmed == Some(true) => {
                    confirmed.unconfirmed = None;
                    self.write_ref(&name, &confirmed)?;
                    if confirmed.is_code == Some(true) && !from_other_vault {
                        let left = confirmed.life_left((self.now)());
                        confirmed
                            .origin
                            .clone()
                            .map(|origin| (origin, SecretValue::new(confirmed.value.clone()), left))
                    } else {
                        None
                    }
                }
                _ => return Err(Reason::StoreFailed.into()),
            }
        };
        if let Some((origin, code_value, ttl)) = confirmed_code
            && let Ok(handle) = (self.otp_handles).issue(&thread_id, &origin, code_value, ttl)
        {
            let ids = (thread_id.to_string(), item.request_id.to_string());
            let mut handles = (self.request_otp_handles.lock()).unwrap_or_else(|p| p.into_inner());
            handles.insert(ids, handle);
        }
        unconfirmed.armed = false;
        Ok(())
    }
}

pub(super) fn json_text(item: &impl Serialize) -> Result<String, SecretRequestError> {
    let mut json = to_wiped_json(item).map_err(|_| Reason::StoreFailed)?;
    String::from_utf8(std::mem::take(&mut *json)).map_err(|_| Reason::StoreFailed.into())
}
