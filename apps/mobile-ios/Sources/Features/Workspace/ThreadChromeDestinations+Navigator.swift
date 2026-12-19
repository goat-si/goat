import Foundation

extension ThreadChromeDestinations {
    /// The thread chrome's destinations through the shell navigator. Each one exists only while its route has a
    /// registered screen, so a control appears the moment its lane registers the route (no dead buttons).
    ///
    /// Not routed here: actions that run on the host (git run, pull, merge back, copy thread, side chat, follow,
    /// computer-use history) and the Board, which wait on their client calls and lanes; `GitConfirm` carries no
    /// `confirmAction` param yet (RN `ThreadGitControls.tsx:279-283`); opening a PR by URL needs the PR lane's
    /// URL parser (RN `useOpenPullRequest`); Search history needs the `HistorySearchSheet` route.
    @MainActor
    static func routed(through navigator: GoatNavigator, thread ref: GoatThreadRef) -> ThreadChromeDestinations {
        /// A control exists only while a screen draws its exact route (a partial registration may refuse it).
        func when(_ route: GoatRoute) -> (() -> Void)? {
            navigator.registry.canDraw(route) ? { navigator.navigate(route) } : nil
        }
        // RN: Terminal without an id shows the thread's running terminal (ThreadTerminalRouteScreen.tsx:123-137);
        // `.new` is that id-less route. "Open new terminal" allocates the next id (ThreadRouteScreen.tsx:854-870).
        let terminalOpen = navigator.registry.canDraw(.threadTerminal(ref, terminal: .new))
        let draft = GoatRoute.thread(.draft(GoatThreadDraft()))
        return ThreadChromeDestinations(
            openReview: when(.threadReview(ref)),
            openGitOverview: when(.gitOverview(ref)),
            openFiles: when(.threadFiles(GoatFilesContext(ref))),
            openTerminal: terminalOpen ? { terminalID in
                navigator.navigate(.threadTerminal(ref, terminal: terminalID.map { .existing(terminalId: $0) } ?? .new))
            } : nil,
            openNewTerminal: terminalOpen ? { listed in
                let id = nextOpenTerminalId(listed: listed, active: nil)
                navigator.navigate(.threadTerminal(ref, terminal: .existing(terminalId: id)))
            } : nil,
            runProjectScript: terminalOpen ? { scriptID in
                navigator.navigate(.threadTerminal(ref, terminal: .projectScript(scriptId: scriptID)))
            } : nil,
            startNewTask: navigator.registry.canDraw(draft)
                ? { navigator.selectDetail(.thread(.draft(GoatThreadDraft()))) }
                : nil
        )
    }
}
