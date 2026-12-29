//! Provider CLI install admission, fenced execution, cancellation, and watcher loop.

use super::super::fence_install::FencedInstall;
use super::super::*;
use super::bounded;

impl Providers {
    /// Lets no provider install or removal start again and answers true, unless one runs now or `others`
    /// (the updater's own installs) refuses: then nothing changes (#7237).
    pub fn close_installs(&self, others: impl FnOnce() -> bool) -> bool {
        let Ok(mut closed) = self.installs_closed.try_lock() else {
            return false;
        };
        let installing = (self.state.lock().unwrap_or_else(|p| p.into_inner()))
            .installs
            .values()
            .any(|s| install_running(&s.phase));
        let removing = !(self.removing.lock().unwrap_or_else(|p| p.into_inner())).is_empty();
        if installing || removing || !others() {
            return false;
        }
        *closed = true;
        true
    }

    /// Held while an install or a removal starts. Refused once the host is stopping for its own update.
    pub(in crate::providers) async fn admit_install(
        &self,
    ) -> Result<tokio::sync::MutexGuard<'_, bool>, ProviderRefusal> {
        let closed = self.installs_closed.lock().await;
        if *closed {
            return Err(ProviderRefusal::NotAvailable(
                "GOAT is stopping for its own update. Try again when it is back.".into(),
            ));
        }
        Ok(closed)
    }

    /// `provider_install_start` (per driver): a running install of the driver is returned.
    pub async fn install_start(
        &self,
        host: &dyn ProvidersHost,
        instance_id: &str,
    ) -> Result<ProviderInstallState, ProviderRefusal> {
        let (instance, factory) = self.lookup(instance_id)?;
        // Admitted one at a time with a removal of the same driver's CLI (providers/lifecycle.rs).
        let gate = self.lifecycle_gate(&instance.driver);
        let _admission = gate.lock().await;
        if self.is_removing(&instance.driver) {
            return Err(ProviderRefusal::Invalid(format!(
                "The {} CLI is being removed. Install it again when that ends.",
                instance.driver
            )));
        }
        let running = self
            .state
            .lock()
            .expect("providers")
            .installs
            .get(&instance.driver)
            .filter(|s| install_running(&s.phase))
            .cloned();
        if let Some(running) = running {
            return Ok(running);
        }
        // Taken only when an installer starts: the check before it may last a while.
        let _open;
        let (tx, rx) = mpsc::unbounded_channel();
        let fenced;
        let state = match self.install_recipe(&instance, factory.as_ref()) {
            Some(recipe) => {
                // A repair goes into the npm install the check found, when it is provably one.
                let last = self.last_probe(instance_id);
                let missing = last.as_ref().and_then(install_known) == Some(false);
                let seems_here = missing && install_recipes::is_on_host_path(recipe);
                if (self.is_installed_after_all(host, instance_id, seems_here)).await {
                    let state = Self::already_installed(recipe);
                    self.record_install(host, &instance.driver, state.clone())?;
                    return Ok(state);
                }
                // The check just made may have found a copy that does not start.
                let last = self.last_probe(instance_id);
                let known = last.filter(|p| install_known(p) == Some(true));
                let found = known.as_ref().and_then(|p| p.binary_path.clone());
                // A self-updating CLI's installer would end at once over an installed copy and
                // change nothing: say so instead of reporting a reinstall that never happened.
                if let Some(why) = install_recipes::reinstall_refusal(recipe, known.is_some()) {
                    return Err(ProviderRefusal::Invalid(why));
                }
                let prefix = install_recipes::repair_prefix(recipe, found.as_deref());
                let other = (found.as_deref().zip(install_recipes::npm_package(recipe)))
                    .filter(|_| prefix.is_none())
                    .and_then(|(at, npm)| install_recipes::manager_command(Path::new(at), npm));
                if let Some(command) = other {
                    return Err(ProviderRefusal::Invalid(format!(
                        "{} was not installed with npm here, so GOAT does not change it. Run this in a terminal: {command}",
                        recipe.display_name
                    )));
                }
                _open = self.admit_install().await?;
                fenced = FencedInstall::begin(recipe.display_name, Some(recipe), prefix.as_deref())
                    .await?;
                install_recipes::start_for_host(&self.recipe_installs, recipe, prefix, tx)
                    .map_err(ProviderRefusal::Internal)?
            }
            None => {
                _open = self.admit_install().await?;
                fenced = FencedInstall::begin(&instance.driver, None, None).await?;
                bounded(factory.install_start(None, tx)).await?
            }
        };
        let (state, rx) = match &fenced {
            Some(fenced) => (FencedInstall::warn(state), fenced.until_done(rx)),
            None => (state, rx),
        };
        self.record_install(host, &instance.driver, state.clone())?;
        let watching = host.clone_host();
        let driver = instance.driver.clone();
        let operation = state.operation_id.clone();
        let task =
            tokio::spawn(
                async move { watch_install(watching, driver, operation, rx, fenced).await },
            );
        host.track(&task);
        Ok(state)
    }

    pub async fn install_cancel(
        &self,
        host: &dyn ProvidersHost,
        instance_id: &str,
        operation_id: &str,
    ) -> Result<ProviderInstallState, ProviderRefusal> {
        let (instance, factory) = self.lookup(instance_id)?;
        if self.recipe_installs.cancel(operation_id) {
            // The install's own task reports Cancelled once its process group is gone.
            let current = self
                .state
                .lock()
                .expect("providers")
                .installs
                .get(&instance.driver)
                .cloned();
            if let Some(current) =
                current.filter(|c| c.operation_id.as_deref() == Some(operation_id))
            {
                return Ok(current);
            }
        }
        // A cancel after the end (a late click, a Pen 2 retry) answers how it ended.
        if let Some(done) = self
            .recipe_installs
            .finished(operation_id)
            .filter(|done| done.driver == instance.driver)
        {
            return Ok(done);
        }
        let state = bounded(factory.install_cancel(operation_id)).await?;
        // Cancelling an older operation never replaces the running one's state.
        self.record_install_if(host, &instance.driver, state.clone(), |current| {
            current.is_none_or(|i| i.operation_id.as_deref() == Some(operation_id))
        })?;
        Ok(state)
    }

    pub(in crate::providers) fn record_install(
        &self,
        host: &dyn ProvidersHost,
        driver: &str,
        state: ProviderInstallState,
    ) -> Result<(), ProviderRefusal> {
        self.record_install_if(host, driver, state, |_| true)
            .map(|_| ())
    }

    /// [Self::record_install] when `keep` accepts the current state, under one lock.
    pub(in crate::providers) fn record_install_if(
        &self,
        host: &dyn ProvidersHost,
        driver: &str,
        state: ProviderInstallState,
        keep: impl FnOnce(Option<&ProviderInstallState>) -> bool,
    ) -> Result<bool, ProviderRefusal> {
        if state.driver != driver {
            return Err(ProviderRefusal::Internal(
                "the driver answered for another provider kind".into(),
            ));
        }
        {
            let mut s = self.state.lock().expect("providers");
            if !keep(s.installs.get(driver)) {
                return Ok(false);
            }
            s.installs.insert(driver.to_owned(), state);
        }
        self.publish(host);
        Ok(true)
    }
}

/// Later phases of one install; an update of an older operation is dropped.
pub(in crate::providers) async fn watch_install(
    host: Arc<dyn ProvidersHost>,
    driver: String,
    operation_id: Option<String>,
    mut rx: mpsc::UnboundedReceiver<ProviderInstallState>,
    mut fenced: Option<FencedInstall>,
) {
    while let Some(mut state) = rx.recv().await {
        let providers = host.providers();
        let succeeded = state.phase == ProviderInstallPhase::Succeeded;
        // Before the check below starts the program.
        if install_terminal(&state.phase)
            && let Some(fenced) = fenced.take()
            && let Some(note) = fenced.finish(&state).await
        {
            state.message = Some(note);
        }
        let finished = succeeded.then(|| state.clone());
        // Same rule as sign-in: a terminal install state is never replaced by a running phase
        // queued before it.
        let running = install_running(&state.phase);
        let stored = match providers.record_install_if(&*host, &driver, state, |c| {
            c.is_some_and(|i| {
                i.operation_id == operation_id && !(running && install_terminal(&i.phase))
            })
        }) {
            Ok(stored) => stored,
            Err(_) => {
                tracing::warn!(%driver, "install update for another provider kind dropped");
                continue;
            }
        };
        if stored && succeeded {
            if let Some(finished) = &finished {
                providers.note_install(&driver, finished);
            }
            providers
                .refresh_driver_with_options(
                    &*host,
                    &driver,
                    ProbeOptions::default().with_refresh_models(true),
                )
                .await;
        }
    }
}

pub(in crate::providers) fn install_running(phase: &ProviderInstallPhase) -> bool {
    matches!(
        phase,
        ProviderInstallPhase::Downloading
            | ProviderInstallPhase::Extracting
            | ProviderInstallPhase::Verifying
    )
}

pub(in crate::providers) fn install_terminal(phase: &ProviderInstallPhase) -> bool {
    matches!(
        phase,
        ProviderInstallPhase::Succeeded
            | ProviderInstallPhase::Failed
            | ProviderInstallPhase::Cancelled
    )
}
