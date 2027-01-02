use super::super::chrome_authorizer::ChromeAuthContext;
use goat2_contracts::{BrowserEngine, EngineChoice};
use std::collections::{BTreeMap, HashMap};

/// Most tabs and threads remembered; the least recently used are forgotten first.
const MAX_TRACKED: usize = 4096;

#[derive(Clone)]
pub(super) struct TabRoute {
    pub(super) engine: BrowserEngine,
    pub(super) choice: EngineChoice,
    pub(super) seq: u64,
    pub(super) chrome_auth: Option<ChromeAuthContext>,
}

#[derive(Default)]
pub(super) struct RouteState {
    /// Bumped by every recorded choice.
    pub(super) seq: u64,
    /// (thread key, tab id) -> the engine that opened the tab.
    pub(super) tabs: HashMap<(String, String), TabRoute>,
    /// Thread key -> the last choice and its seq.
    pub(super) threads: HashMap<String, (u64, EngineChoice)>,
}

impl RouteState {
    fn next(&mut self) -> u64 {
        self.seq += 1;
        self.seq
    }

    pub(super) fn record_thread(&mut self, thread_key: &str, choice: EngineChoice) {
        let seq = self.next();
        self.threads.insert(thread_key.to_owned(), (seq, choice));
        if self.threads.len() > MAX_TRACKED
            && let Some(oldest) = self
                .threads
                .iter()
                .min_by_key(|(_, (seq, _))| *seq)
                .map(|(key, _)| key.clone())
        {
            self.threads.remove(&oldest);
        }
    }

    /// Past [MAX_TRACKED] only GOAT browser bindings are forgotten: losing an external one would
    /// send that tab's next call to GOAT browser.
    pub(super) fn record_tab(
        &mut self,
        key: (String, String),
        engine: BrowserEngine,
        choice: EngineChoice,
    ) {
        let seq = self.next();
        self.tabs.insert(
            key,
            TabRoute {
                engine,
                choice,
                seq,
                chrome_auth: None,
            },
        );
        if self.tabs.len() > MAX_TRACKED
            && let Some(oldest) = self
                .tabs
                .iter()
                .filter(|(_, route)| route.engine == BrowserEngine::Builtin)
                .min_by_key(|(_, route)| route.seq)
                .map(|(key, _)| key.clone())
        {
            self.tabs.remove(&oldest);
        }
    }

    /// The thread's tabs in an external engine, keyed by internal dispatch engine, recording each
    /// tab's user-facing (`shown`) engine from its `choice`.
    pub(super) fn external_tabs(
        &self,
        thread_key: &str,
    ) -> BTreeMap<String, (BrowserEngine, BTreeMap<String, BrowserEngine>)> {
        let mut held = BTreeMap::new();
        for ((thread, tab_id), route) in &self.tabs {
            if thread == thread_key && route.engine != BrowserEngine::Builtin {
                held.entry(route.engine.as_str().to_owned())
                    .or_insert_with(|| (route.engine.clone(), BTreeMap::new()))
                    .1
                    .insert(tab_id.clone(), route.choice.engine.clone());
            }
        }
        held
    }
}
