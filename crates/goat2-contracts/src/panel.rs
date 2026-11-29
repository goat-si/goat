//! Right-panel surface kinds (Part 3).
//!
//! Source: GOAT v1 `apps/web/src/rightPanelStore.ts:21-31` (`RIGHT_PANEL_KINDS`) @ 916b5ccc1b2.
//! GOAT 2 adds `work-thread` (a bot's work thread as a tab) and `agents` (the Agents tab), PRD
//! `part3/stack.md` 2.9 and `part3/agents.md`. The tab list itself stays client state, as in v1.

crate::open_enum! {
    /// v1 `RightPanelKind`, plus GOAT 2 `work-thread` and `agents`.
    pub enum RightPanelKind => RightPanelKindKnown {
    Diff => "diff",
    Files => "files",
    File => "file",
    Preview => "preview",
    Device => "device",
    Terminal => "terminal",
    PullRequest => "pull-request",
    PullRequests => "pull-requests",
    SideChat => "side-chat",
    /// GOAT 2: a work thread a bot started, shown as one tab.
    WorkThread => "work-thread",
    /// GOAT 2: the Agents tab (every subagent and work thread of this thread).
    Agents => "agents",
    }
}
