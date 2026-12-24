import SwiftUI

/// One draft view model per draft id, so a draft keeps its state while its pickers and settings are pushed over
/// it (plan R2-4: the draft screen lane owns this cache, the flow store keeps records only).
@MainActor
final class NewTaskDraftModelCache {
    let flow: NewTaskFlowStore
    var onOpenThread: @MainActor (GoatThreadRef) -> Void = { _ in }
    /// The New thread destination, for drafts opened without a machine and project.
    var initialDestination: (@MainActor () -> GoatRoute)?
    private var models: [String: NewTaskDraftViewModel] = [:]

    init(flow: NewTaskFlowStore) {
        self.flow = flow
    }

    /// A started task opens as an existing thread, under the ID the thread list gives it. That ID names the computer: the
    /// header, Board and history get nothing else, and would ask whichever computer is the active one.
    func openThreads(on client: any GoatCoreClientProtocol, with open: @escaping @MainActor (GoatRoute) -> Void) {
        onOpenThread = { ref in
            let threadID = ThreadChromeDestinations.resolvedClientThreadID(ref: ref, client: client)
            open(.thread(.existing(GoatThreadRef(environmentId: ref.environmentId, threadId: threadID))))
        }
    }

    /// Makes the route's draft the active one and returns its view model. A new draft opened without a machine
    /// and project takes the New thread destination (RN `use-initial-new-task-project.ts`), and a `prompt` param
    /// (Work on PR, links) becomes its text; a draft seen before keeps what the person typed.
    func model(for route: GoatThreadDraft) -> NewTaskDraftViewModel {
        var draft = route
        let isNew = flow.store.record(NewTaskFlowStore.draftID(for: draft)) == nil
        if isNew, draft.environmentId == nil, draft.projectId == nil,
           case .thread(.draft(let initial))? = initialDestination?() {
            draft.environmentId = initial.environmentId
            draft.projectId = initial.projectId
        }
        let draftId = flow.activate(draft)
        if isNew, let prompt = draft.extras["prompt"], !prompt.isEmpty {
            flow.store.update(draftId) { $0.text = prompt }
        }
        if isNew, let number = draft.extras["pullRequestNumber"].flatMap({ Int($0) }), number > 0,
           let repository = draft.extras["pullRequestRepository"], !repository.isEmpty,
           let environmentId = draft.environmentId, let projectId = draft.projectId {
            flow.attachPullRequest(
                NewTaskPullRequestLink(environmentId: environmentId, projectId: projectId, repository: repository, number: number),
                draftId: draftId
            )
        } else {
            flow.resumePullRequestLookup(draftId: draftId)
        }
        if let shareId = draft.extras["incomingShareId"] {
            flow.receiveIncomingShare(shareId, draftId: draftId)
        }
        // RN `draftUsesDefaultMachine`: New thread, never a draft opened for a named project or a share with a destination.
        let isShareWithDestination = draft.extras["incomingShareId"] != nil && route.environmentId != nil
        if isNew, route.defaultMachine || route.environmentId == nil, draft.extras["draftId"] == nil, draft.extras["pullRequestNumber"] == nil, !isShareWithDestination {
            flow.startOnDefaultMachine(draftId)
        }
        if let existing = models[draftId] {
            existing.syncFromStore()
            return existing
        }
        let model = NewTaskDraftViewModel(
            draftId: draftId,
            flow: flow,
            onOpenThread: { [weak self] ref in self?.onOpenThread(ref) },
            isCloningHandoff: draft.extras["cloning"] == "1"
        )
        models[draftId] = model
        return model
    }

    /// The draft the settings and model picker routes edit (RN reads the flow provider's active draft); nil once its
    /// record is gone (discarded or sent).
    var active: NewTaskDraftViewModel? {
        flow.activeDraftId.flatMap { id in flow.store.record(id) == nil ? nil : models[id] }
    }

    /// Drops a discarded draft's view model and cleans up any uploaded server draft attachments (`delete_attachment_upload`).
    func evict(_ draftId: String) {
        flow.forgetIncomingShare(draftId: draftId)
        if let model = models.removeValue(forKey: draftId) {
            model.cleanupUploadedAttachmentsOnDiscard()
        }
    }

    /// Reads the live in-memory send/upload state of an open draft view model (P14C-10).
    func liveState(for draftId: String) -> NewTaskPendingDraftLiveState {
        guard let model = models[draftId] else { return .idle }
        if model.isSubmitting { return .submitting }
        for state in model.attachmentUploadStates.values {
            if case .failed(let message) = state {
                return .uploadFailed(message)
            }
        }
        return .idle
    }

    /// Retries every failed fleet attachment upload on a cached draft view model.
    func retryFailedUploads(for draftId: String) -> Bool {
        guard let model = models[draftId] else { return false }
        let failedIDs = model.attachmentUploadStates.compactMap { id, state -> String? in
            if case .failed = state { return id }
            return nil
        }
        guard !failedIDs.isEmpty else { return false }
        for id in failedIDs { model.retry(attachmentId: id) }
        return true
    }
}

/// Draws a Thread draft route: the view model is made after the view appears, never while SwiftUI is building it.
struct NewTaskDraftRouteView: View {
    @Environment(\.goatPalette) private var palette
    let draft: GoatThreadDraft
    let models: NewTaskDraftModelCache
    let onNavigate: (GoatRoute) -> Void
    @State private var model: NewTaskDraftViewModel?

    var body: some View {
        Group {
            if let model {
                NewTaskDraftScreen(viewModel: model, onNavigate: onNavigate)
            } else {
                palette.screen.color.ignoresSafeArea()
            }
        }
        .task(id: draft) {
            model = models.model(for: draft)
        }
    }
}

/// Registers the New thread draft (Thread draft params) and every NewTask route (RN `Stack.tsx:820-891`), and
/// gives the workspace its New thread destination (RN `AdaptiveWorkspaceLayout.tsx:504-566`).
@MainActor
public enum NewTaskDestinations {
    /// What the draft's settings and model picker routes draw.
    enum PickerRouteContent: Equatable {
        case picker
        case close
    }

    /// With no active draft there is nothing to edit, so the route closes (pass 12 P12O1-02).
    static func pickerRouteContent(models: NewTaskDraftModelCache) -> PickerRouteContent {
        models.active == nil ? .close : .picker
    }

    /// The draft a picker route was pushed from: the Thread draft directly below it, or nil when the shell opened it.
    static func pickerRetargetDraftId(defaultMachine: Bool, stack: [GoatRoute]) -> String? {
        defaultMachine ? nil : precedingDraftId(before: .newTaskProject, in: stack)
    }

    static func precedingDraftId(before name: GoatRouteName, in path: [GoatRoute]) -> String? {
        guard let index = path.lastIndex(where: { $0.name == name }), index > path.startIndex,
              case .thread(.draft(let draft)) = path[path.index(before: index)] else { return nil }
        return NewTaskFlowStore.draftID(for: draft)
    }

    @discardableResult
    public static func register(
        into registry: GoatDestinationRegistry,
        workspace: WorkspaceViewModel,
        store: NewTaskDraftStore = .live,
        preferences: SettingsPreferences = .app,
        listPreferences: @escaping @MainActor () -> ThreadListPreferencesStore = { ThreadListPreferencesStore() }
    ) -> NewTaskFlowStore {
        let navigator = workspace.navigator
        let client = workspace.client
        SentAttachmentDestination.register(into: registry, workspace: workspace)
        let flow = NewTaskFlowStore(
            client: client, store: store,
            pullRequestLinksURL: store === NewTaskDraftStore.live ? NewTaskFlowStore.livePullRequestLinksURL : nil
        )
        let models = NewTaskDraftModelCache(flow: flow)
        let open: @MainActor (GoatRoute) -> Void = { [weak navigator] route in
            guard let navigator else { return }
            if route.name == .thread {
                _ = navigator.selectDetail(route)
            } else {
                _ = navigator.navigate(route)
            }
        }
        let goBack: @MainActor () -> Void = { [weak navigator] in navigator?.goBack() }
        models.openThreads(on: client, with: open)
        models.initialDestination = { [weak workspace, weak flow] in
            guard let workspace, let flow else { return .newTaskProject(defaultMachine: true) }
            return destination(workspace: workspace, flow: flow, preferences: preferences, listPreferences: listPreferences())
        }
        flow.defaultProject = { [weak models] in
            guard case .thread(.draft(let initial))? = models?.initialDestination?(),
                  let environmentId = initial.environmentId, let projectId = initial.projectId else { return nil }
            return NewTaskProjectRef(environmentId: environmentId, projectId: projectId)
        }
        flow.openRoute = open
        flow.canOpenAddProject = { [weak navigator] in navigator?.canOpen(.addProject) ?? false }
        flow.onRememberLastProject = { [weak preferences] ref in
            guard let preferences else { return }
            let next = SettingsThreadProjectRef(environmentId: ref.environmentId, projectId: ref.projectId)
            guard preferences.document.lastThreadProject != next else { return }
            preferences.update { $0.lastThreadProject = next }
        }

        // Thread: drafts draw the New thread screen; existing threads draw exactly what the workspace registers
        // (`WorkspaceRouteRegistrations.swift`), and opening one remembers its project for the next New thread
        // (RN `useRememberThreadProject.ts`).
        registry.registerPartial(.thread) { [weak workspace] route in
            guard let workspace, case .thread(let target) = route else { return nil }
            switch target {
            case .draft(let draft):
                return AnyView(NewTaskDraftRouteView(draft: draft, models: models, onNavigate: open))
            case .existing(let ref):
                let machineID = ref.environmentId.isEmpty ? nil : ref.environmentId
                return AnyView(
                    ThreadDetailView(
                        viewModel: workspace.detailViewModel(for: ref.threadId, machineID: machineID),
                        destinations: workspace.threadChromeDestinations(for: ref),
                        boardService: workspace.threadBoardService,
                        liveSurfaces: workspace.liveSurfaceClients
                    )
                    .onAppear {
                        rememberProject(of: ref, workspace: workspace, flow: flow, preferences: preferences)
                    }
                )
            }
        }
        registry.register(.newTaskProject) { [weak navigator] route in
            if case .newTaskProject(let defaultMachine) = route {
                // Only the draft this picker was pushed from is retargeted (RN NewTaskRouteScreen.tsx:475-514). A picker
                // opened by the shell or a link (defaultMachine) starts a new draft even when a draft sits below it
                // (RN NewTaskRouteScreen.tsx:229-261).
                let stack = navigator.map { nav in nav.presentations.last.map { [$0.root] + $0.path } ?? nav.path } ?? []
                NewTaskProjectRouteView(
                    flow: flow,
                    defaultMachine: defaultMachine,
                    retargetDraftId: pickerRetargetDraftId(defaultMachine: defaultMachine, stack: stack),
                    projectsClient: client.projectsManagerClient,
                    onBack: goBack,
                    open: open
                )
            }
        }
        registry.register(.newTaskEnvironment) { [weak navigator] _ in
            NewTaskEnvironmentScreen(
                flow: flow,
                onBack: goBack,
                onReplaceWithProjectPicker: { [weak navigator] in
                    guard let navigator else { return }
                    if navigator.path.last?.name == .newTaskEnvironment {
                        navigator.goBack()
                    }
                    _ = navigator.navigate(.newTaskProject(defaultMachine: false))
                }
            )
        }
        registry.register(.newTaskBranch) { _ in NewTaskBranchScreen(flow: flow, onBack: goBack) }
        registry.register(.newTaskFiles) { _ in
            NewTaskFilesScreen(flow: flow, client: client, onOpenFile: { path in open(.newTaskFile(path: path)) })
        }
        registry.register(.newTaskFile) { route in
            if case .newTaskFile(let path) = route {
                NewTaskFileScreen(flow: flow, client: client, path: path)
            }
        }
        registry.register(.newTaskAttachment) { route in
            if case .newTaskAttachment(let attachmentId) = route {
                NewTaskAttachmentScreen(flow: flow, attachmentId: attachmentId, onBack: goBack)
            }
        }
        registry.register(.newTaskThreadSettings) { _ in
            if pickerRouteContent(models: models) == .picker, let model = models.active {
                NewTaskThreadSettingsScreen(viewModel: model)
            } else {
                NewTaskClosingRoute()
            }
        }
        registry.register(.newTaskModelPicker) { _ in
            if pickerRouteContent(models: models) == .picker, let model = models.active {
                NewTaskModelPickerScreen(viewModel: model)
            } else {
                NewTaskClosingRoute()
            }
        }

        workspace.newTaskDestination = { [weak workspace, weak flow] in
            guard let workspace, let flow else { return .newTaskProject(defaultMachine: true) }
            return destination(workspace: workspace, flow: flow, preferences: preferences, listPreferences: listPreferences())
        }
        workspace.openNewTaskDraft = { [weak flow] handoff in
            guard let flow else { return }
            open(flow.openDraft(from: handoff))
        }
        // A draft typed and left (or left by a restart) stays reachable from the Threads tab, as RN lists it there.
        workspace.pendingNewTaskDrafts = NewTaskPendingDraftList(
            store: store,
            client: client,
            projectTitle: { [weak flow] environmentId, projectId in
                flow?.context?.projects.first { $0.environmentId == environmentId && $0.id == projectId }?.title
            },
            project: { [weak flow] environmentId, projectId in
                flow?.context?.project(environmentId: environmentId, projectId: projectId)
                    ?? newTaskStartLocation(environmentId: environmentId, projectId: projectId)
            },
            environmentKind: { [weak flow, weak workspace] environmentId in
                if let env = flow?.context?.environment(environmentId) {
                    return env.kind
                }
                guard let name = workspace?.snapshot?.machines.first(where: { $0.id == environmentId })?.name else {
                    return nil
                }
                switch MachineFormFactor.classify(name: name) {
                case .laptop: return .laptop
                case .desktop: return .desktop
                case .server: return .server
                case .unknown: return nil
                }
            },
            environmentGate: { [weak flow, weak workspace] environmentId in
                if let env = flow?.context?.environment(environmentId) {
                    return (connected: env.isConnected, canOperate: env.canOperate)
                }
                let online = workspace?.snapshot?.machines.first { $0.id == environmentId }?.status.countsAsOnline ?? false
                return (connected: online, canOperate: online)
            },
            draftLiveState: { draftId in models.liveState(for: draftId) },
            retryDraftUpload: { draftId in models.retryFailedUploads(for: draftId) },
            open: open
        )
        workspace.pendingNewTaskDrafts?.onDiscarded = { [weak navigator, weak flow] draftId in
            models.evict(draftId)
            if flow?.activeDraftId == draftId { flow?.activeDraftId = nil }
            guard let navigator else { return }
            let showsDraft: (GoatRoute) -> Bool = { route in
                if case .thread(.draft(let open)) = route { return NewTaskFlowStore.draftID(for: open) == draftId }
                return false
            }
            // RN usePendingTaskListActions.ts:48-58: the draft and everything pushed on it (branch, files, environment)
            // close, and so do its sheets.
            if let index = navigator.path.firstIndex(where: showsDraft) {
                navigator.presentations = []
                navigator.path.removeSubrange(index...)
            }
            // Shell hook (S1, P16N-01): the iPad Threads tab does not reopen a discarded draft.
            navigator.forgetRemembered(where: showsDraft)
        }
        navigator.promptLinkHandler = { [weak flow] link in flow?.receivePromptLink(link) }
        // Back, swipe and every other removal of the branch picker wait while its checkout runs (plan R2-5).
        let previousGuard = navigator.removalGuard
        navigator.removalGuard = { [weak flow] route in
            if previousGuard?(route) == true { return true }
            return route.name == .newTaskBranch && !(flow?.checkoutsInFlight.isEmpty ?? true)
        }
        reloadOnWorkspaceChange(workspace, flow: flow)
        flow.replayIncomingShares()
        Task { await flow.reconcilePendingSubmissions() }
        Task { await flow.loadContext() }
        return flow
    }

    /// RN subscribes to projects and connections; here every new workspace snapshot (connections, machines) reloads
    /// the new-task snapshot, so a link waiting for a connecting machine and a cloning draft move on.
    static func reloadOnWorkspaceChange(_ workspace: WorkspaceViewModel, flow: NewTaskFlowStore) {
        withObservationTracking {
            _ = workspace.snapshot
        } onChange: { [weak workspace, weak flow] in
            Task { @MainActor in
                guard let workspace, let flow else { return }
                // Re-arm first, so a change while the load runs is not missed, then read fresh (never join an
                // older load that started before this change).
                reloadOnWorkspaceChange(workspace, flow: flow)
                _ = await flow.refreshContext()
                await workspace.pendingNewTaskDrafts?.refreshSubmissionStates()
            }
        }
    }

    /// RN `handleStartNewTask` inputs (`AdaptiveWorkspaceLayout.tsx:504-546`) over the loaded projects. Native
    /// thread summaries carry the project name, not its id, so the shown thread's project is matched by machine and
    /// title; the list's project filter key is not resolved to a scope yet, so only its machine is passed.
    static func destination(
        workspace: WorkspaceViewModel,
        flow: NewTaskFlowStore,
        preferences: SettingsPreferences,
        listPreferences: ThreadListPreferencesStore
    ) -> GoatRoute {
        guard let context = flow.context else { return .newTaskProject(defaultMachine: true) }
        let projects = context.projects
        let online = context.environments.filter(\.isConnected)
        let connected = (online.filter(\.isDefault) + online.filter { !$0.isDefault }).map(\.id)
        var scopes: [String: [NewTaskProjectOption]] = [:]
        var order: [String] = []
        for project in projects {
            let key = project.repositoryIdentity ?? "\(project.environmentId)\u{1F}\(project.id)"
            if scopes[key] == nil { order.append(key) }
            scopes[key, default: []].append(project)
        }
        let current = currentThreadProject(workspace: workspace, projects: projects)
        let filtered = filteredScope(for: listPreferences.projectKey, projects: projects, scopes: scopes)
        // An opened thread remembers its project in the preferences (RN useRememberThreadProject); a start this
        // device made remembers it in the draft store until that thread is opened.
        let last = preferences.document.lastThreadProject
            ?? flow.store.lastThreadProject.map { SettingsThreadProjectRef(environmentId: $0.environmentId, projectId: $0.projectId) }
        return newTaskDestinationRoute(NewTaskDestinationInput(
            projects: projects,
            scopes: order.compactMap { scopes[$0] },
            connectedEnvironmentIds: connected,
            requestId: UUID().uuidString.lowercased(),
            useLastProject: preferences.document.useLastProjectForNewThreads,
            currentProject: current.map { NewTaskDestinationProjectRef(environmentId: $0.environmentId, projectId: $0.id) },
            filteredScope: filtered,
            listEnvironmentId: listPreferences.environmentId,
            lastProject: last.map { NewTaskDestinationProjectRef(environmentId: $0.environmentId, projectId: $0.projectId) }
        ))
    }

    static func filteredScope(
        for projectKey: String?,
        projects: [NewTaskProjectOption],
        scopes: [String: [NewTaskProjectOption]]
    ) -> [NewTaskProjectOption]? {
        guard let key = projectKey?.trimmingCharacters(in: .whitespacesAndNewlines), !key.isEmpty else {
            return nil
        }
        guard let matched = projects.first(where: {
            "\($0.environmentId):\($0.id)" == key
                || $0.repositoryIdentity == key
                || $0.title == key
        }) else {
            return nil
        }
        let scopeKey = matched.repositoryIdentity ?? "\(matched.environmentId)\u{1F}\(matched.id)"
        return scopes[scopeKey]
    }

    /// The project of the thread on screen, matched by machine and project title (see `destination`).
    static func currentThreadProject(workspace: WorkspaceViewModel, projects: [NewTaskProjectOption]) -> NewTaskProjectOption? {
        let threadRef = workspace.navigator.path.reversed().lazy.compactMap { route -> GoatThreadRef? in
            if case .thread(.existing(let ref)) = route { return ref }
            return nil
        }.first
        guard let threadRef else { return nil }
        return project(of: threadRef, workspace: workspace, projects: projects)
    }

    static func project(of ref: GoatThreadRef, workspace: WorkspaceViewModel, projects: [NewTaskProjectOption]) -> NewTaskProjectOption? {
        guard let summary = workspace.snapshot?.threads.first(where: { $0.id == ref.threadId }) else { return nil }
        let environmentId = ref.environmentId.isEmpty ? summary.machineID : ref.environmentId
        return projects.first { $0.environmentId == environmentId && $0.title == summary.projectName }
    }

    /// RN `useRememberThreadProject`: a non-scratch project of an opened thread becomes the last thread project.
    static func rememberProject(
        of ref: GoatThreadRef,
        workspace: WorkspaceViewModel,
        flow: NewTaskFlowStore,
        preferences: SettingsPreferences
    ) {
        guard let projects = flow.context?.projects,
              let project = project(of: ref, workspace: workspace, projects: projects),
              !project.isScratch else { return }
        let next = SettingsThreadProjectRef(environmentId: project.environmentId, projectId: project.id)
        guard preferences.document.lastThreadProject != next else { return }
        preferences.update { $0.lastThreadProject = next }
    }
}
