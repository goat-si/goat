use super::*;

type Answer = dyn Fn(&ScreenTabRequest) -> Option<ScreenTabOutcome> + Send + Sync;

/// Records every request the relay sends and answers each with the script's outcome (None:
/// never answers).
pub struct FakeDesktop {
    pub seq: u64,
    pub sent: Arc<Mutex<Vec<(String, String, ScreenTabRequest)>>>,
}

pub const EPOCH: &str = "0123456789abcdef0123456789abcdef";

impl FakeDesktop {
    pub fn attach(
        relay: &Arc<TabRelay>,
        answer: impl Fn(&ScreenTabRequest) -> Option<ScreenTabOutcome> + Send + Sync + 'static,
    ) -> Self {
        let sent: Arc<Mutex<Vec<(String, String, ScreenTabRequest)>>> = Arc::default();
        let answer: Arc<Answer> = Arc::new(answer);
        let weak = Arc::downgrade(relay);
        let seq_cell = Arc::new(OnceLock::<u64>::new());
        let (log, seq_for_sink) = (sent.clone(), seq_cell.clone());
        // The sink runs under the relay's lock, like the real connection's queue: the
        // "socket writer" is a task that passes the gate first, as ws does.
        let sink: RelaySink = Arc::new(move |frame, gate: WriteGate| {
            let (log, answer, weak, seq) = (
                log.clone(),
                answer.clone(),
                weak.clone(),
                seq_for_sink.clone(),
            );
            tokio::spawn(async move {
                let mut frame = frame;
                if gate.admit(&mut frame).is_none() {
                    return;
                }
                let HostFrame::ScreenTabRequest {
                    id,
                    thread_key,
                    request,
                    budget_ms,
                    deadline_at_ms,
                    ..
                } = frame
                else {
                    return;
                };
                assert!(
                    budget_ms >= 1 && deadline_at_ms > 0,
                    "the gate stamps the budget"
                );
                log.lock().unwrap().push((
                    id.as_str().to_owned(),
                    thread_key.as_str().to_owned(),
                    request.clone(),
                ));
                if let (Some(outcome), Some(relay), Some(seq)) =
                    (answer(&request), weak.upgrade(), seq.get())
                {
                    relay.reply(*seq, &id, outcome);
                }
            });
            true
        });
        let seq = relay.attach(ScreenRelayEpoch::new(EPOCH).unwrap(), sink);
        seq_cell.set(seq).unwrap();
        Self { seq, sent }
    }

    pub fn requests(&self) -> Vec<(String, String, ScreenTabRequest)> {
        self.sent.lock().unwrap().clone()
    }
}

pub fn tab(thread_key: &str, tab_id: &str, generation: u64) -> ScreenTabRef {
    ScreenTabRef {
        thread_id: ThreadId::new(thread_key),
        tab_id: goat2_contracts::screen_relay::ScreenRelayTabId::new(tab_id).unwrap(),
        generation,
    }
}
