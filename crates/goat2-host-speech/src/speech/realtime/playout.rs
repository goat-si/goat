//! Output identity outlives both transcript retention and provider completion.
//! Only the owning recorder changes this state.
use std::collections::{HashSet, VecDeque};

use goat2_contracts::{
    LiveV2Code, LiveV2Generation, LiveV2Id, LiveV2Op, LiveV2OutputPhase, LiveV2Playback,
};

// Never recycle an old response as fresh output after history eviction. At the
// epoch limit a new response needs a fresh session.
const MAX_OUTPUT_KEYS: usize = 4096;
const RECENT_GENERATIONS: usize = 64;

#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) enum Source {
    Response(LiveV2Id),
    Item(LiveV2Id),
    Flat,
}

impl Source {
    pub(super) fn new(item: Option<&LiveV2Id>, response: Option<&LiveV2Id>) -> Self {
        match (response, item) {
            (Some(id), _) => Self::Response(id.clone()),
            (_, Some(id)) => Self::Item(id.clone()),
            _ => Self::Flat,
        }
    }
}

#[derive(Default)]
pub(super) struct Playout {
    seen: HashSet<Source>,
    recent: VecDeque<LiveV2Generation>,
    source: Option<Source>,
    heard_ms: Option<u32>,
    ended: bool,
    flat_quarantine: bool,
}

impl Playout {
    pub(super) fn generations(&self) -> Vec<LiveV2Generation> {
        self.recent.iter().cloned().collect()
    }

    pub(super) fn current(&self) -> Option<&LiveV2Generation> {
        self.recent.back().filter(|g| !g.cut)
    }

    pub(super) fn phase(&self) -> (Option<LiveV2Id>, LiveV2OutputPhase) {
        use LiveV2OutputPhase::*;
        let Some(last) = self.recent.back() else {
            return (None, Idle);
        };
        let output = if last.cut {
            Cut
        } else if self.ended {
            Idle
        } else {
            Playing
        };
        (Some(last.output_generation.clone()), output)
    }

    /// None is a rejected tail, Some(false) reuses the generation. A flat
    /// final after a cut acknowledges the boundary but has no publishable text.
    pub(super) fn accept(
        &mut self,
        source: Source,
        op: Option<LiveV2Op>,
        turn_id: &LiveV2Id,
        generation: LiveV2Id,
    ) -> Result<Option<bool>, LiveV2Code> {
        let flat = source == Source::Flat;
        let boundary = flat && matches!(op, Some(LiveV2Op::Final | LiveV2Op::Discard));
        if flat && self.flat_quarantine {
            self.flat_quarantine = !boundary;
            return Ok(None);
        }
        if self.source.as_ref() == Some(&source) && !(flat && self.ended) {
            if self.current().is_none() {
                return Ok(None);
            }
            if self.ended {
                // A further WebRTC part can share the response. The recorder
                // rejects replays of old item IDs before this point.
                if op.is_some() && matches!(source, Source::Response(_)) {
                    self.ended = false;
                    return Ok(Some(true));
                }
                return Ok((op == Some(LiveV2Op::Final)).then_some(false));
            }
            return Ok(Some(false));
        }
        if !flat {
            if self.seen.contains(&source) {
                return Ok(None);
            }
            if self.seen.len() == MAX_OUTPUT_KEYS {
                return Err(LiveV2Code::Limit);
            }
            self.seen.insert(source.clone());
        }
        self.source = Some(source);
        self.ended = false;
        self.heard_ms = None;
        if self.recent.len() == RECENT_GENERATIONS {
            self.recent.pop_front();
        }
        self.recent.push_back(LiveV2Generation {
            turn_id: turn_id.clone(),
            output_generation: generation,
            cut: false,
        });
        Ok(Some(true))
    }

    pub(super) fn playback(&mut self, feedback: LiveV2Playback) {
        if self
            .current()
            .is_some_and(|g| g.output_generation == feedback.output_generation)
        {
            self.heard_ms = Some(self.heard_ms.unwrap_or_default().max(feedback.heard_ms));
        }
    }

    pub(super) fn cut(&mut self, expected: Option<&LiveV2Id>) -> Option<(LiveV2Id, Option<u32>)> {
        let last = self.recent.back_mut()?;
        if last.cut || expected.is_some_and(|id| *id != last.output_generation) {
            return None;
        }
        last.cut = true;
        if self.source == Some(Source::Flat) && !self.ended {
            self.flat_quarantine = true;
            self.ended = true;
        }
        Some((last.output_generation.clone(), self.heard_ms))
    }

    // The device can still have queued samples, so keep the generation
    // addressable for feedback and interruption until its successor arrives.
    pub(super) fn end(&mut self) {
        self.ended = true;
        self.flat_quarantine = false;
    }

    pub(super) fn finish_flat(&mut self) {
        self.flat_quarantine = false;
        if self.source == Some(Source::Flat) {
            self.ended = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(s: &str) -> LiveV2Id {
        LiveV2Id::new(s).unwrap()
    }

    #[test]
    fn provider_completion_still_allows_a_device_cut_and_only_matching_feedback() {
        let mut output = Playout::default();
        let source = Source::Response(id("r"));
        assert_eq!(
            output.accept(source.clone(), None, &id("t"), id("g")),
            Ok(Some(true))
        );
        output.end();
        for (generation, heard_ms) in [("g", 0), ("g", 17), ("g", 2), ("other", 500)] {
            output.playback(LiveV2Playback {
                output_generation: id(generation),
                heard_ms,
            });
        }
        assert_eq!(output.cut(Some(&id("other"))), None);
        assert_eq!(output.cut(None), Some((id("g"), Some(17))));
        assert_eq!(output.cut(None), None);
        assert_eq!(output.accept(source, None, &id("t"), id("next")), Ok(None));
        assert_eq!(output.phase(), (Some(id("g")), LiveV2OutputPhase::Cut));
    }

    #[test]
    fn retired_sources_stay_retired_after_the_snapshot_window_rotates() {
        let mut output = Playout::default();
        for i in 0..=RECENT_GENERATIONS {
            let name = id(&i.to_string());
            let key = Source::Response(name.clone());
            assert_eq!(output.accept(key, None, &id("t"), name), Ok(Some(true)));
            if i == 0 {
                assert_eq!(output.cut(None), Some((id("0"), None)));
            }
        }
        assert_eq!(output.generations().len(), RECENT_GENERATIONS);
        assert_eq!(
            output.accept(Source::Response(id("0")), None, &id("t"), id("x")),
            Ok(None)
        );
        assert_eq!(
            output.accept(
                Source::Item(id("0")),
                Some(LiveV2Op::Append),
                &id("t"),
                id("y")
            ),
            Ok(Some(true))
        );
    }
}
