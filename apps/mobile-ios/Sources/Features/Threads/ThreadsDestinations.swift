import Foundation

/// Screens the Threads tab opens that other lanes own, through the shell's `GoatNavigator`. A destination whose
/// route no screen draws yet is nil, and nil hides the control that would open it.
public struct ThreadsTabDestinations {
    /// RN dock and empty-state New thread: push the new-thread draft (`AdaptiveWorkspaceLayout.tsx:547-566`).
    public var newThread: (@MainActor () -> Void)?
    /// RN `NewTerminalSheet` from the roster and the dock (`WorkspaceRootScreen.tsx:271-274`).
    public var newTerminal: (@MainActor () -> Void)?
    /// RN `openTerminalInThread`: push `ThreadTerminal` (`ThreadsTerminalsView.tsx:350-358`).
    public var openTerminal: (@MainActor (TerminalSessionItem) -> Void)?
    /// RN `onNewThreadOnBranch`: a draft on the thread's branch.
    public var newThreadOnBranch: (@MainActor (ThreadSummary) -> Void)?
    /// RN `threadArrangementOpenAtom`: the Arrange threads sheet.
    public var arrangeThreads: (@MainActor () -> Void)?
    /// RN machine pill: the Machines form sheet (`ThreadListFilters.tsx:356-368,458-471`).
    public var openMachines: @MainActor () -> Void
    /// RN `onAddConnection`: Settings › Add Environment ("Scan QR code", "Change hub").
    public var addConnection: (@MainActor () -> Void)?
    /// Whether a registered screen draws a route (the shell navigator's `canOpen`), and opening it. The row's pull
    /// request badge shows only when its route can open.
    public var canOpenRoute: @MainActor (GoatRouteName) -> Bool
    public var openRoute: @MainActor (GoatRoute) -> Void

    public init(
        newThread: (@MainActor () -> Void)? = nil,
        newTerminal: (@MainActor () -> Void)? = nil,
        openTerminal: (@MainActor (TerminalSessionItem) -> Void)? = nil,
        newThreadOnBranch: (@MainActor (ThreadSummary) -> Void)? = nil,
        arrangeThreads: (@MainActor () -> Void)? = nil,
        openMachines: @escaping @MainActor () -> Void,
        addConnection: (@MainActor () -> Void)? = nil,
        canOpenRoute: @escaping @MainActor (GoatRouteName) -> Bool = { _ in false },
        openRoute: @escaping @MainActor (GoatRoute) -> Void = { _ in }
    ) {
        self.newThread = newThread
        self.newTerminal = newTerminal
        self.openTerminal = openTerminal
        self.newThreadOnBranch = newThreadOnBranch
        self.arrangeThreads = arrangeThreads
        self.openMachines = openMachines
        self.addConnection = addConnection
        self.canOpenRoute = canOpenRoute
        self.openRoute = openRoute
    }

    /// The workspace's navigator routes (RN `Stack.tsx`), each offered only once a registered screen draws it.
    /// The machine pill keeps the workspace machine picker until the Machines lane registers its sheet.
    @MainActor
    public static func workspaceDefaults(_ workspace: WorkspaceViewModel) -> ThreadsTabDestinations {
        let navigator = workspace.navigator
        let draft = GoatRoute.thread(.draft(GoatThreadDraft()))
        // RN pushes the draft, or Choose project when no project can be chosen (`AdaptiveWorkspaceLayout.tsx:547-566`).
        let newThread: (@MainActor () -> Void)?
        if navigator.registry.canDraw(draft) {
            newThread = { _ = navigator.navigate(.thread(.draft(GoatThreadDraft()))) }
        } else if navigator.canOpen(.newTaskProject) {
            newThread = { _ = navigator.navigate(.newTaskProject(defaultMachine: true)) }
        } else {
            newThread = nil
        }
        var openTerminal: (@MainActor (TerminalSessionItem) -> Void)?
        if navigator.canOpen(.threadTerminal) {
            openTerminal = { (session: TerminalSessionItem) in
                let ref = GoatThreadRef(environmentId: session.environmentID, threadId: session.threadID)
                _ = navigator.navigate(.threadTerminal(ref, terminal: .existing(terminalId: session.sessionID)))
            }
        }
        // RN "Scan QR code" / "Change hub" open Settings › Add Environment (`HomeScreen.tsx:841-845`); until that
        // route is registered the action is hidden, never replaced by another screen.
        var addConnection: (@MainActor () -> Void)?
        if let addEnvironment = GoatRoute.settingsPageRoute(.settingsEnvironmentNew),
           navigator.canOpen(.settingsEnvironmentNew) {
            addConnection = { _ = navigator.openSettings(addEnvironment) }
        }
        return ThreadsTabDestinations(
            newThread: newThread,
            newTerminal: workspace.newTerminalAction,
            openTerminal: openTerminal,
            openMachines: { workspace.isMachinePickerPresented = true },
            addConnection: addConnection,
            canOpenRoute: { navigator.canOpen($0) },
            openRoute: { _ = navigator.navigate($0) }
        )
    }
}
