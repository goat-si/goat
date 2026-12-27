//! What other threads, and people in the live view, did to an app since a thread last looked at it.
//!
//! Every input to a process gets the next number, and every read keeps the number it was taken at. A
//! reference is old once somebody else's input to that process has a higher number. A thread's own
//! input never makes its own reads old.

use std::collections::HashMap;

use super::*;

const MAX_READS: usize = 4096;

/// Whose input went to an app.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum InputSource {
    Thread(ThreadId),
    /// A person using the live view, which runs under the agent's own thread.
    Person,
}

/// What one thread last saw of one window.
#[derive(Debug, Default, Clone)]
struct Seen {
    tree: Option<u64>,
    picture: Option<u64>,
    /// The points of the last findText, which it measured on a picture of its own.
    found: Option<(u64, Vec<(f64, f64)>)>,
}

/// The kind of a read, for what it makes usable again.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum SeenRead {
    /// A new read of the whole window.
    Tree,
    /// A read of a part of the window. It says nothing about the rest, so it renews nothing.
    PartOfTree,
    /// A new picture, with its region unless it was only for looking.
    Picture(Option<String>),
    /// findText's points.
    Found(Vec<(f64, f64)>),
}

#[derive(Debug, Default)]
pub(super) struct ForeignInputs {
    count: u64,
    /// Each process's last input, by who sent it.
    last: HashMap<u64, HashMap<InputSource, u64>>,
    seen: HashMap<(ThreadId, u64, u64), Seen>,
}

impl ForeignInputs {
    pub(super) fn note_input(&mut self, pid: u64, source: InputSource) {
        self.count += 1;
        self.last.entry(pid).or_default().insert(source, self.count);
    }

    fn last_by_others(&self, thread: &ThreadId, pid: u64) -> u64 {
        self.last
            .get(&pid)
            .into_iter()
            .flatten()
            .filter(|(source, _)| !matches!(source, InputSource::Thread(t) if t == thread))
            .map(|(_, at)| *at)
            .max()
            .unwrap_or(0)
    }

    /// Records a finished read of the window `bound` now shows.
    pub(super) fn note_read(&mut self, thread: &ThreadId, bound: &mut BoundWindow, read: SeenRead) {
        let now = self.count;
        match &read {
            SeenRead::Tree => bound.tree_seen_at = Some(now),
            SeenRead::PartOfTree => {
                bound.tree_seen_at.get_or_insert(now);
            }
            SeenRead::Picture(Some(region)) => {
                bound.pictures_seen_at.insert(region.clone(), now);
            }
            SeenRead::Picture(None) | SeenRead::Found(_) => {}
        }
        self.note_window(thread, bound.pid, bound.window_id, read);
    }

    fn note_window(&mut self, thread: &ThreadId, pid: u64, window: u64, read: SeenRead) {
        let now = self.count;
        let key = (thread.clone(), pid, window);
        if self.seen.len() >= MAX_READS && !self.seen.contains_key(&key) {
            // The longest unseen window goes first.
            let oldest = self
                .seen
                .iter()
                .min_by_key(|(_, seen)| seen.tree.max(seen.picture))
                .map(|(key, _)| key.clone());
            if let Some(oldest) = oldest {
                self.seen.remove(&oldest);
            }
        }
        let seen = self.seen.entry(key).or_default();
        match read {
            SeenRead::Tree => seen.tree = Some(now),
            SeenRead::PartOfTree => {
                seen.tree.get_or_insert(now);
            }
            SeenRead::Picture(_) => seen.picture = Some(now),
            SeenRead::Found(points) => seen.found = Some((now, points)),
        }
    }

    /// Refuses an input that relies on what the thread saw before somebody else's input.
    #[allow(
        clippy::result_large_err,
        reason = "the engine's own refusal type, returned as it is by every caller"
    )]
    pub(super) fn check(
        &self,
        thread: &ThreadId,
        bound: &BoundWindow,
        tool: &str,
        args: &Map<String, Value>,
    ) -> Result<(), AppError> {
        if tool == "bring_to_front" {
            return Ok(());
        }
        let others = self.last_by_others(thread, bound.pid);
        let old = |seen: Option<u64>| seen.is_some_and(|at| at < others);
        let seen = self.seen.get(&(thread.clone(), bound.pid, bound.window_id));
        let stale = match relies_on(args) {
            Reliance::Element => old(bound.tree_seen_at),
            // The thread may have the point from an earlier binding of this window.
            Reliance::WindowPoint(point) => {
                let found = point.is_some_and(|point| {
                    seen.and_then(|seen| seen.found.as_ref())
                        .is_some_and(|(at, points)| *at >= others && points.contains(&point))
                });
                !found && (old(bound.tree_seen_at) || old(seen.and_then(|seen| seen.tree)))
            }
            Reliance::Picture(region) => {
                let latest = bound.latest_screenshot.as_ref();
                let region = region.or_else(|| latest.map(|shot| shot.region_id.as_str()));
                old(region.and_then(|region| bound.pictures_seen_at.get(region).copied()))
            }
            // What has the focus, or is selected, shows in either.
            Reliance::Focus => seen.is_some_and(|seen| old(seen.tree.max(seen.picture))),
        };
        if stale {
            return Err(not_sent(
                "stale_reference",
                "Another thread or a person used this app after this thread last looked at it; nothing was sent.",
                "Call observe() and use its references, or screenshot() for [x, y] pixels. A query is not enough.",
            ));
        }
        Ok(())
    }
}

/// What an input goes by.
enum Reliance<'a> {
    /// An element of the binding's last tree.
    Element,
    /// A point in the window's own coordinates, given here when there is just one.
    WindowPoint(Option<(f64, f64)>),
    /// Pixels of this region's picture, or of the latest one.
    Picture(Option<&'a str>),
    /// Whatever has the focus or is selected.
    Focus,
}

fn relies_on(args: &Map<String, Value>) -> Reliance<'_> {
    if args.contains_key("elementRef") {
        return Reliance::Element;
    }
    let record = |key: &str| args.get(key).and_then(Value::as_object);
    let in_window = |map: &Map<String, Value>| {
        map.get("coordinate_space").and_then(Value::as_str) == Some("window_points")
    };
    let point = record("point");
    let ends: Vec<_> = ["fromEnd", "toEnd"]
        .into_iter()
        .filter_map(record)
        .collect();
    if !ends.is_empty() && ends.iter().all(|end| end.contains_key("elementRef")) {
        return Reliance::Element;
    }
    if in_window(args)
        || point.is_some_and(in_window)
        || ends
            .iter()
            .any(|end| end.contains_key("elementRef") || in_window(end))
    {
        let at = point.unwrap_or(args);
        let number = |key: &str| at.get(key).and_then(Value::as_f64);
        return Reliance::WindowPoint(number("x").zip(number("y")));
    }
    if point.is_some()
        || !ends.is_empty()
        || ["x", "y", "from_x", "from_y", "to_x", "to_y"]
            .iter()
            .any(|key| args.contains_key(*key))
    {
        return Reliance::Picture(args.get("regionId").and_then(Value::as_str));
    }
    Reliance::Focus
}

/// The window points of a findText answer.
pub(super) fn found_points(reply: &Value) -> Vec<(f64, f64)> {
    reply
        .get("matches")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|found| {
            let at = found.get("target")?.get("window")?;
            Some((at.get(0)?.as_f64()?, at.get(1)?.as_f64()?))
        })
        .collect()
}

impl Inner {
    /// Records a finished read of the window the call's binding shows now, which can be a sheet of
    /// the window it named or the window under it, and for the window it named.
    pub(super) fn note_seen(&mut self, ctx: &AppCallCtx, read: SeenRead) {
        if let Some(bound) = CuaAppEngine::bound_key(ctx).and_then(|key| self.bound.get_mut(&key)) {
            let asked = ctx.binding.map(|binding| binding.window_id);
            if let Some(asked) = asked.filter(|asked| *asked != bound.window_id) {
                self.foreign
                    .note_window(&ctx.thread, bound.pid, asked, read.clone());
            }
            self.foreign.note_read(&ctx.thread, bound, read);
        }
    }
}
