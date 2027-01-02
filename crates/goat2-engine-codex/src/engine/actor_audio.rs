use super::*;

/// Owned by one actor. A miss never delays or changes the current steer.
#[derive(Default)]
pub(super) struct AudioCache {
    audio_input_support: HashMap<String, bool>,
    audio_cache_ticket: Option<u64>,
    audio_warm_in_flight: HashSet<String>,
}

impl AudioCache {
    pub(super) fn clear(&mut self) {
        self.audio_input_support.clear();
        self.audio_warm_in_flight.clear();
    }

    fn sync(&mut self, current: Option<u64>) {
        if current != self.audio_cache_ticket {
            self.audio_input_support.clear();
            self.audio_warm_in_flight.clear();
            self.audio_cache_ticket = current;
        }
    }

    pub(super) fn cached(&mut self, current: Option<u64>, model: &str) -> Option<bool> {
        self.sync(current);
        self.audio_input_support.get(model).copied()
    }

    fn lookup(&mut self, current: Option<u64>, model: &str) -> (Option<bool>, Option<u64>) {
        if let Some(supported) = self.cached(current, model) {
            return (Some(supported), None);
        }
        (
            None,
            current.filter(|_| self.audio_warm_in_flight.insert(model.to_owned())),
        )
    }

    pub(super) fn record(
        &mut self,
        current: Option<u64>,
        ticket: Option<u64>,
        model: &str,
        supported: Option<bool>,
    ) -> Option<bool> {
        self.sync(current);
        if current.is_none() || current != ticket {
            return None;
        }
        let supported = supported?;
        self.audio_input_support.insert(model.to_owned(), supported);
        Some(supported)
    }

    pub(super) fn complete_warm(
        &mut self,
        current: Option<u64>,
        ticket: u64,
        model: String,
        supported: Option<bool>,
    ) {
        self.sync(current);
        if current == Some(ticket) {
            self.audio_warm_in_flight.remove(&model);
            if let Some(supported) = supported {
                self.audio_input_support.entry(model).or_insert(supported);
            }
        }
    }
}

impl Actor {
    pub(super) fn record_start_audio(
        &mut self,
        ticket: Option<u64>,
        supported: Option<bool>,
    ) -> Option<bool> {
        let model = &self.dispatch.as_ref()?.settings.model_selection.model;
        self.audio.record(
            self.rejected.credential_ticket(&self.instance),
            ticket,
            model,
            supported,
        )
    }

    pub(super) fn prepare_steer_audio(
        &mut self,
        inputs: &[EngineInput],
        input: &mut Vec<UserInput>,
    ) -> Result<Option<(u64, String)>, String> {
        let Some(model) = self.owned.as_ref().and_then(|o| o.model.as_ref()) else {
            return Ok(None);
        };
        if !attachments::has_audio_candidate(inputs) {
            return Ok(None);
        }
        let (supported, warm) = self
            .audio
            .lookup(self.rejected.credential_ticket(&self.instance), model);
        if supported == Some(true) {
            attachments::append_codex_audio_inputs(
                &self.spec_thread,
                inputs,
                self.options.attachment_resolver.as_ref(),
                input,
            )?;
        }
        Ok(warm.map(|ticket| (ticket, model.clone())))
    }

    pub(super) fn warm_audio(&self, ticket: u64, model: String) {
        let conn = self.conn.clone();
        let internal = self.internal.clone();
        let redact = self.redact.clone();
        let deadline = Instant::now() + self.options.guard_list_timeout;
        tokio::spawn(async move {
            let supported =
                crate::probe::supports_audio_input(&conn, &redact, &model, deadline).await;
            let _ = internal.send(Internal::AudioSupportCached {
                ticket,
                model,
                supported,
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn audio_cache_discards_old_starts_and_warms_without_cancelling_new_warms() {
        let auth = Arc::new(crate::auth::Rejections::default());
        let ticket = || auth.credential_ticket("test");
        let old = ticket().unwrap();
        let mut cache = AudioCache::default();
        assert_eq!(
            cache.record(ticket(), Some(old), "yes", Some(true)),
            Some(true)
        );
        auth.ticket();
        assert_eq!(cache.lookup(ticket(), "yes"), (Some(true), None));
        assert_eq!(cache.lookup(ticket(), "unknown"), (None, Some(old)));
        assert_eq!(cache.lookup(ticket(), "unknown"), (None, None));
        let change = auth.begin_change("test");
        assert_eq!(cache.lookup(ticket(), "yes"), (None, None));
        change.finish(true);
        let new = ticket().unwrap();
        assert_ne!(old, new);
        assert_eq!(cache.record(ticket(), Some(old), "yes", Some(true)), None);
        assert_eq!(cache.lookup(ticket(), "yes"), (None, Some(new)));
        assert_eq!(cache.lookup(ticket(), "unknown"), (None, Some(new)));
        cache.complete_warm(ticket(), old, "unknown".into(), Some(true));
        assert_eq!(cache.lookup(ticket(), "unknown"), (None, None));
        cache.complete_warm(ticket(), new, "unknown".into(), Some(false));
        assert_eq!(cache.lookup(ticket(), "unknown"), (Some(false), None));
        cache.complete_warm(ticket(), new, "yes".into(), None);
        assert_eq!(cache.lookup(ticket(), "yes"), (None, Some(new)));
    }
}
