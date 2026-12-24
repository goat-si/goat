//! The summary line of a group, as parts the apps translate and format.

/// How many threads a group has, as the host counts them. In a thread group a thread that needs the person is not also
/// running. In a job it can be both.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GroupCounts {
    pub total: u64,
    pub running: u64,
    pub needs_you: u64,
    pub unread: u64,
}

/// What the group belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GroupKind {
    /// Threads started by a coordinator thread.
    Threads,
    /// Threads of a job that an external client started.
    Job,
}

/// One part of the line, in the order it is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SummaryPart {
    Threads(u64),
    NeedsYou(u64),
    Running(u64),
    Unread(u64),
    Job,
}

/// The parts of a group's line: the total, then each count that is not zero, then the job label.
/// Empty when a thread group has no threads, so no row is drawn for it.
pub fn group_summary(kind: GroupKind, counts: GroupCounts) -> Vec<SummaryPart> {
    if kind == GroupKind::Threads && counts.total == 0 {
        return Vec::new();
    }
    let mut parts = vec![SummaryPart::Threads(counts.total)];
    if counts.needs_you > 0 {
        parts.push(SummaryPart::NeedsYou(counts.needs_you));
    }
    if counts.running > 0 {
        parts.push(SummaryPart::Running(counts.running));
    }
    if counts.unread > 0 {
        parts.push(SummaryPart::Unread(counts.unread));
    }
    if kind == GroupKind::Job {
        parts.push(SummaryPart::Job);
    }
    parts
}
