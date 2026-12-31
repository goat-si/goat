//! Using a stored ref: consume, fill callbacks, file delivery and the expiry sweep.

use super::answer::json_text;
use super::*;

impl SecretRequests {
    /// v1 `consume` (:347-355): a plain ref's value, once, in its scope.
    pub fn consume(
        &self,
        secret_ref: &SecretRef,
        scope: &str,
    ) -> Result<SecretValue, SecretRequestError> {
        let _span =
            tracing::info_span!(target: "goat2_host_secrets::requests", "SecretRequests.consume")
                .entered();
        let _guard = self.lock();
        self.consume_ref(secret_ref, scope, None)
    }

    /// v1 `consumeForOrigin` (:415-432): a sign-in ref's value, used only when the destination's
    /// origin is the one the card showed.
    pub async fn consume_for_origin(
        &self,
        secret_ref: &SecretRef,
        thread_id: &ThreadId,
        origin: &str,
    ) -> Result<SecretValue, SecretRequestError> {
        let scope = self
            .fill_scope_of(secret_ref.store_name().as_deref(), thread_id)
            .await?;
        let _span = tracing::info_span!(
            target: "goat2_host_secrets::requests",
            "SecretRequests.consumeForOrigin"
        )
        .entered();
        let _guard = self.lock();
        self.consume_ref(secret_ref, &scope, Some(origin))
    }

    /// A plain ref's value for a device fill (a phone's secure field), once, in the thread's scope.
    /// Website-bound, login and card refs are refused: they belong to a site's sign-in, never to an
    /// app on a device. `validate` runs under the lock before removal; if it fails, the ref stays.
    pub async fn consume_for_device_if<T, E>(
        &self,
        secret_ref: &SecretRef,
        thread_id: &ThreadId,
        validate: impl FnOnce(&str) -> Result<T, E>,
    ) -> Result<T, UseError<E>> {
        let scope = self
            .fill_scope_of(secret_ref.store_name().as_deref(), thread_id)
            .await?;
        let _span = tracing::info_span!(
            target: "goat2_host_secrets::requests",
            "SecretRequests.consumeForDeviceIf"
        )
        .entered();
        let _guard = self.lock();
        let stored = self.read_ref(secret_ref, &scope, false)?;
        if stored.card_thread_id.is_some() {
            return Err(SecretRequestError::new(Reason::CardRef).into());
        }
        if stored.login_thread_id.is_some() {
            return Err(SecretRequestError::new(Reason::LoginRef).into());
        }
        if stored.origin.is_some() {
            return Err(SecretRequestError::new(Reason::OriginBound).into());
        }
        let validated = validate(&stored.value).map_err(UseError::Fill)?;
        let name = secret_ref
            .store_name()
            .ok_or_else(|| SecretRequestError::new(Reason::InvalidRef))?;
        self.remove_used(&name)?;
        Ok(validated)
    }

    /// Consume a thread-scoped secret ref for provider authentication (`provider.auth_respond`).
    ///
    /// Always refuses website-bound, login, and card refs. When `require_code_kind` is `true`
    /// (remote OAuth callback/code relay over Pen 2), also refuses generic `Secret` refs so an
    /// API key cannot be relabeled as an OAuth callback. `validate` runs under the lock before
    /// removal; if validation fails, the ref stays untouched.
    pub async fn consume_provider_auth_secret_if<T, E>(
        &self,
        secret_ref: &SecretRef,
        thread_id: &ThreadId,
        require_code_kind: bool,
        validate: impl FnOnce(&str) -> Result<T, E>,
    ) -> Result<T, UseError<E>> {
        let scope = self
            .scope_of(secret_ref.store_name().as_deref(), thread_id)
            .await?;
        let _span = tracing::info_span!(
            target: "goat2_host_secrets::requests",
            "SecretRequests.consumeProviderAuthSecretIf"
        )
        .entered();
        let _guard = self.lock();
        let stored = self.read_ref(secret_ref, &scope, false)?;
        if stored.card_thread_id.is_some() {
            return Err(SecretRequestError::new(Reason::CardRef).into());
        }
        if stored.login_thread_id.is_some() {
            return Err(SecretRequestError::new(Reason::LoginRef).into());
        }
        if stored.origin.is_some() {
            return Err(SecretRequestError::new(Reason::OriginBound).into());
        }
        if require_code_kind && stored.is_code != Some(true) {
            return Err(SecretRequestError::new(Reason::AnswerMismatch).into());
        }
        let validated = validate(&stored.value).map_err(UseError::Fill)?;
        let name = secret_ref
            .store_name()
            .ok_or_else(|| SecretRequestError::new(Reason::InvalidRef))?;
        self.remove_used(&name)?;
        Ok(validated)
    }

    /// v1 `readRef` (:357-385): a live ref's envelope, left in the store. Call under the lock.
    fn read_ref(
        &self,
        secret_ref: &SecretRef,
        scope: &str,
        for_code: bool,
    ) -> Result<StoredSecret, SecretRequestError> {
        let name = secret_ref.store_name().ok_or(Reason::InvalidRef)?;
        let mut stored = self
            .stored(&name)
            .map_err(|_| Reason::ReadFailed)?
            .filter(|stored| stored.scope == scope && stored.unconfirmed.is_none())
            .ok_or(Reason::RefUnavailable)?;
        if !for_code && stored.login_consumed == Some(true) {
            return Err(Reason::RefUnavailable.into());
        }
        // A ref a fill holds right now is not handed out again: the fill either spends it or,
        // when nothing was delivered, puts it back.
        if !for_code && stored.login_in_flight == Some(true) {
            return Err(Reason::RefUnavailable.into());
        }
        let now = (self.now)();
        stored.drop_old_security_code(now);
        let expired =
            now > stored.ends_at() || stored.password_expires_at.is_some_and(|until| now >= until);
        if !for_code && expired {
            self.remove_logged(&name);
            return Err(Reason::RefExpired.into());
        }
        Ok(stored)
    }

    /// v1 `consumeRef` (:387-413). Call under the lock.
    fn consume_ref(
        &self,
        secret_ref: &SecretRef,
        scope: &str,
        origin: Option<&str>,
    ) -> Result<SecretValue, SecretRequestError> {
        let mut stored = self.read_ref(secret_ref, scope, false)?;
        if stored.card_thread_id.is_some() {
            return Err(Reason::CardRef.into());
        }
        if stored.login_thread_id.is_some() {
            return Err(Reason::LoginRef.into());
        }
        // Checked before removal, so a wrong destination leaves the ref usable on its own site.
        match (origin, stored.origin.as_deref()) {
            (None, Some(_)) => return Err(Reason::OriginBound.into()),
            (Some(_), None) => return Err(Reason::OriginRequired.into()),
            (Some(wanted), Some(saved)) if wanted != saved => {
                return Err(Reason::OriginMismatch.into());
            }
            _ => {}
        }
        // One use: if the stored copy cannot be deleted, the value is not handed out.
        let name = secret_ref.store_name().ok_or(Reason::InvalidRef)?;
        self.remove_used(&name)?;
        Ok(SecretValue::new(std::mem::take(&mut stored.value)))
    }

    pub(super) fn write_ref(
        &self,
        name: &str,
        stored: &StoredSecret,
    ) -> Result<(), SecretRequestError> {
        let encoded = to_wiped_json(stored).map_err(|_| Reason::StoreFailed)?;
        self.store.set(name, &encoded).map_err(|error| {
            tracing::warn!(
                target: "goat2_host_secrets::requests",
                error_tag = error.kind(),
                "Could not update a secret ref"
            );
            Reason::StoreFailed.into()
        })
    }

    /// v1 `useLogin` (:530-533): hands the login item to `fill`, and spends it by what the fill
    /// delivered.
    pub async fn use_login<F, Fut, E>(
        &self,
        target: FillTarget<'_>,
        fill: F,
    ) -> Result<LoginDelivery, UseError<E>>
    where
        F: FnOnce(LoginItem) -> Fut,
        Fut: Future<Output = Result<LoginDelivery, E>>,
    {
        self.use_reserved(
            target,
            Reserved::Login,
            |stored| serde_json::from_str::<LoginItem>(&stored.value).ok(),
            fill,
        )
        .await
    }

    /// A plain sign-in ref's value for a fill on its own origin, reserved like a login item: a
    /// fill that delivered nothing (refused before typing) puts the ref back so it still works on
    /// its site; any other outcome, or a failed or dropped fill, spends it. GOAT 1's
    /// `consumeForOrigin` (:415-432) spent the ref before the fill, so a refusal lost it.
    pub async fn use_secret<F, Fut, E>(
        &self,
        target: FillTarget<'_>,
        fill: F,
    ) -> Result<LoginDelivery, UseError<E>>
    where
        F: FnOnce(SecretValue) -> Fut,
        Fut: Future<Output = Result<LoginDelivery, E>>,
    {
        self.use_reserved(
            target,
            Reserved::Secret,
            |stored| Some(SecretValue::new(stored.value.clone())),
            fill,
        )
        .await
    }

    /// A plain ref's value for a device fill (a phone's secure field), reserved like
    /// [Self::use_secret]: website-bound, login and card refs are refused and kept; a fill that
    /// delivered nothing (refused before typing) puts the ref back; any other outcome, or a failed
    /// or dropped fill, spends it.
    pub async fn use_device_secret<F, Fut, E>(
        &self,
        secret_ref: &SecretRef,
        thread_id: &ThreadId,
        fill: F,
    ) -> Result<LoginDelivery, UseError<E>>
    where
        F: FnOnce(SecretValue) -> Fut,
        Fut: Future<Output = Result<LoginDelivery, E>>,
    {
        self.use_reserved(
            FillTarget {
                secret_ref,
                thread_id,
                origin: "",
            },
            Reserved::Device,
            |stored| Some(SecretValue::new(stored.value.clone())),
            fill,
        )
        .await
    }

    /// A plain ref's value for a native desktop or mobile app fill, reserved atomically like
    /// [Self::use_secret]. Accepts unbound refs or `app:<bundleId>` refs matching `app_id`;
    /// refuses website-bound (`http://`/`https://`), login, and card refs without spending them.
    /// Refunds strictly on [LoginDelivery::None]; spends on any other outcome, error, or drop.
    pub async fn use_app_secret<F, Fut, E>(
        &self,
        secret_ref: &SecretRef,
        thread_id: &ThreadId,
        app_id: Option<&str>,
        fill: F,
    ) -> Result<LoginDelivery, UseError<E>>
    where
        F: FnOnce(SecretValue) -> Fut,
        Fut: Future<Output = Result<LoginDelivery, E>>,
    {
        self.use_reserved(
            FillTarget {
                secret_ref,
                thread_id,
                origin: app_id.unwrap_or(""),
            },
            Reserved::AppSecret,
            |stored| Some(SecretValue::new(stored.value.clone())),
            fill,
        )
        .await
    }

    /// A login ref's username and password for a native desktop or mobile app fill, reserved
    /// atomically like [Self::use_login] with zeroizing buffers. Accepts unbound login refs or
    /// `app:<bundleId>` refs matching `app_id`; refuses website-bound (`http://`/`https://`) and
    /// card refs without spending them. Refunds strictly on [LoginDelivery::None].
    pub async fn use_app_login<F, Fut, E>(
        &self,
        secret_ref: &SecretRef,
        thread_id: &ThreadId,
        app_id: Option<&str>,
        fill: F,
    ) -> Result<LoginDelivery, UseError<E>>
    where
        F: FnOnce(AppLoginSecret) -> Fut,
        Fut: Future<Output = Result<LoginDelivery, E>>,
    {
        self.use_reserved(
            FillTarget {
                secret_ref,
                thread_id,
                origin: app_id.unwrap_or(""),
            },
            Reserved::AppLogin,
            |stored| {
                serde_json::from_str::<LoginItem>(&stored.value)
                    .ok()
                    .map(|mut item| AppLoginSecret {
                        username: ZeroizingString::new(std::mem::take(&mut item.username)),
                        password: ZeroizingString::new(std::mem::take(&mut item.password)),
                    })
            },
            fill,
        )
        .await
    }

    /// v1 `useCard` (:534-537).
    pub async fn use_card<F, Fut, E>(
        &self,
        target: FillTarget<'_>,
        fill: F,
    ) -> Result<LoginDelivery, UseError<E>>
    where
        F: FnOnce(CardDetails) -> Fut,
        Fut: Future<Output = Result<LoginDelivery, E>>,
    {
        self.use_reserved(
            target,
            Reserved::Card,
            |stored| {
                serde_json::from_str::<CardItem>(&stored.value)
                    .ok()
                    .map(|mut card| CardDetails {
                        number: std::mem::take(&mut card.number),
                        expiry_month: std::mem::take(&mut card.expiry_month),
                        expiry_year: std::mem::take(&mut card.expiry_year),
                        // Empty once its minute is over. A fill refuses that before it types anything.
                        cvc: stored.security_code.clone().unwrap_or_default(),
                        name: std::mem::take(&mut card.name),
                    })
            },
            fill,
        )
        .await
    }

    /// v1 `useOneTimeCode` (:538-541): hands the authenticator setup to `fill`, which fills a code
    /// it generates ([super::super::authenticator::generate_code]); the seed never leaves the host.
    pub async fn use_one_time_code<F, Fut, E>(
        &self,
        target: FillTarget<'_>,
        fill: F,
    ) -> Result<LoginDelivery, UseError<E>>
    where
        F: FnOnce(AuthenticatorSetup) -> Fut,
        Fut: Future<Output = Result<LoginDelivery, E>>,
    {
        self.use_reserved(
            target,
            Reserved::Code,
            |stored| stored.code_setup.clone(),
            fill,
        )
        .await
    }

    /// v1 `useReserved` (:443-528). The ref is marked in flight while `fill` runs; a fill that
    /// fails, or is dropped part way (v1 interruption, :484-491), removes it.
    async fn use_reserved<A, F, Fut, E>(
        &self,
        target: FillTarget<'_>,
        kind: Reserved,
        decode: impl FnOnce(&StoredSecret) -> Option<A>,
        fill: F,
    ) -> Result<LoginDelivery, UseError<E>>
    where
        F: FnOnce(A) -> Fut,
        Fut: Future<Output = Result<LoginDelivery, E>>,
    {
        let scope = self
            .fill_scope_of(target.secret_ref.store_name().as_deref(), target.thread_id)
            .await?;
        let name = target
            .secret_ref
            .store_name()
            .ok_or(SecretRequestError::new(Reason::InvalidRef))?;
        let (stored, item) = {
            let _guard = self.lock();
            let stored = self.read_ref(target.secret_ref, &scope, kind == Reserved::Code)?;
            if matches!(
                kind,
                Reserved::Secret | Reserved::Device | Reserved::AppSecret
            ) {
                // Same order as [Self::consume_ref] and [Self::consume_for_device_if]; the scope
                // was checked by read_ref.
                if stored.card_thread_id.is_some() {
                    return Err(SecretRequestError::new(Reason::CardRef).into());
                }
                if stored.login_thread_id.is_some() {
                    return Err(SecretRequestError::new(Reason::LoginRef).into());
                }
                if kind == Reserved::Secret && stored.origin.is_none() {
                    return Err(SecretRequestError::new(Reason::OriginRequired).into());
                }
                if kind == Reserved::Device && stored.origin.is_some() {
                    return Err(SecretRequestError::new(Reason::OriginBound).into());
                }
            }
            if kind == Reserved::AppLogin && stored.card_thread_id.is_some() {
                return Err(SecretRequestError::new(Reason::CardRef).into());
            }
            let owner = match kind {
                Reserved::Card => stored.card_thread_id.as_deref(),
                Reserved::Login | Reserved::AppLogin | Reserved::Code => {
                    stored.login_thread_id.as_deref()
                }
                // Plain refs are bound to their scope (read_ref), not to one thread (v1 :371).
                Reserved::Secret | Reserved::Device | Reserved::AppSecret => {
                    Some(target.thread_id.as_str())
                }
            };
            if owner != Some(target.thread_id.as_str())
                || stored.login_in_flight == Some(true)
                || (matches!(kind, Reserved::Login | Reserved::AppLogin)
                    && stored.login_consumed == Some(true))
                || (kind == Reserved::Code && stored.code_setup.is_none())
            {
                return Err(SecretRequestError::new(Reason::RefUnavailable).into());
            }
            // Origin / app-scope check:
            // - Device refs must have no origin (checked above).
            // - AppSecret / AppLogin accept unbound refs or matching `app:<bundle>` refs, and
            //   refuse website-bound (`http://`/`https://`) refs with `OriginBound` so they stay
            //   usable on their own site.
            // - Every other kind fills only its exact recorded web origin.
            match kind {
                Reserved::Device => {}
                Reserved::AppSecret | Reserved::AppLogin => match stored.origin.as_deref() {
                    None => {}
                    Some(saved) => {
                        if let Some(bound_app) = saved.strip_prefix("app:") {
                            let bound_app = bound_app.trim();
                            let target_app = target.origin.trim();
                            if bound_app.is_empty()
                                || target_app.is_empty()
                                || !bound_app.eq_ignore_ascii_case(target_app)
                            {
                                return Err(SecretRequestError::new(Reason::OriginMismatch).into());
                            }
                        } else {
                            return Err(SecretRequestError::new(Reason::OriginBound).into());
                        }
                    }
                },
                _ => {
                    if stored.origin.as_deref() != Some(target.origin) {
                        return Err(SecretRequestError::new(Reason::OriginMismatch).into());
                    }
                }
            }
            if kind == Reserved::Code
                && (self.now)()
                    >= stored
                        .code_expires_at
                        .unwrap_or(i64::MAX)
                        .min(stored.ends_at())
            {
                if stored.login_consumed == Some(true) {
                    self.remove_logged(&name);
                }
                return Err(SecretRequestError::new(Reason::RefExpired).into());
            }
            let item = decode(&stored).ok_or(SecretRequestError::new(Reason::ReadFailed))?;
            let mut in_flight = stored.clone();
            in_flight.login_in_flight = Some(true);
            // A reservation that may or may not have been written is not left behind: the item
            // is removed (fail closed; the person is asked again) rather than stuck in flight.
            if let Err(error) = self.write_ref(&name, &in_flight) {
                self.remove_logged(&name);
                return Err(error.into());
            }
            // Live from the moment it is written, under the same lock, so a sweep (which also
            // holds it) never sees this reservation as abandoned (fix-forward review P2).
            live_reservations()
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .insert(name.clone(), stored.request_key.clone());
            (stored, item)
        };
        let mut reservation = Reservation {
            requests: self,
            name: &name,
            armed: true,
        };
        let delivery = match fill(item).await {
            Ok(delivery) => delivery,
            Err(error) => {
                reservation.release_removing();
                return Err(UseError::Fill(error));
            }
        };
        let _guard = self.lock();
        // The reservation must still be there: a sweep may have expired it while the fill ran, and
        // writing the envelope read before the fill back would restore a used value (final
        // review 3). Gone or no longer in flight: nothing is written.
        // Confirmed gone or no longer in flight: nothing to write. A read or decode failure is not
        // proof it is gone, so the item is removed (it held a value the fill used) and the caller
        // hears of it (final review 4).
        match self.store.get(&name) {
            Ok(None) => {
                reservation.armed = false;
                return Ok(delivery);
            }
            Ok(Some(bytes)) => match serde_json::from_slice::<StoredSecret>(&Zeroizing::new(bytes))
            {
                Ok(current) if current.login_in_flight == Some(true) => {}
                Ok(_) => {
                    reservation.armed = false;
                    return Ok(delivery);
                }
                Err(_) => {
                    self.remove_logged(&name);
                    reservation.armed = false;
                    return Err(SecretRequestError::new(Reason::ReadFailed).into());
                }
            },
            Err(error) => {
                tracing::warn!(
                    target: "goat2_host_secrets::requests",
                    error_tag = error.kind(),
                    "Could not read a secret ref after its fill"
                );
                self.remove_logged(&name);
                reservation.armed = false;
                return Err(SecretRequestError::new(Reason::ReadFailed).into());
            }
        }
        let settled = self.settle_fill(&name, kind, &stored, delivery);
        // The fill used the value; a failed update must not leave it in flight, so the
        // ref is removed then (still under the lock, so the guard below has nothing to do).
        if settled.is_err() {
            self.remove_logged(&name);
        }
        reservation.armed = false;
        settled.map_err(UseError::Secret)
    }

    /// The store update after a fill (v1 :492-526). Call under the lock.
    fn settle_fill(
        &self,
        name: &str,
        kind: Reserved,
        stored: &StoredSecret,
        delivery: LoginDelivery,
    ) -> Result<LoginDelivery, SecretRequestError> {
        if delivery == LoginDelivery::None {
            self.write_back(name, stored)?;
            return Ok(delivery);
        }
        // The page asks for the password on its next step: keep it, without the typed username, for
        // one more fill. That fill spends the ref whatever it reports, unless nothing was typed.
        if kind == Reserved::Login
            && delivery == LoginDelivery::UsernameOnly
            && stored.password_expires_at.is_none()
            && let Ok(mut login) = serde_json::from_str::<LoginItem>(&stored.value)
        {
            zeroize::Zeroize::zeroize(&mut login.username);
            let mut kept = stored.clone();
            kept.value.zeroize();
            kept.value = json_text(&login)?;
            kept.password_expires_at = Some((self.now)() + PASSWORD_AFTER_USERNAME_MS);
            self.write_back(name, &kept)?;
            return Ok(delivery);
        }
        if matches!(kind, Reserved::Login | Reserved::AppLogin) && stored.code_setup.is_some() {
            let mut spent = stored.clone();
            spent.value.zeroize();
            spent.login_consumed = Some(true);
            spent.password_expires_at = None;
            spent.code_expires_at = Some((self.now)() + CODE_AFTER_LOGIN_MS);
            self.write_back(name, &spent)?;
            return Ok(delivery);
        }
        if kind == Reserved::Code
            && delivery == LoginDelivery::Complete
            && stored.code_fills.unwrap_or(0) < CODE_EXTRA_FILLS
        {
            let mut counted = stored.clone();
            counted.code_fills = Some(stored.code_fills.unwrap_or(0) + 1);
            self.write_back(name, &counted)?;
            return Ok(delivery);
        }
        if kind == Reserved::Code && stored.login_consumed != Some(true) {
            let mut login = stored.clone();
            login.code_setup = None;
            login.code_fills = None;
            login.code_expires_at = None;
            self.write_back(name, &login)?;
            return Ok(delivery);
        }
        // Its time can end at any moment; what was delivered stays delivered.
        self.remove_used(name).or_else(|error| match error.reason {
            Reason::RefUnavailable => Ok(()),
            _ => Err(error),
        })?;
        Ok(delivery)
    }

    /// Writes a ref back after a fill, unless it was discarded or its time ended meanwhile: such a value never returns, and a
    /// security code only within its minute. Call under the lock.
    fn write_back(&self, name: &str, stored: &StoredSecret) -> Result<(), SecretRequestError> {
        let mut stored = stored.clone();
        stored.drop_old_security_code((self.now)());
        let gone = || matches!(self.store.get(name), Ok(None));
        if gone() {
            return Ok(());
        }
        // Wiped while the fill ran: the timer counts time that the wall clock can lose.
        if matches!(self.stored(name), Ok(Some(current)) if current.security_code.is_none()) {
            stored.security_code.zeroize();
            stored.security_code = None;
        }
        self.write_ref(name, &stored)
            .or_else(|error| if gone() { Ok(()) } else { Err(error) })
    }

    /// Removes a stored answer and its delivered file, for a person who takes back what a device
    /// sent. `Ok(true)`: something was deleted. `Ok(false)`: neither exists. `Err`: the value may
    /// still exist or be in use, so the caller tries again: a deletion failed, a fill holds the
    /// value, or an answer to this request is still being stored. A fill or answer in progress
    /// cannot bring the value back once this has removed it.
    /// `Ok(false)` can also mean the value was already handed to its one use. An answer that arrives
    /// after this call is stored as usual, so close the request in the ledger first.
    pub fn discard_answer(
        &self,
        thread_id: &ThreadId,
        request_id: &RequestId,
    ) -> Result<bool, SecretRequestError> {
        let request_key = self.request_key(thread_id, request_id);
        let _guard = self.lock();
        let answering = AnswerSlot::is_taken(&request_key);
        // By request, not by name: the fill holds its value also when the stored copy is gone already.
        let filling = live_reservations()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .values()
            .any(|key| *key == request_key);
        let answers = self.answers_to(&request_key);
        let (mut stored, mut failed) = (false, false);
        for answer in &answers.found {
            match self.store.remove_present(&answer.name) {
                Ok(removed) => stored |= removed,
                Err(_) => failed = true,
            }
        }
        let ids = (
            thread_id.as_str().to_owned(),
            request_id.as_str().to_owned(),
        );
        let handles = self.request_otp_handles.lock();
        if let Some(handle) = handles.unwrap_or_else(|p| p.into_inner()).remove(&ids) {
            self.otp_handles.discard(&handle);
        }
        let file = self.discard_file(thread_id, &request_key);
        if answering || filling {
            return Err(Reason::ConsumeFailed.into());
        }
        // A value that could not be read may be this one, also when its delivered file was found. A damaged one is no
        // use to anybody, and counts only when nothing else was found.
        let sure = |file: bool| !answers.unread && (stored || file || !answers.damaged);
        match file {
            Ok(file) if !failed && sure(file) => Ok(stored || file),
            _ => {
                tracing::warn!(
                    target: "goat2_host_secrets::requests",
                    "Could not discard a secret answer"
                );
                Err(Reason::ConsumeFailed.into())
            }
        }
    }

    /// v1 `saveToFile` (:543-596): moves a saved `file` request's value to an owner-only file and
    /// returns its path. Only a card that told the person the agent's commands can read the value
    /// may write it out.
    pub async fn save_to_file(
        &self,
        thread_id: &ThreadId,
        request_id: &RequestId,
    ) -> Result<PathBuf, SecretRequestError> {
        let entry = self
            .ledger
            .load(thread_id, request_id)
            .await
            .map_err(|_| Reason::LoadFailed)?;
        let item = match entry {
            Some(entry)
                if entry.request.status == SecretRequestStatus::Saved
                    && entry.request.delivery == Some(SecretDelivery::File) =>
            {
                entry.request
            }
            _ => return Err(Reason::NotAFileRequest.into()),
        };
        let scope = self.scope_of(None, thread_id).await?;
        let request_key = self.request_key(thread_id, &item.request_id);
        // Named after the request, so that a retry and a discard find the file once the stored copy is gone.
        let file = self
            .turn_file(thread_id, &request_key)
            .ok_or(Reason::StoreFailed)?;
        let _guard = self.lock();
        let answers = self.answers_to(&request_key);
        // One use: the file counts as delivered only once the stored copy is gone. A retry gets
        // the file the first call wrote and finishes that removal.
        let remove_stored = |file: PathBuf| {
            if answers
                .found
                .iter()
                .all(|answer| self.remove_logged(&answer.name))
            {
                Ok(file)
            } else {
                Err(SecretRequestError::new(Reason::ConsumeFailed))
            }
        };
        // Only a regular file the first call wrote counts (never a link or a directory there).
        if std::fs::symlink_metadata(&file).is_ok_and(|m| m.is_file()) {
            // A fill holding this ref decides it; the file is not handed out alongside it. A row
            // that cannot be read or decoded counts as held (fail closed).
            if answers.unread || answers.found.iter().any(|answer| answer.in_flight) {
                return Err(Reason::RefUnavailable.into());
            }
            self.schedule_removal(file.clone());
            return remove_stored(file);
        }
        // The stored value goes only after the file is complete, so a failed write can retry.
        let missing = if answers.unread {
            Reason::ReadFailed
        } else {
            Reason::RefUnavailable
        };
        let secret_ref = answers.confirmed().ok_or(missing)?;
        let stored = self.read_ref(&secret_ref, &scope, false)?;
        if stored.origin.is_some() {
            return Err(Reason::OriginBound.into());
        }
        self.ensure_turn_files_dir(thread_id)?;
        write_value_file(&file, stored.value.as_bytes()).map_err(|_| {
            tracing::warn!(target: "goat2_host_secrets::requests", "Could not write a secret file");
            Reason::StoreFailed
        })?;
        self.schedule_removal(file.clone());
        remove_stored(file)
    }

    /// v1 `sweepExpired` + `sweepExpiredFiles` (:598-642): removes expired values and files.
    /// Returns how many of each it removed.
    pub fn sweep(&self) -> (usize, usize) {
        let now = (self.now)();
        let mut removed = 0;
        match self.store.names() {
            Ok(names) => {
                for name in names {
                    let Some(hex) = name.strip_prefix(STORE_NAME_PREFIX) else {
                        continue;
                    };
                    if hex.len() != 32
                        || !hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
                    {
                        continue;
                    }
                    let _guard = self.lock();
                    // A read that fails is not proof the value expired: it stays for the next
                    // sweep (stage 1 P2s, final review 6).
                    let stored = match self.stored(&name) {
                        Ok(stored) => stored,
                        Err(error) => {
                            tracing::warn!(
                                target: "goat2_host_secrets::requests",
                                error_tag = error.kind(),
                                "Could not read a secret ref while sweeping"
                            );
                            continue;
                        }
                    };
                    // A reservation no fill in this process holds was left by one that ended
                    // mid-fill: the value may have been used, so it goes (fail closed).
                    let abandoned = stored
                        .as_ref()
                        .is_some_and(|stored| stored.login_in_flight == Some(true))
                        && !live_reservations()
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner())
                            .contains_key(&name);
                    let live = !abandoned
                        && stored.is_some_and(|stored| {
                            match (stored.login_consumed, stored.code_expires_at) {
                                (Some(true), Some(expires_at)) => {
                                    now < expires_at.min(stored.ends_at())
                                }
                                _ => {
                                    now <= stored.ends_at()
                                        && stored
                                            .password_expires_at
                                            .is_none_or(|until| now < until)
                                }
                            }
                        });
                    if !live && self.remove_logged(&name) {
                        removed += 1;
                    }
                }
            }
            Err(error) => tracing::warn!(
                target: "goat2_host_secrets::requests",
                error_tag = error.kind(),
                "Could not sweep expired secret refs"
            ),
        }
        // Temporary copies a crashed or failed write left behind (final review 2).
        removed += self.store.remove_stale_temporaries(now);
        let files_removed = self.turn_files.as_ref().map_or(0, |files| files.sweep(now));
        (removed, files_removed)
    }
}
