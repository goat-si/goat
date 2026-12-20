import Foundation

extension ThreadChromeDestinations {
    /// The thread chrome's destinations through the shell navigator. Each one exists only while its route has a
    /// registered screen, so a control appears the moment its lane registers the route (no dead buttons).
    ///
    /// Git's quick action, pull and default-branch confirmation come from the Git lane's `ThreadGitChromeBridge`
    /// (RN `ThreadGitControls.tsx:236-303`); View PR opens the in-app `.pullRequest` route once the chrome names
    /// the thread's project (`resolved(projectId:)`, RN `useOpenPullRequest`).
    /// Not routed here: host actions still without a client call (merge back, copy thread, follow, computer-use
    /// history), the Board service, and Search history (`HistorySearchSheet` route).
    @MainActor
    static func routed(
        through navigator: GoatNavigator,
        thread ref: GoatThreadRef,
        client: (any GoatCoreClientProtocol)? = nil,
        openFilesInspector: (() -> Void)? = nil,
        startNewTask: (() -> Void)?? = .none
    ) -> ThreadChromeDestinations {
        /// A control exists only while a screen draws its exact route (a partial registration may refuse it).
        func when(_ route: GoatRoute) -> (() -> Void)? {
            navigator.registry.canDraw(route) ? { navigator.navigate(route) } : nil
        }
        // RN: Terminal without an id shows the thread's running terminal (ThreadTerminalRouteScreen.tsx:123-137);
        // `.new` is that id-less route. "Open new terminal" allocates the next id (ThreadRouteScreen.tsx:854-870).
        let terminalOpen = navigator.registry.canDraw(.threadTerminal(ref, terminal: .new))
        let draft = GoatRoute.thread(.draft(GoatThreadDraft()))
        let git = client.map { ThreadGitChromeBridge.actions(for: ref, projectId: nil, navigator: navigator, client: $0) }
        let openChangeRequestInProject: ((String, String) -> Bool)? = client.flatMap { client in
            navigator.canOpen(.pullRequest) ? { url, projectId in
                let actions = ThreadGitChromeBridge.actions(for: ref, projectId: projectId, navigator: navigator, client: client)
                return actions.openChangeRequest?(url) ?? false
            } : nil
        }
        var destinations = ThreadChromeDestinations(
            openReview: when(.threadReview(ref)),
            openGitOverview: when(.gitOverview(ref)),
            // RN `openFiles`: the files inspector when the layout has one (iPad split view), else push Files
            // (`ThreadGitControls.tsx:305-313`). The shell passes `openFilesInspector` once it has that column.
            openFiles: openFilesInspector ?? when(.threadFiles(GoatFilesContext(ref))),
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
            pullBranch: git?.pullBranch,
            runGitAction: git?.runGitAction,
            confirmGitAction: git?.confirmGitAction,
            startNewTask: startNewTask ?? (
                navigator.registry.canDraw(draft)
                    ? { navigator.selectDetail(.thread(.draft(GoatThreadDraft()))) }
                    : nil
            ),
            openChangeRequestInProject: openChangeRequestInProject,
            // RN opens the linked thread on the machine the thread resolved to, going back when it is the page below
            // (`useOpenLinkedThread.ts:20-34`). Checked by name: drawing `.thread` builds the thread screen, which builds
            // these destinations again.
            openThread: navigator.canOpen(.thread) ? { threadId, environmentID in
                let machine = environmentID.isEmpty ? ref.environmentId : environmentID
                navigator.openLinkedThread(GoatThreadRef(environmentId: machine, threadId: threadId))
            } : nil
        )
        // RN floating control (ThreadDetailScreen.tsx:1632-1665). The live surfaces are checked by name, as their
        // own actions do (LiveSurfaceActions): drawing them claims a launch focus.
        let live = LiveSurfaceActions(thread: ref, navigator: navigator)
        destinations.gitActionsThread = ref
        // P17B-08: the header's View PR falls back to the browser as the Git sheet does (#6747).
        destinations.openChangeRequestWithFallback = client.map { client in
            { url, projectId, openExternalURL in
                let actions = ThreadGitChromeBridge.actions(
                    for: ref, projectId: projectId, navigator: navigator, client: client,
                    openExternalURL: { openExternalURL($0) }
                )
                return actions.openChangeRequest?(url) ?? false
            }
        }
        destinations.floating = ThreadFloatingControlDestinations(
            openDevicePreview: live.canOpenDevicePreview ? { environmentID in
                LiveSurfaceActions(thread: onMachine(ref, environmentID), navigator: navigator).openDevicePreview()
            } : nil,
            openBrowserPreview: live.canOpenBrowserPreview ? { environmentID in
                LiveSurfaceActions(thread: onMachine(ref, environmentID), navigator: navigator).openBrowserPreview()
            } : nil,
            openAgents: onResolvedMachine(ref, navigator: navigator) { .threadAgents($0) },
            openQueue: onResolvedMachine(ref, navigator: navigator) { .threadQueue($0) },
            openBackgroundWork: onResolvedMachine(ref, navigator: navigator) { .threadBackgroundWork($0) }
        )
        return destinations
    }

    /// A thread sheet opened on the machine the thread resolved to: the route that opened the thread may name none
    /// (RN passes the thread's own `environmentId`, `ThreadDetailScreen.tsx:1651-1657`).
    @MainActor
    private static func onResolvedMachine(
        _ ref: GoatThreadRef, navigator: GoatNavigator, route: @escaping (GoatThreadRef) -> GoatRoute
    ) -> ((String) -> Void)? {
        guard navigator.registry.canDraw(route(ref)) else { return nil }
        return { environmentID in
            navigator.navigate(route(onMachine(ref, environmentID)))
        }
    }

    /// The thread on the machine it resolved to; an empty resolution keeps the route's own machine.
    private static func onMachine(_ ref: GoatThreadRef, _ environmentID: String) -> GoatThreadRef {
        GoatThreadRef(environmentId: environmentID.isEmpty ? ref.environmentId : environmentID, threadId: ref.threadId)
    }
}
