import Foundation
import Observation

/// An alert the new-task flow asks the screen on top to show (RN `Dialog.alert`).
public struct NewTaskFlowAlert: Identifiable, Sendable, Equatable {
    public enum Action: String, Sendable, Equatable {
        case cancel
        case useWithoutProject
        case clone
    }

    public let id = UUID()
    public var title: String
    public var message: String?
    /// Buttons after the default OK; empty means a single OK.
    public var actions: [Action]

    public init(title: String, message: String? = nil, actions: [Action] = []) {
        self.title = title
        self.message = message
        self.actions = actions
    }

    public static func == (lhs: Self, rhs: Self) -> Bool {
        lhs.title == rhs.title && lhs.message == rhs.message && lhs.actions == rhs.actions
    }
}

/// RN `LinkedDraftRequest` (`usePromptLinkResolver.ts`).
struct NewTaskLinkedDraftRequest: Sendable, Equatable {
    var prompt: LinkedPrompt?
    var provider: String?
    var model: String?
    var pullRequest: PromptLinkPullRequest?
}

/// The pull request a draft starts from (RN `workspaceSelection.pullRequestReference`). `url` and `headBranch` arrive with
/// the lookup; until then the draft waits instead of starting from another branch.
struct NewTaskPullRequestLink: Codable, Sendable, Equatable {
    /// The checked-out worktree of a send whose answer is unknown. Its retry repeats the same request.
    struct Prepared: Codable, Sendable, Equatable { var messageId: String; var branch: String; var worktreePath: String }

    var environmentId: String
    var projectId: String
    var repository: String
    var number: Int
    var url: String?
    var headBranch: String?
    var prepared: Prepared?

    func matches(_ record: NewTaskDraftRecord) -> Bool {
        record.environmentId == environmentId && record.projectId == projectId
    }
}

/// The one owner of new-task state for the workspace, standing in for RN's `NewTaskFlowProvider`: the projects and
/// machines snapshot, which draft the new-task routes act on (they carry no draft id, as in RN), branch checkouts
/// that outlive their screen, crash reconciliation of submitted drafts, and prompt links.
@MainActor
@Observable
public final class NewTaskFlowStore {
    public let client: any GoatCoreClientProtocol
    public let store: NewTaskDraftStore
    @ObservationIgnored let makeID: @Sendable () -> String
    /// Opens a route the flow decides on (a prompt-link draft, Add project). Set by the registration.
    @ObservationIgnored public var openRoute: @MainActor (GoatRoute) -> Void = { _ in }
    /// Whether Add project's destination screen is registered (enables Clone for a missing repository).
    @ObservationIgnored public var canOpenAddProject: @MainActor () -> Bool = { false }
    /// Called when a non-scratch new thread starts so `SettingsPreferences.lastThreadProject` stays current (P11N-11).
    @ObservationIgnored public var onRememberLastProject: (@MainActor (NewTaskProjectRef) -> Void)?

    public private(set) var context: NewTaskContextSnapshot?
    public private(set) var contextLoadError: String?
    public private(set) var isLoadingContext = false
    /// A load was cancelled or failed; the next new-task screen to appear loads again.
    public private(set) var needsContextReload = true
    /// The draft the new-task routes (project, environment, branch, files, settings) act on.
    public var activeDraftId: String?
    public private(set) var checkoutsInFlight: Set<String> = []
    public private(set) var checkoutErrors: [String: String] = [:]
    public var alert: NewTaskFlowAlert?
    /// Prompt-link notices per draft (RN `showPromptLinkNotice`), shown above the draft composer.
    public internal(set) var draftNotices: [String: String] = [:]
    /// A prompt link waiting for the snapshot or a connecting machine (RN waitingForShells).
    public internal(set) var pendingPromptLink: Result<NewThreadLink, PromptLinkError>?
    /// Keeps a link that arrived during launch until the first machine answered and sent its projects.
    @ObservationIgnored var promptLinkWait: Task<Void, Never>?
    /// The wait ended without an answer, so the link opens with what is known.
    @ObservationIgnored var hasPromptLinkWaitExpired = false
    @ObservationIgnored var promptLinkWaitLimit: Duration = .seconds(15)
    @ObservationIgnored var promptLinkWaitInterval: Duration = .milliseconds(500)
    /// The machine Choose project lists when a fleet machine has no single copy of the draft's project (RN
    /// `NewTaskProject { machine }`, `NewTaskContextPickerScreens.tsx:323-334`). The draft keeps its machine until a
    /// project there is picked. The picker takes it once with `takeProjectPickerMachine()`.
    public internal(set) var pendingProjectPickerMachineId: String?
    @ObservationIgnored private var openedFleetProjects: [String: [NewTaskProjectOption]] = [:]

    /// Hands the pending Choose project machine to the picker that opens for it, and clears it.
    public func takeProjectPickerMachine() -> String? {
        defer { pendingProjectPickerMachineId = nil }
        return pendingProjectPickerMachineId
    }

    /// A fleet machine's projects as opening it returned them replace what the snapshot had for that machine, now and
    /// on later snapshot loads (RN keeps opened fleet machines' options, `new-task-fleet-machines.ts`).
    func replaceProjects(_ projects: [NewTaskProjectOption], onMachine environmentId: String) {
        openedFleetProjects[environmentId] = projects.filter { $0.environmentId == environmentId }
        guard let snapshot = context else { return }
        context = withOpenedFleetProjects(snapshot)
        applyProjectWorkspaceDefaults()
    }

    private func withOpenedFleetProjects(_ snapshot: NewTaskContextSnapshot) -> NewTaskContextSnapshot {
        guard !openedFleetProjects.isEmpty else { return snapshot }
        var merged = snapshot
        merged.projects = merged.projects.filter { openedFleetProjects[$0.environmentId] == nil }
            + openedFleetProjects.keys.sorted().flatMap { openedFleetProjects[$0] ?? [] }
        return merged
    }

    @ObservationIgnored private var loadGeneration = 0
    @ObservationIgnored private var inFlightLoad: Task<Void, Never>?
    @ObservationIgnored private var checkoutTasks: [String: Task<NewTaskBranchRef?, Never>] = [:]
    @ObservationIgnored var missingRepository: (PromptLinkRepository, NewTaskLinkedDraftRequest)?
    /// Pull request links by draft id. They have their own file, because the draft record has no field for them.
    @ObservationIgnored private(set) var pullRequestLinks: [String: NewTaskPullRequestLink] = [:]
    @ObservationIgnored var pullRequestLookups: [String: Task<Bool, Never>] = [:]
    @ObservationIgnored private var incomingShares: [String: Task<Void, Never>] = [:]
    /// Shares this run already put into their draft, so a file the person removed does not come back.
    @ObservationIgnored private var receivedShares: Set<String> = []
    @ObservationIgnored private var shareReplay: Task<Void, Never>?
    /// New drafts whose default machine is still being opened through another one.
    @ObservationIgnored var defaultMachineMoves: [String: Task<Void, Never>] = [:]
    @ObservationIgnored private var imagePastes: [String: (id: UUID, task: Task<Void, Never>)] = [:]
    /// The project a New thread starts in, for a share whose draft has to be made again.
    @ObservationIgnored var defaultProject: (@MainActor () -> NewTaskProjectRef?)?
    @ObservationIgnored private nonisolated(unsafe) var hydrationObserver: (any NSObjectProtocol)?
    @ObservationIgnored private let shareHandoff: IncomingShareAttachmentHandoff
    @ObservationIgnored private let pullRequestLinksURL: URL?
    static var livePullRequestLinksURL: URL {
        (FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first ?? FileManager.default.temporaryDirectory)
            .appendingPathComponent("new-task-drafts/pull-requests.json")
    }

    public init(
        client: any GoatCoreClientProtocol,
        store: NewTaskDraftStore,
        makeID: @escaping @Sendable () -> String = { UUID().uuidString.lowercased() },
        pullRequestLinksURL: URL? = nil,
        shareHandoff: IncomingShareAttachmentHandoff = .shared
    ) {
        self.client = client
        self.store = store
        self.makeID = makeID
        self.pullRequestLinksURL = pullRequestLinksURL
        self.shareHandoff = shareHandoff
        if let url = pullRequestLinksURL, let data = try? Data(contentsOf: url),
           let saved = try? JSONDecoder().decode([String: NewTaskPullRequestLink].self, from: data) {
            pullRequestLinks = saved
        }
    }

    deinit {
        promptLinkWait?.cancel()
        if let hydrationObserver { NotificationCenter.default.removeObserver(hydrationObserver) }
    }

    /// Saves or removes a draft's pull request, and forgets links whose draft was sent or discarded.
    func setPullRequestLink(_ link: NewTaskPullRequestLink?, draftId: String) {
        guard link != nil || pullRequestLinks[draftId] != nil else { return }
        pullRequestLinks[draftId] = link
        if !store.hydrationFailed {
            let kept = Set(store.quarantinedDraftIDs).union([draftId])
            pullRequestLinks = pullRequestLinks.filter { kept.contains($0.key) || store.record($0.key) != nil }
        }
        guard let url = pullRequestLinksURL else { return }
        do {
            try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
            try JSONEncoder().encode(pullRequestLinks).write(to: url, options: .atomic)
        } catch {
            setDraftNotice(GoatL10n.sourceText("The pull request could not be saved with this draft: \(error.localizedDescription)"), draftId: draftId)
        }
    }

    // MARK: Context

    /// Loads the projects and machines. A call while a load runs waits for that load instead of starting a second
    /// one (the app starts one at launch and screens ask again when they appear). A failed load leaves
    /// `needsContextReload`, so the next screen that appears tries again.
    public func loadContext() async {
        if let inFlightLoad {
            await inFlightLoad.value
            return
        }
        let load = Task { @MainActor in
            await self.performContextLoad()
            // Cleared by the load itself, so a call after it ends starts a new load instead of joining a finished one.
            self.inFlightLoad = nil
        }
        inFlightLoad = load
        await load.value
    }

    private func performContextLoad() async {
        loadGeneration &+= 1
        let generation = loadGeneration
        isLoadingContext = true
        do {
            let snapshot = try await client.loadNewTaskContext()
            guard generation == loadGeneration else { return }
            context = withOpenedFleetProjects(snapshot)
            contextLoadError = nil
            isLoadingContext = false
            needsContextReload = false
            applyProjectWorkspaceDefaults()
            processPendingPromptLink()
            replayIncomingShares()
        } catch {
            guard generation == loadGeneration else { return }
            isLoadingContext = false
            needsContextReload = true
            if !(error is CancellationError) && !Task.isCancelled {
                contextLoadError = error.localizedDescription
            }
        }
    }

    /// Called when a new-task screen appears: loads when nothing loaded yet or the last load did not finish.
    public func reloadIfNeeded() async {
        guard needsContextReload, !isLoadingContext else { return }
        await loadContext()
    }

    /// A fresh snapshot: waits for a running load, then loads again so the answer is newer than any earlier request.
    /// Returns whether that fresh load succeeded.
    @discardableResult
    public func refreshContext() async -> Bool {
        if let inFlightLoad { await inFlightLoad.value }
        await loadContext()
        return !needsContextReload && contextLoadError == nil
    }

    public var isAnyEnvironmentConnecting: Bool {
        context?.environments.contains { $0.phase == .connecting || $0.phase == .reconnecting } ?? false
    }

    // MARK: Drafts

    /// RN keeps the draft id in the route's draft params; a route without one uses its request id.
    public static func draftID(for draft: GoatThreadDraft) -> String {
        draft.extras["draftId"] ?? draft.requestId
    }

    /// Makes `draft` the active draft, creating its record with the route's machine and project when it is new.
    @discardableResult
    public func activate(_ draft: GoatThreadDraft) -> String {
        let draftId = Self.draftID(for: draft)
        if store.record(draftId) == nil {
            store.update(draftId) { record in
                record.environmentId = draft.environmentId
                record.projectId = draft.projectId
            }
        }
        activeDraftId = draftId
        applyProjectWorkspaceDefault(draftId)
        return draftId
    }

    public var activeRecord: NewTaskDraftRecord? {
        activeDraftId.flatMap { store.record($0) }
    }

    public func project(for record: NewTaskDraftRecord) -> NewTaskProjectOption? {
        // RN new-task-flow-provider.tsx:164-172: the catalog project, else the start location the id names.
        context?.project(environmentId: record.environmentId, projectId: record.projectId)
            ?? newTaskStartLocation(environmentId: record.environmentId, projectId: record.projectId)
    }

    public func environment(for record: NewTaskDraftRecord) -> NewTaskEnvironmentOption? {
        context?.environment(record.environmentId)
    }

    /// A new draft route for a machine and project (RN `createNewTaskDraft` + Thread draft params).
    public func newDraftRoute(environmentId: String?, projectId: String?, title: String? = nil, extras: [String: String] = [:]) -> GoatRoute {
        let draftId = makeID()
        store.update(draftId) { record in
            record.environmentId = environmentId
            record.projectId = projectId
        }
        activeDraftId = draftId
        applyProjectWorkspaceDefault(draftId)
        var params = extras
        params["draftId"] = draftId
        if let title { params["title"] = title }
        return .thread(.draft(GoatThreadDraft(
            requestId: draftId,
            environmentId: environmentId,
            projectId: projectId,
            defaultMachine: false,
            extras: params
        )))
    }

    /// RN Choose project with a draft open: the same draft moves to the project (`retargetSavedNewTaskDraft`,
    /// `NewTaskRouteScreen.tsx:480-514`); without one a new draft opens. Returns the route to show, or nil when the
    /// open draft was retargeted in place (the picker goes back to it).
    public func chooseProject(environmentId: String, projectId: String) -> GoatRoute? {
        chooseProject(environmentId: environmentId, projectId: projectId, retargeting: activeDraftId)
    }

    /// Choose project for the draft the picker was opened from (`draftId`), or a new draft when it was opened from
    /// the shell.
    public func chooseProject(environmentId: String, projectId: String, retargeting draftId: String?) -> GoatRoute? {
        if let draftId, store.record(draftId) != nil {
            retarget(draftId, environmentId: environmentId, projectId: projectId)
            if let link = pullRequestLinks[draftId], store.record(draftId).map(link.matches) != true {
                setPullRequestLink(nil, draftId: draftId)
            }
            return nil
        }
        return newDraftRoute(environmentId: environmentId, projectId: projectId)
    }

    /// The Add project hand-off (#6549 `NewTaskDraftHandoff`, RN `openNewTaskDraft`). A prompt link waiting on that
    /// clone fills the new draft.
    public func openDraft(from handoff: NewTaskDraftHandoff) -> GoatRoute {
        var extras: [String: String] = [:]
        if handoff.cloning { extras["cloning"] = "1" }
        let route = newDraftRoute(
            environmentId: handoff.environmentID,
            projectId: handoff.projectID,
            title: handoff.title,
            extras: extras
        )
        if let draftId = activeDraftId, let (repository, request) = missingRepository,
           repository.name.caseInsensitiveCompare(handoff.title) == .orderedSame
            || handoff.title.lowercased().hasSuffix(repository.name.lowercased()) {
            missingRepository = nil
            fill(draftId: draftId, environmentId: handoff.environmentID, request: request)
        }
        // The project was just made on the host; read the catalog again so the draft can send to it.
        Task { await self.refreshContext() }
        return route
    }

    public func dismissNotice(draftId: String) {
        draftNotices[draftId] = nil
    }

    func setDraftNotice(_ notice: String, draftId: String) {
        draftNotices[draftId] = notice
    }

    func setMissingRepository(_ repository: PromptLinkRepository, _ request: NewTaskLinkedDraftRequest) {
        missingRepository = (repository, request)
    }

    func takeMissingRepository() -> (PromptLinkRepository, NewTaskLinkedDraftRequest)? {
        defer { missingRepository = nil }
        return missingRepository
    }

    // MARK: Branch checkout

    public func isCheckingOut(_ draftId: String?) -> Bool {
        guard let draftId else { return false }
        return checkoutsInFlight.contains(draftId)
    }

    /// RN `selectBranch` (`NewTaskContextPickerScreens.tsx:396-463`). Worktree picks are saved at once. A fleet machine
    /// never checks out: a pick that needs one is refused with RN's alert. Every local pick asks Git again
    /// (`checkout-new-task-branch.ts:36-86`, the list's current and worktree flags can be stale), in a task this store
    /// holds, so it finishes and is saved to the draft even when the branch screen is gone. Write scope is read fresh
    /// from the host before a checkout. Returns true when the draft now uses the branch; false when refused or failed
    /// (`checkoutErrors`).
    @discardableResult
    public func selectBranch(_ branch: NewTaskBranchRef, draftId: String) async -> Bool {
        guard let record = store.record(draftId), !checkoutsInFlight.contains(draftId) else { return false }
        let mode = record.workspace.mode
        let needsCheckout = shouldCheckoutNewTaskBranch(
            branchIsCurrent: branch.current,
            branchWorktreePath: branch.worktreePath,
            workspaceMode: mode
        )
        if mode == .worktree {
            saveBranch(branch, draftId: draftId)
            return true
        }
        let environmentId = record.environmentId
        if let environmentId, let fleet = (client as? any GoatCoreNewTaskFleetClient)?.fleetTarget(environmentId: environmentId) {
            guard !needsCheckout else {
                alert = NewTaskFlowAlert(
                    title: GoatL10n.sourceText("\(fleet.machineLabel) stays on its branch"),
                    message: GoatL10n.sourceText("Start in a new worktree from this branch, or switch branches on \(fleet.machineLabel) first.")
                )
                return false
            }
            saveBranch(branch, draftId: draftId)
            return true
        }
        if needsCheckout && !canWriteSourceControl(environmentId) { return false }
        checkoutsInFlight.insert(draftId)
        checkoutErrors[draftId] = nil
        let project = project(for: record)
        let client = client
        let task = Task { @MainActor [weak self] () -> NewTaskBranchRef? in
            do {
                return try await checkoutNewTaskBranch(
                    branch: branch,
                    project: project,
                    workspaceMode: mode,
                    canWriteSourceControl: { @MainActor [weak self] in
                        guard let self else { return false }
                        // RN reads the live scope: a write needs a fresh snapshot that loaded, never the old one.
                        guard await self.refreshContext() else { return false }
                        return self.canWriteSourceControl(environmentId)
                    },
                    client: client
                )
            } catch {
                self?.checkoutErrors[draftId] = error.localizedDescription
                return nil
            }
        }
        checkoutTasks[draftId] = task
        let result = await task.value
        checkoutTasks[draftId] = nil
        checkoutsInFlight.remove(draftId)
        guard let result else { return false }
        saveBranch(result, draftId: draftId)
        return true
    }

    /// Creates and checks out a branch in the draft's project folder, and starts the draft on it.
    func createBranch(_ name: String, draftId: String) async -> Bool {
        guard let record = store.record(draftId), record.workspace.mode == .local, !checkoutsInFlight.contains(draftId),
              let project = project(for: record), let creating = client as? any NewTaskBranchCreatingClient else { return false }
        checkoutsInFlight.insert(draftId)
        checkoutErrors[draftId] = nil
        defer { checkoutsInFlight.remove(draftId) }
        // A write needs a fresh answer about what this phone may do, as in selectBranch.
        guard await refreshContext(), canWriteSourceControl(record.environmentId) else {
            checkoutErrors[draftId] = GoatL10n.sourceText("This connection cannot create branches.", ko: "이 연결로는 브랜치를 만들 수 없습니다.")
            return false
        }
        do {
            let created = try await creating.createNewTaskBranch(environmentID: project.environmentId, cwd: project.workspaceRoot, name: name)
            saveBranch(NewTaskBranchRef(name: created, current: true), draftId: draftId)
            return true
        } catch {
            checkoutErrors[draftId] = GoatCoreError.userFacingMessage(for: error)
            return false
        }
    }

    func canWriteSourceControl(_ environmentId: String?) -> Bool {
        context?.environment(environmentId)?.canWriteSourceControl ?? false
    }

    private func saveBranch(_ branch: NewTaskBranchRef, draftId: String) {
        // A picked branch replaces the pull request the draft started from.
        setPullRequestLink(nil, draftId: draftId)
        store.update(draftId) { record in
            record.workspace.branch = branch
            record.workspaceFollowsProject = false
            if record.workspace.mode == .local { record.workspace.worktreePath = branch.worktreePath }
        }
    }

    // MARK: Shared files

    /// Puts the files of a share this run kept into its draft. The root view drops the share once this draft opens, so
    /// the handoff keeps it until the drafts file holds its own copies and the draft has a project: Unsent lists no
    /// draft without one.
    func receiveIncomingShare(_ shareId: String, draftId: String) {
        guard let share = shareHandoff.held(shareId) else { return }
        guard !store.hydrationFailed else { return replaySharesOnceDraftsLoad() }
        receive(share, draftId: draftId)
    }

    private func receive(_ share: IncomingShareDraft, draftId: String) {
        guard incomingShares[draftId] == nil, receivedShares.insert(share.id).inserted else { return }
        incomingShares[draftId] = Task { @MainActor in
            defer { self.incomingShares[draftId] = nil }
            let staged = await IncomingShareAttachmentHandoff.stage(share.attachments)
            self.store.update(draftId) { record in
                let incoming = Set(staged.items.map(\.id))
                // A copy that is already in the draft stays; one whose file is gone is replaced.
                record.attachments.removeAll { item in
                    incoming.contains(item.id) && URL(string: item.localURI).map { !FileManager.default.fileExists(atPath: $0.path) } ?? true
                }
                let known = Set(record.attachments.map(\.id))
                record.attachments += staged.items.filter { !known.contains($0.id) }.map { ComposerDraftRecord.Attachment($0) }
            }
            // What was left out of the share, by the share sheet or the import, and what could not be read now.
            var notices = share.warnings
            if !staged.unreadable.isEmpty { notices.append(GoatL10n.sourceText("Could not attach \(staged.unreadable.joined(separator: ", ")).")) }
            if !notices.isEmpty { self.setDraftNotice(notices.joined(separator: "\n"), draftId: draftId) }
            // The share is done when the draft was discarded meanwhile, or when its own copies are on disk.
            let record = self.store.record(draftId)
            if let saved = record?.attachmentItems {
                let ownsCopies = staged.items.allSatisfy { item in saved.contains { $0.id == item.id && $0.localURI != item.localURI } }
                guard ownsCopies, (try? self.store.flushNow()) != nil else { return }
            }
            if let record, record.projectId?.isEmpty ?? true {
                // Kept without its files, so the next launch can still give this draft a project.
                var delivered = share
                delivered.attachments = []
                self.shareHandoff.keep(delivered)
            } else {
                self.shareHandoff.finish(share.id)
            }
            // The handoff file no longer names the shared files before they are deleted.
            await self.shareHandoff.settle()
            await IncomingShareAttachmentHandoff.release(staged)
        }
    }

    /// Shares the app was stopped with before they were done. A missing draft is made again, and one without a project
    /// gets the default one. While no project is known they wait for the next loaded context.
    func replayIncomingShares() {
        guard !store.hydrationFailed else { return replaySharesOnceDraftsLoad() }
        let earlier = shareReplay
        shareReplay = Task { @MainActor in
            await earlier?.value
            for share in await self.shareHandoff.unfinished() where !self.receivedShares.contains(share.id) { self.replay(share) }
        }
    }

    private func replay(_ share: IncomingShareDraft) {
        let id = share.id, record = store.record(id), delivered = share.attachments.isEmpty
        // Its files were saved, and the draft was sent or discarded since.
        if record == nil, delivered { return shareHandoff.finish(id) }
        let isOpen = activeDraftId == id
        if record?.projectId?.isEmpty ?? true, record == nil || !isOpen {
            let target = share.destination.map { NewTaskProjectRef(environmentId: $0.environmentId, projectId: $0.projectId) } ?? replayProject()
            guard target != nil || isOpen else { return }
            store.update(id) {
                if record == nil { $0.text = share.text }
                $0.environmentId = target?.environmentId
                $0.projectId = target?.projectId
            }
        }
        guard delivered else { return receive(share, draftId: id) }
        if store.record(id)?.projectId?.isEmpty == false, (try? store.flushNow()) != nil { shareHandoff.finish(id) }
    }

    /// The New thread project, else the first usable one: the person can still choose another in the draft.
    private func replayProject() -> NewTaskProjectRef? {
        if let chosen = defaultProject?() { return chosen }
        let usable = context?.projects.filter { !$0.isArchived && !$0.isScratch } ?? []
        let first = usable.first { context?.environment($0.environmentId)?.isConnected == true } ?? usable.first
        return first.map { NewTaskProjectRef(environmentId: $0.environmentId, projectId: $0.id) }
    }

    /// The draft was sent or discarded, so its share must not come back.
    func forgetIncomingShare(draftId: String) {
        shareHandoff.finish(draftId)
    }

    /// Adds pasted or picked files once they are written; a send waits for them (`isSettingUp`).
    func addPastedImages(draftId: String, _ work: @escaping @MainActor () async -> Void) {
        let id = UUID(), earlier = imagePastes[draftId]?.task
        imagePastes[draftId] = (id, Task { @MainActor in
            await earlier?.value
            await work()
            if self.imagePastes[draftId]?.id == id { self.imagePastes[draftId] = nil }
        })
    }

    /// The drafts file could not be read yet; its Retry posts this notification once it can.
    private func replaySharesOnceDraftsLoad() {
        guard hydrationObserver == nil else { return }
        hydrationObserver = NotificationCenter.default.addObserver(
            forName: NewTaskDraftStore.errorDidChangeNotification, object: store, queue: nil
        ) { [weak self] _ in
            Task { @MainActor [weak self] in
                guard let self, !self.store.hydrationFailed, let observer = self.hydrationObserver else { return }
                NotificationCenter.default.removeObserver(observer)
                self.hydrationObserver = nil
                self.replayIncomingShares()
            }
        }
    }

    func finishAttaching(draftId: String) async {
        await defaultMachineMoves[draftId]?.value
        await shareReplay?.value
        await incomingShares[draftId]?.value
        // Reading a picked photo adds the step that writes it, so wait until none is left.
        while let step = imagePastes[draftId] { await step.task.value }
    }

    /// Files still being copied into the draft, a pull request still being looked up, or the default machine still being
    /// opened: a send waits for each.
    func isSettingUp(_ draftId: String) -> Bool {
        incomingShares[draftId] != nil || imagePastes[draftId] != nil || defaultMachineMoves[draftId] != nil || isPullRequestPending(draftId)
    }

    /// Waits until a branch checkout for this draft has ended and its result is saved.
    func finishCheckout(draftId: String) async {
        while checkoutsInFlight.contains(draftId) {
            _ = await checkoutTasks[draftId]?.value
            await Task.yield()
        }
    }

    // MARK: Crash reconciliation

    /// A draft whose first message the outbox already committed (the app stopped before the draft was cleared) is
    /// cleared now; one the outbox never saw stays and its next send reuses the same ids.
    public func reconcilePendingSubmissions() async {
        for record in store.records {
            guard let pending = record.pendingSubmission else { continue }
            let committed = try? await client.newThreadEnqueueStatus(messageId: pending.messageId)
            guard committed != nil else { continue }
            store.completeSubmission(record.draftId, messageId: pending.messageId)
        }
    }
}
