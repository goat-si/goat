//! Which lines of one thread this phone received, and which are missing.
//!
//! The number on a thread's card does not count: a card names lines that are still on the computer.

use super::SeqRange;

/// One thread's lines as they arrive. Replace it with a default value when the thread is forgotten.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ThreadCoverage {
    epoch: Option<String>,
    newest: u64,
    gap: Option<SeqRange>,
    /// A subscription without a position started, and its first line has not arrived.
    awaits_replay: bool,
    /// The page was read from this phone, and nothing has shown since that its log is still the one on the host.
    is_only_saved: bool,
    /// The lines come from a page an older app version saved without naming its log, and the host has not sent a page since.
    is_unproven: bool,
}

/// Where a newest page comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageSource {
    /// Saved on this phone.
    Saved,
    /// The first page the host sent since a saved one, whose numbers can come from a log that is gone.
    FirstFromHost,
    /// A later page of the host.
    LaterFromHost,
}

/// What a batch of lines means for the thread.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Received {
    /// The newest line before this batch. Starts and ends of turns up to here only complete what is known about them.
    pub known_before: u64,
    /// The first lines of a replay follow what was there. Append them.
    pub joins_page: bool,
    /// The first lines of a replay, while only a saved page is there. The log can be another one by now, so join them as a
    /// newest page ([super::join::join_newest]). Appended, they would leave lines of the old log below new ones.
    pub joins_as_page: bool,
    /// Lines this batch left out. Request them, newest first.
    pub gap: Option<SeqRange>,
}

/// Where a subscription can continue: every line up to `seq` is here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResumePoint {
    pub epoch: String,
    pub seq: u64,
}

impl ThreadCoverage {
    pub fn newest(&self) -> u64 {
        self.newest
    }

    pub fn gap(&self) -> Option<SeqRange> {
        self.gap
    }

    /// The newest line with nothing missing before it.
    pub fn newest_joined(&self) -> u64 {
        self.gap.map_or(self.newest, |gap| gap.from - 1)
    }

    /// The position to subscribe with. `None` while it is not certain which log the lines are from: the host then has to
    /// send a window.
    pub fn resume_point(&self) -> Option<ResumePoint> {
        let seq = self.newest_joined();
        let epoch = self
            .epoch
            .clone()
            .filter(|_| seq > 0 && !self.is_unproven)?;
        Some(ResumePoint { epoch, seq })
    }

    /// A newest page arrived or was read from this phone. `lines` is what that page holds, without the lines it was joined
    /// with. It closes a gap as far as it reaches back over it. When it replaced what was shown before, call
    /// [ThreadCoverage::dropped_older_lines] too.
    pub fn page(&mut self, epoch: Option<&str>, lines: Option<SeqRange>, source: PageSource) {
        let is_new_log = self.enter(epoch);
        self.is_only_saved = source == PageSource::Saved;
        if self.is_only_saved {
            self.gap = None;
        } else if let Some(lines) = lines {
            self.filled(lines);
        }
        match source {
            PageSource::Saved => self.is_unproven = epoch.is_none(),
            PageSource::FirstFromHost => self.is_unproven = false,
            PageSource::LaterFromHost => {}
        }
        let Some(SeqRange { to: newest, .. }) = lines else {
            return;
        };
        self.newest = if source == PageSource::FirstFromHost || is_new_log {
            newest
        } else {
            self.newest.max(newest)
        };
    }

    /// A subscription starts. Without a position the host sends the newest window that fits and does not say what it left
    /// out, so its first line is compared with the page. With one it reports the gap itself.
    pub fn subscribed(&mut self, has_position: bool) {
        self.awaits_replay = !has_position;
    }

    /// Takes the range of live or replayed lines.
    pub fn received(&mut self, lines: SeqRange) -> Received {
        let known_before = self.newest;
        let is_first_replay = std::mem::take(&mut self.awaits_replay) && known_before > 0;
        let gap = is_first_replay
            .then(|| SeqRange::new(known_before.saturating_add(1), lines.from.saturating_sub(1)))
            .flatten()
            .map(|new| self.with_open_gap(new));
        if gap.is_some() {
            self.gap = gap;
        }
        self.newest = known_before.max(lines.to);
        Received {
            known_before,
            joins_page: is_first_replay && gap.is_none() && !self.is_only_saved,
            joins_as_page: is_first_replay && self.is_only_saved,
            gap,
        }
    }

    /// The replay ended at `newest`. `gap` is the host's `replayGap`. The host names the log here, also when it is an older
    /// version that does not name it on pages.
    pub fn caught_up(&mut self, epoch: &str, newest: u64, gap: Option<SeqRange>) {
        self.awaits_replay = false;
        let was_named = self.epoch.is_some();
        let is_new_log = self.enter(Some(epoch));
        if was_named {
            self.is_only_saved = false;
        }
        // Numbers past the end of the log were counted in another one.
        self.newest = if was_named && !is_new_log {
            self.newest.max(newest)
        } else {
            newest
        };
        if let Some(new) = gap {
            self.gap = Some(self.with_open_gap(new));
        }
    }

    /// A second gap opens above lines that are still missing: everything from the first one on is.
    fn with_open_gap(&self, new: SeqRange) -> SeqRange {
        let from = self.gap.map_or(new.from, |open| open.from.min(new.from));
        SeqRange { from, to: new.to }
    }

    /// A part of the gap arrived. Parts come newest first, so one closes the gap from its end. A part that does not reach
    /// the end changes nothing. Returns what is still missing.
    pub fn filled(&mut self, part: SeqRange) -> Option<SeqRange> {
        if let Some(gap) = self.gap
            && part.to >= gap.to
        {
            self.gap = SeqRange::new(gap.from, gap.to.min(part.from.saturating_sub(1)));
        }
        self.gap
    }

    /// Nothing below the gap is shown any more, so nothing is missing between the lines that are.
    pub fn dropped_older_lines(&mut self) {
        self.gap = None;
    }

    /// Notes the log the next numbers count in. True when it is another one, which forgets everything about the old log.
    fn enter(&mut self, epoch: Option<&str>) -> bool {
        let Some(epoch) = epoch else {
            return false;
        };
        let is_new = self.epoch.as_deref().is_some_and(|known| known != epoch);
        if is_new {
            *self = ThreadCoverage {
                awaits_replay: self.awaits_replay,
                ..Self::default()
            };
        }
        self.epoch = Some(epoch.to_owned());
        is_new
    }
}
