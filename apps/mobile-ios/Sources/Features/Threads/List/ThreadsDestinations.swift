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
    /// RN `onNewThreadOnBranch`: a draft on the thread's branch (its name is the second argument).
    public var newThreadOnBranch: (@MainActor (ThreadSummary, String) async throws -> Void)?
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
        newThreadOnBranch: (@MainActor (ThreadSummary, String) async throws -> Void)? = nil,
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
    /// `viewModel` is the tab's: Arrange threads opens over it, so without one the action is hidden.
    @MainActor
    public static func workspaceDefaults(
        _ workspace: WorkspaceViewModel, viewModel: ThreadsViewModel? = nil, draftStore: NewTaskDraftStore = .live
    ) -> ThreadsTabDestinations {
        let navigator = workspace.navigator
        // RN empty-state New thread delegates to handleStartNewTask (`HomeScreen.tsx:987`,
        // `AdaptiveWorkspaceLayout.tsx:504-566`), gated on `workspace.canStartNewTask`.
        let newThread: (@MainActor () -> Void)?
        if workspace.canStartNewTask {
            newThread = { [weak workspace] in workspace?.startNewTask() }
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
        // RN `handleNewThreadOnBranch` (`HomeRouteScreen.tsx:144-157`): the draft carries the branch it starts on. It
        // goes into the store the New thread screen reads, which keeps a record that already exists.
        var newThreadOnBranch: (@MainActor (ThreadSummary, String) async throws -> Void)?
        if navigator.registry.canDraw(.thread(.draft(GoatThreadDraft()))) {
            newThreadOnBranch = { [weak workspace] thread, branch in
                guard let workspace, let folder = ThreadBranchDraft.projectFolder(of: thread) else { return }
                let selection = try await ThreadBranchDraft.workspace(
                    branch: branch, folder: folder, environmentID: thread.machineID, client: workspace.client
                )
                let draftID = UUID().uuidString.lowercased()
                draftStore.update(draftID) { record in
                    record.environmentId = thread.machineID
                    record.projectId = thread.projectID
                    record.workspace = selection
                }
                let opened = workspace.navigator.selectDetail(.thread(.draft(GoatThreadDraft(
                    requestId: draftID, environmentId: thread.machineID, projectId: thread.projectID,
                    defaultMachine: false, extras: ["draftId": draftID]
                ))))
                if !opened { draftStore.remove(draftID) }
            }
        }
        var arrangeThreads: (@MainActor () -> Void)?
        if let viewModel {
            arrangeThreads = { [weak viewModel] in viewModel?.groupsAndAttention.isArrangePresented = true }
        }
        return ThreadsTabDestinations(
            newThread: newThread,
            newTerminal: workspace.newTerminalAction,
            openTerminal: openTerminal,
            newThreadOnBranch: newThreadOnBranch,
            arrangeThreads: arrangeThreads,
            openMachines: { workspace.isMachinePickerPresented = true },
            addConnection: addConnection,
            canOpenRoute: { navigator.canOpen($0) },
            openRoute: { _ = navigator.navigate($0) }
        )
    }
}
