//! Admission, shared flights and completion for one surface read: the cache, flight and
//! generation bookkeeping behind every ForgeService read.

use super::*;

impl ForgeService {
    pub(super) async fn read_operation(
        &self,
        id: SurfaceId,
        operation: ForgeOperation,
        fresh: bool,
    ) -> ReadResult {
        let (request, scope, mut closed) = {
            let state = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let surface = state.surfaces.get(&id).ok_or(ForgeError::SurfaceClosed)?;
            (
                surface.request.clone(),
                surface.scope.clone(),
                surface.closed.subscribe(),
            )
        };
        if match &scope {
            SurfaceScope::Fake => false,
            SurfaceScope::Credential { context, .. } => context.operation != operation,
        } {
            return Err(ForgeError::Unavailable);
        }
        let (key_scope, snapshot) = match &scope {
            SurfaceScope::Fake => (ReadScope::Fake(operation), None),
            SurfaceScope::Credential { context, source } => {
                let snapshot = tokio::select! {
                    biased;
                    _ = closed.changed() => return Err(ForgeError::SurfaceClosed),
                    snapshot = source.snapshot() => snapshot.map_err(map_credential_error)?,
                };
                if !request_matches_origin(request.host(), snapshot.identity().origin()) {
                    return Err(ForgeError::Unavailable);
                }
                (
                    ReadScope::Credential {
                        context: context.clone(),
                        identity: snapshot.identity().clone(),
                    },
                    Some(snapshot),
                )
            }
        };
        // Provider discovery sends only cwd and credential. PR identity must not split its
        // flights, while execution context and the complete credential identity still do.
        let request = if operation == ForgeOperation::ProviderStatus
            && matches!(scope, SurfaceScope::Credential { .. })
        {
            let RequestKey::Single(request) = request else {
                return Err(ForgeError::Unavailable);
            };
            RequestKey::Single(PullRequestRef {
                cwd: request.cwd,
                host: String::new(),
                repository: String::new(),
                number: NonZeroU32::MIN,
            })
        } else {
            request
        };
        let key = ReadKey {
            request,
            scope: key_scope,
        };
        let admit = || self.admit(id, &key, &scope, snapshot.as_ref(), fresh);
        let admitted = if let Some(snapshot) = &snapshot {
            snapshot
                .if_current(&self.state, admit)
                .map_err(map_credential_error)?
        } else {
            admit()
        }?;
        let (generation, future, guard) = match admitted {
            Admission::Cached(summary) => return Ok(summary),
            Admission::Flight(generation, future, guard) => (generation, future, guard),
        };
        let result = tokio::select! {
            biased;
            _ = closed.changed() => return Err(ForgeError::SurfaceClosed),
            result = future => result,
        };
        // A shared future can already be complete when another waiter is polled. Check that
        // waiter's source again, so a vault rotation between waiter completions fences the old
        // result and its cached entry even though the stored reference/generation did not change.
        if let (SurfaceScope::Credential { source, .. }, Some(snapshot)) = (&scope, &snapshot) {
            if generation.load(Ordering::SeqCst) {
                return Err(ForgeError::Invalidated);
            }
            let fresh = tokio::select! {
                biased;
                _ = closed.changed() => return Err(ForgeError::SurfaceClosed),
                fresh = source.snapshot() => fresh,
            };
            match fresh {
                Ok(fresh) if fresh.identity() == snapshot.identity() => {}
                Ok(_) => {
                    invalidate_matching(&self.state, |old| old == &key);
                    return Err(ForgeError::Invalidated);
                }
                Err(error) => {
                    invalidate_matching(&self.state, |old| old == &key);
                    return Err(map_credential_error(error));
                }
            }
        }
        let finish = || self.finish(id, &key, &generation, &guard, result);
        let completed = if let Some(snapshot) = &snapshot {
            snapshot
                .if_current(&self.state, finish)
                .map_err(map_credential_error)?
        } else {
            finish()
        };
        drop(guard);
        completed
    }

    fn admit(
        &self,
        id: SurfaceId,
        key: &ReadKey,
        scope: &SurfaceScope,
        snapshot: Option<&CredentialSnapshot>,
        fresh: bool,
    ) -> Result<Admission, ForgeError> {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !state.surfaces.contains_key(&id) {
            return Err(ForgeError::SurfaceClosed);
        }
        // A newly observed vault value invalidates every old fingerprint for that configured id.
        if let Some(credential_id) = key.credential_id() {
            let ReadScope::Credential { identity, .. } = &key.scope else {
                unreachable!()
            };
            invalidate_locked(&mut state, |old| match &old.scope {
                ReadScope::Credential {
                    identity: previous, ..
                } => old.credential_id() == Some(credential_id) && previous != identity,
                ReadScope::Fake(_) => false,
            });
        }
        let now = self.clock.now();
        if !fresh && let Some(entry) = state.cache.get(key) {
            if now < entry.expires_at {
                if snapshot
                    .and_then(|s| s.value())
                    .is_some_and(|value| contains_value(&entry.value, value))
                    || state
                        .admitted_values
                        .values()
                        .any(|admitted| contains_value(&entry.value, &admitted.value))
                {
                    state.cache.remove(key);
                    return Err(ForgeError::Transport);
                }
                return Ok(Admission::Cached(entry.value.clone()));
            }
            state.cache.remove(key);
        }
        if !fresh && let Some(flight) = state.flights.get(key) {
            if flight.waiters >= MAX_WAITERS {
                return Err(ForgeError::Busy);
            }
        } else if !fresh && state.flights.len() >= MAX_FLIGHTS {
            return Err(ForgeError::Busy);
        }
        let generation = state
            .generations
            .entry(key.clone())
            .or_insert_with(|| Generation {
                invalidated: Arc::new(AtomicBool::new(false)),
                waiters: 0,
            });
        generation.waiters += 1;
        let invalidated = generation.invalidated.clone();
        let admitted_identity = snapshot.and_then(|snapshot| {
            snapshot.value().map(|value| {
                let identity = snapshot.identity().clone();
                let admitted = state
                    .admitted_values
                    .entry(identity.clone())
                    .or_insert_with(|| AdmittedValue {
                        value: value.clone(),
                        waiters: 0,
                    });
                admitted.waiters += 1;
                identity
            })
        });
        let make_flight = || {
            let (abort, registration) = AbortHandle::new_pair();
            let read = self.make_read(
                key.clone(),
                scope.clone(),
                snapshot.cloned(),
                invalidated.clone(),
            );
            let future = async move {
                Abortable::new(read, registration)
                    .await
                    .unwrap_or(Err(ForgeError::SurfaceClosed))
            }
            .boxed()
            .shared();
            Flight {
                identity: Arc::new(()),
                future,
                abort,
                waiters: 0,
                waiters_by_surface: HashMap::new(),
            }
        };
        if fresh {
            let flight = make_flight();
            let guard = ReadGuard {
                state: self.state.clone(),
                key: key.clone(),
                identity: flight.identity,
                generation: invalidated.clone(),
                surface: id,
                admitted_identity,
                fresh: true,
            };
            return Ok(Admission::Flight(invalidated, flight.future, guard));
        }
        let flight = state.flights.entry(key.clone()).or_insert_with(make_flight);
        flight.waiters += 1;
        *flight.waiters_by_surface.entry(id).or_default() += 1;
        let guard = ReadGuard {
            state: self.state.clone(),
            key: key.clone(),
            identity: flight.identity.clone(),
            generation: invalidated.clone(),
            surface: id,
            admitted_identity,
            fresh: false,
        };
        Ok(Admission::Flight(invalidated, flight.future.clone(), guard))
    }

    fn make_read(
        &self,
        key: ReadKey,
        scope: SurfaceScope,
        snapshot: Option<CredentialSnapshot>,
        generation: Arc<AtomicBool>,
    ) -> BoxFuture<'static, ReadResult> {
        let backend = self.backend.clone();
        let state = self.state.clone();
        async move {
            match (backend, scope, snapshot) {
                (Backend::Fake(backend), SurfaceScope::Fake, None) => {
                    let ReadScope::Fake(operation) = key.scope else {
                        return Err(ForgeError::Unavailable);
                    };
                    if let RequestKey::Repository(request) = &key.request {
                        if operation != ForgeOperation::RepositoryParent {
                            return Err(ForgeError::Unavailable);
                        }
                        let result = backend
                            .read_repository_parent(request)
                            .await
                            .map_err(map_backend_error)?;
                        if !result.repository.eq_ignore_ascii_case(&request.repository)
                            || result.parent.as_ref().is_some_and(|p| !valid_repository(p))
                        {
                            return Err(ForgeError::Transport);
                        }
                        return Ok(ForgeRead::RepositoryParent(result));
                    }
                    if let RequestKey::PrRead(request, params) = &key.request {
                        let read = backend
                            .read_pr(request, params)
                            .await
                            .map_err(map_backend_error)?;
                        if !matches!(
                            (params, &read),
                            (PrReadParams::Issue, ForgeRead::Issue(_))
                                | (
                                    PrReadParams::IssueComments { .. },
                                    ForgeRead::IssueComments(_)
                                )
                                | (PrReadParams::IssueSearch { .. }, ForgeRead::IssueSearch(_))
                                | (PrReadParams::CheckoutInfo, ForgeRead::CheckoutInfo(_))
                                | (PrReadParams::Timeline, ForgeRead::Timeline(_))
                                | (PrReadParams::ViewedFiles, ForgeRead::ViewedFiles(_))
                                | (PrReadParams::CheckLog { .. }, ForgeRead::CheckLog(_))
                                | (PrReadParams::Deployments, ForgeRead::Deployments(_))
                                | (
                                    PrReadParams::WorkflowRuns { .. }
                                        | PrReadParams::BuildArtifacts { .. },
                                    ForgeRead::WorkflowRuns(_)
                                )
                                | (
                                    PrReadParams::Diff { .. } | PrReadParams::DiffBatch { .. },
                                    ForgeRead::Diff(_)
                                )
                                | (
                                    PrReadParams::Contents { .. },
                                    ForgeRead::DiffFileContents(_)
                                )
                        ) {
                            return Err(ForgeError::Transport);
                        }
                        return Ok(read);
                    }
                    let RequestKey::Single(request) = &key.request else {
                        return Err(ForgeError::Unavailable);
                    };
                    match operation {
                        ForgeOperation::PullRequestSummary => backend
                            .read_pull_request(request)
                            .await
                            .map(ForgeRead::Summary),
                        ForgeOperation::PullRequestDetail => {
                            backend.read_detail(request).await.map(ForgeRead::Detail)
                        }
                        ForgeOperation::PullRequestActivity => backend
                            .read_activity(request)
                            .await
                            .map(ForgeRead::Activity),
                        ForgeOperation::ProviderStatus => backend
                            .read_providers(request)
                            .await
                            .map(ForgeRead::Providers),
                        ForgeOperation::RepositoryParent
                        | ForgeOperation::PullRequestList
                        | ForgeOperation::PullRequestSearch
                        | ForgeOperation::IssueGet
                        | ForgeOperation::IssueComments
                        | ForgeOperation::IssueSearch
                        | ForgeOperation::PullRequestCheckoutInfo
                        | ForgeOperation::PullRequestTimeline
                        | ForgeOperation::PullRequestViewedFiles
                        | ForgeOperation::PullRequestCheckLog
                        | ForgeOperation::PullRequestWorkflowRuns
                        | ForgeOperation::PullRequestDeployments
                        | ForgeOperation::PullRequestDiff
                        | ForgeOperation::PullRequestDiffFileContents => {
                            Err(Box::new(ForgeError::Unavailable) as ForgeBackendError)
                        }
                    }
                    .map_err(map_backend_error)
                }
                (
                    Backend::Scoped(backend),
                    SurfaceScope::Credential { context, source },
                    Some(snapshot),
                ) => {
                    let fresh = source.snapshot().await.map_err(map_credential_error)?;
                    if fresh.identity() != snapshot.identity() {
                        invalidate_matching(&state, |old| old == &key);
                        return Err(ForgeError::Invalidated);
                    }
                    // Synchronous dispatch under the same store -> service lock order used by rotation.
                    let dispatch = snapshot
                        .if_current(&state, || {
                            let _state = state
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner);
                            if generation.load(Ordering::SeqCst) {
                                return Err(ForgeError::Invalidated);
                            }
                            match &key.request {
                                RequestKey::Repository(request) => backend
                                    .dispatch_repository_parent(
                                        request,
                                        &context,
                                        snapshot.identity(),
                                        snapshot.value(),
                                        DispatchFence {
                                            snapshot: snapshot.clone(),
                                            state: state.clone(),
                                            invalidated: generation.clone(),
                                        },
                                    ),
                                RequestKey::Single(request) => backend.dispatch_operation(
                                    request,
                                    &context,
                                    snapshot.identity(),
                                    snapshot.value(),
                                    DispatchFence {
                                        snapshot: snapshot.clone(),
                                        state: state.clone(),
                                        invalidated: generation.clone(),
                                    },
                                ),
                                RequestKey::List(request) => backend.dispatch_list(
                                    request,
                                    &context,
                                    snapshot.identity(),
                                    snapshot.value(),
                                    DispatchFence {
                                        snapshot: snapshot.clone(),
                                        state: state.clone(),
                                        invalidated: generation.clone(),
                                    },
                                ),
                                RequestKey::Search(request) => backend.dispatch_search(
                                    request,
                                    &context,
                                    snapshot.identity(),
                                    snapshot.value(),
                                    DispatchFence {
                                        snapshot: snapshot.clone(),
                                        state: state.clone(),
                                        invalidated: generation.clone(),
                                    },
                                ),
                                RequestKey::PrRead(request, params) => backend.dispatch_pr_read(
                                    request,
                                    params,
                                    &context,
                                    snapshot.identity(),
                                    snapshot.value(),
                                    DispatchFence {
                                        snapshot: snapshot.clone(),
                                        state: state.clone(),
                                        invalidated: generation.clone(),
                                    },
                                ),
                            }
                            .map_err(map_backend_error)
                        })
                        .map_err(map_credential_error)??;
                    let result = dispatch.await.map_err(map_backend_error)?;
                    let valid = match &key.request {
                        RequestKey::PrRead(_, params) => matches!(
                            (params, &result),
                            (PrReadParams::Issue, ForgeRead::Issue(_))
                                | (
                                    PrReadParams::IssueComments { .. },
                                    ForgeRead::IssueComments(_)
                                )
                                | (PrReadParams::IssueSearch { .. }, ForgeRead::IssueSearch(_))
                                | (PrReadParams::CheckoutInfo, ForgeRead::CheckoutInfo(_))
                                | (PrReadParams::Timeline, ForgeRead::Timeline(_))
                                | (PrReadParams::ViewedFiles, ForgeRead::ViewedFiles(_))
                                | (PrReadParams::CheckLog { .. }, ForgeRead::CheckLog(_))
                                | (PrReadParams::Deployments, ForgeRead::Deployments(_))
                                | (
                                    PrReadParams::WorkflowRuns { .. }
                                        | PrReadParams::BuildArtifacts { .. },
                                    ForgeRead::WorkflowRuns(_)
                                )
                                | (
                                    PrReadParams::Diff { .. } | PrReadParams::DiffBatch { .. },
                                    ForgeRead::Diff(_)
                                )
                                | (
                                    PrReadParams::Contents { .. },
                                    ForgeRead::DiffFileContents(_)
                                )
                        ),
                        _ => matches!(
                            (&context.operation, &result),
                            (
                                ForgeOperation::RepositoryParent,
                                ForgeRead::RepositoryParent(_)
                            ) | (ForgeOperation::PullRequestSummary, ForgeRead::Summary(_))
                                | (ForgeOperation::PullRequestDetail, ForgeRead::Detail(_))
                                | (
                                    ForgeOperation::PullRequestDetail,
                                    ForgeRead::DetailWithAssignees(_)
                                )
                                | (ForgeOperation::PullRequestActivity, ForgeRead::Activity(_))
                                | (ForgeOperation::ProviderStatus, ForgeRead::Providers(_))
                                | (ForgeOperation::PullRequestList, ForgeRead::List(_))
                                | (ForgeOperation::PullRequestSearch, ForgeRead::Search(_))
                        ),
                    };
                    if !valid {
                        return Err(ForgeError::Transport);
                    }
                    // Detect a source rotation observed while the provider was running, including
                    // a vault value changing without a configured generation change.
                    let fresh = source.snapshot().await.map_err(map_credential_error)?;
                    if fresh.identity() != snapshot.identity() {
                        invalidate_matching(&state, |old| old == &key);
                        return Err(ForgeError::Invalidated);
                    }
                    if snapshot
                        .value()
                        .is_some_and(|value| contains_value(&result, value))
                    {
                        return Err(ForgeError::Transport);
                    }
                    Ok(result)
                }
                _ => Err(ForgeError::Unavailable),
            }
        }
        .boxed()
    }
    fn finish(
        &self,
        id: SurfaceId,
        key: &ReadKey,
        generation: &Arc<AtomicBool>,
        guard: &ReadGuard,
        result: ReadResult,
    ) -> ReadResult {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if generation.load(Ordering::SeqCst) {
            return Err(ForgeError::Invalidated);
        }
        let result = match result {
            Ok(summary)
                if state
                    .admitted_values
                    .values()
                    .any(|admitted| contains_value(&summary, &admitted.value)) =>
            {
                Err(ForgeError::Transport)
            }
            other => other,
        };
        if !guard.fresh
            && state
                .flights
                .get(key)
                .is_some_and(|flight| Arc::ptr_eq(&flight.identity, &guard.identity))
        {
            state.flights.remove(key);
            if let Ok(summary) = &result {
                let ttl = match summary {
                    ForgeRead::Summary(value) if value.state == PullRequestState::Merged => {
                        MERGED_DETAIL_TTL
                    }
                    ForgeRead::Detail(value) if value.summary.state == PullRequestState::Merged => {
                        MERGED_DETAIL_TTL
                    }
                    ForgeRead::DetailWithAssignees(value)
                        if value.detail.summary.state == PullRequestState::Merged =>
                    {
                        MERGED_DETAIL_TTL
                    }
                    ForgeRead::Providers(_) | ForgeRead::CheckoutInfo(_) => Duration::ZERO,
                    ForgeRead::Issue(_)
                    | ForgeRead::IssueComments(_)
                    | ForgeRead::IssueSearch(_)
                    | ForgeRead::Diff(_)
                    | ForgeRead::DiffFileContents(_)
                    | ForgeRead::CheckLog(_)
                    | ForgeRead::Deployments(_)
                    | ForgeRead::WorkflowRuns(_) => Duration::ZERO,
                    ForgeRead::Search(_) => SEARCH_TTL,
                    _ => DETAIL_TTL,
                };
                if !ttl.is_zero() {
                    let now = self.clock.now();
                    state.cache.retain(|_, entry| now < entry.expires_at);
                    if state.cache.len() >= CACHE_CAPACITY
                        && let Some(oldest) = state
                            .cache
                            .iter()
                            .min_by_key(|(_, entry)| entry.stored_at)
                            .map(|(key, _)| key.clone())
                    {
                        state.cache.remove(&oldest);
                    }
                    state.cache.insert(
                        key.clone(),
                        CacheEntry {
                            value: summary.clone(),
                            stored_at: now,
                            expires_at: now + ttl,
                        },
                    );
                }
            }
        }
        if state.surfaces.contains_key(&id) {
            result
        } else {
            Err(ForgeError::SurfaceClosed)
        }
    }
}

enum Admission {
    Cached(ForgeRead),
    Flight(Arc<AtomicBool>, SharedRead, ReadGuard),
}

struct ReadGuard {
    state: Arc<Mutex<State>>,
    key: ReadKey,
    identity: Arc<()>,
    generation: Arc<AtomicBool>,
    surface: SurfaceId,
    admitted_identity: Option<CredentialIdentity>,
    fresh: bool,
}
impl Drop for ReadGuard {
    fn drop(&mut self) {
        let cancelled = {
            let mut state = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(identity) = &self.admitted_identity
                && let Some(admitted) = state.admitted_values.get_mut(identity)
            {
                admitted.waiters -= 1;
                if admitted.waiters == 0 {
                    state.admitted_values.remove(identity);
                }
            }
            if let Some(generation) = state.generations.get_mut(&self.key)
                && Arc::ptr_eq(&generation.invalidated, &self.generation)
            {
                generation.waiters -= 1;
                if generation.waiters == 0 {
                    state.generations.remove(&self.key);
                }
            }
            let remove = if !self.fresh
                && let Some(flight) = state.flights.get_mut(&self.key)
                && Arc::ptr_eq(&flight.identity, &self.identity)
            {
                if let Some(count) = flight.waiters_by_surface.get_mut(&self.surface) {
                    *count -= 1;
                    flight.waiters -= 1;
                    if *count == 0 {
                        flight.waiters_by_surface.remove(&self.surface);
                    }
                }
                flight.waiters == 0
            } else {
                false
            };
            if remove {
                state.flights.remove(&self.key)
            } else {
                None
            }
        };
        if let Some(flight) = cancelled {
            flight.abort.abort();
        }
    }
}
