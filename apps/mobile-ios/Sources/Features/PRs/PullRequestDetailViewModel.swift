import Foundation
import Observation

/// Detail tab selection on `PullRequestDetailView`.
/// Held strictly in memory (never persisted across launches, closing RN U5-26).
public enum PullRequestDetailTab: String, CaseIterable, Identifiable, Sendable, Hashable {
    case overview
    case guide
    case activity
    case workflows
    case deployments

    public var id: String { rawValue }

    public var title: String {
        localizedTitle(locale: GoatL10n.activeLocale)
    }

    public func localizedTitle(locale: Locale) -> String {
        switch self {
        case .overview: return ForgeText.tabOverview.string(locale)
        case .guide: return ForgeText.tabGuide.string(locale)
        case .activity: return ForgeText.tabActivity.string(locale)
        case .workflows: return PullRequestExtendedL10n.tabWorkflows(locale: locale)
        case .deployments: return PullRequestExtendedL10n.tabDeployments(locale: locale)
        }
    }

    public static func initialTab(for navigationUrl: String?) -> PullRequestDetailTab {
        PullRequestLinkAnchor(navigationUrl)?.tab ?? .overview
    }
}

/// Confirmation prompt state for destructive or high-impact PR mutations.
public struct PullRequestActionConfirmation: Identifiable, Sendable, Equatable {
    public let id: String
    public let title: String
    public let message: String
    public let confirmTitle: String
    public let isDestructive: Bool
    public let action: PullRequestMutationAction

    public init(
        id: String = UUID().uuidString,
        title: String,
        message: String,
        confirmTitle: String,
        isDestructive: Bool,
        action: PullRequestMutationAction
    ) {
        self.id = id
        self.title = title
        self.message = message
        self.confirmTitle = confirmTitle
        self.isDestructive = isDestructive
        self.action = action
    }
}

/// ViewModel coordinating detail, activity, diff, review guide, stack, and actions for one pull request.
@Observable
@MainActor
public final class PullRequestDetailViewModel {
    public private(set) var target: GoatPullRequestTarget
    public let coordinator: PullRequestCoordinatorStore

    public var selectedTab: PullRequestDetailTab
    public var activityKind: PullRequestActivityKindFilter = .all
    public var newestFirst: Bool = true
    public var pendingConfirmation: PullRequestActionConfirmation?
    var link: PullRequestLinkState
    var pendingForgeConfirmation: PullRequestForgeConfirmation?

    public private(set) var detail: PullRequestDetailRecord?
    public private(set) var activity: PullRequestActivityRecord?
    public private(set) var diffPage: PullRequestDiffPage?
    public private(set) var diffFiles: [DiffFileDetail] = []
    public private(set) var nextDiffCursor: String?
    public private(set) var viewedPaths: Set<String> = []
    public private(set) var changeBreakdown: [PullRequestChangeBreakdownItem] = []
    public private(set) var stack: PullRequestStackRecord?
    public private(set) var isStackLoaded = false
    public private(set) var stackLoadError: String?
    public private(set) var linkedThreads: [PullRequestLinkedThread] = []
    public private(set) var guideEnvelope: PullRequestReviewGuideEnvelope?

    public private(set) var isLoading = false
    public private(set) var isRefreshing = false
    public private(set) var isLoadingMoreDiff = false
    public internal(set) var isPerformingAction = false
    public private(set) var isGuideBusy = false
    public private(set) var isReloadingStack = false
    public private(set) var tabRefreshNonce = 0

    public private(set) var loadErrorMessage: String?
    public private(set) var guideErrorMessage: String?
    public private(set) var feedbackMessage: String?
    public private(set) var feedbackIsError = false

    private var loadGeneration: UInt64 = 0
    private var checksGeneration: UInt64 = 0
    private var stackGeneration: UInt64 = 0
    private var confirmedViewedPaths: Set<String>
    private var viewedMutationGeneration: UInt64 = 0
    private var lastAppliedViewedGeneration: UInt64 = 0
    private var pendingViewedOverrides: [String: (desired: Bool, generation: UInt64)] = [:]
    private var hasAttemptedOnlineFallback = false
    /// The commit on screen when the open question was asked.
    private var askedAboutHead: String?

    public init(
        target: GoatPullRequestTarget,
        coordinator: PullRequestCoordinatorStore,
        selectedTab: PullRequestDetailTab? = nil,
        detail: PullRequestDetailRecord? = nil,
        activity: PullRequestActivityRecord? = nil,
        diffPage: PullRequestDiffPage? = nil,
        viewedPaths: Set<String> = [],
        changeBreakdown: [PullRequestChangeBreakdownItem] = [],
        stack: PullRequestStackRecord? = nil,
        linkedThreads: [PullRequestLinkedThread] = [],
        guideEnvelope: PullRequestReviewGuideEnvelope? = nil
    ) {
        self.target = target
        self.coordinator = coordinator
        let link = PullRequestLinkState(url: target.navigationUrl)
        self.link = link
        self.activityKind = link.anchor == .commits ? .commits : .all
        self.selectedTab = selectedTab ?? PullRequestDetailTab.initialTab(for: target.navigationUrl)
        self.detail = detail
        self.activity = activity
        self.diffPage = diffPage
        self.diffFiles = diffPage?.files ?? []
        self.nextDiffCursor = diffPage?.nextCursor
        self.viewedPaths = viewedPaths
        self.confirmedViewedPaths = viewedPaths
        self.changeBreakdown = changeBreakdown
        self.stack = stack
        self.isStackLoaded = (detail != nil || stack != nil)
        self.linkedThreads = linkedThreads
        self.guideEnvelope = guideEnvelope
        if let detail {
            coordinator.prStore.upsertDetail(detail)
        }
    }

    // MARK: - Derived State

    public var showGuideTab: Bool { guideEnvelope?.enabled ?? detail?.capabilities.reviewGuidesEnabled ?? false }
    public var supportsExtendedTabs: Bool { coordinator.underlyingClient is any PullRequestExtendedOperationsProviding }
    public var availableTabs: [PullRequestDetailTab] {
        var tabs: [PullRequestDetailTab] = showGuideTab ? [.overview, .guide, .activity] : [.overview, .activity]
        if supportsExtendedTabs {
            tabs.append(contentsOf: [.workflows, .deployments])
        }
        return tabs
    }
    public var hideTestFiles: Bool { coordinator.preferences.hideTestFiles }
    public var pendingReviewCommentCount: Int { coordinator.draft(for: target).comments.count }
    public var isConnected: Bool { detail?.isConnected ?? true }
    public var canWrite: Bool { isConnected && (detail?.capabilities.canWrite ?? false) && (detail?.entry.canWrite ?? false) }
    /// True only when both the forge detail capabilities AND the active client transport support `.mergeStack` (`S1-P1-9`).
    public var supportsStackActions: Bool {
        (detail?.capabilities.supportsStackActions ?? false) && coordinator.client.supportsPullRequestStackMerge
    }

    public var activityVisibility: PullRequestActivityVisibility {
        get { coordinator.preferences.activityVisibility }
        set { coordinator.preferences.setActivityVisibility(newValue) }
    }

    public var preferredMergeMethod: PrMergeMethod {
        let allowed = detail?.capabilities.allowedMergeMethods ?? [.squash, .merge, .rebase]
        if let saved = coordinator.preferences.mergeMethod, allowed.contains(saved) { return saved }
        return allowed.first ?? .squash
    }

    public var visibleDiffFiles: [DiffFileDetail] {
        hideTestFiles ? diffFiles.filter { !PullRequestFilterRules.isTestOrMockFile($0.summary.path) } : diffFiles
    }

    public var hiddenTestFilesCount: Int { max(0, diffFiles.count - visibleDiffFiles.count) }

    public var filteredActivity: (rows: [PullRequestTimelineRow], hiddenCount: Int) {
        guard let activity else { return ([], 0) }
        var visibility = activityVisibility
        if link.showsAllActivity { (visibility.bots, visibility.resolved) = (true, true) }
        return PullRequestActivityFilterRules.rows(
            from: activity,
            kind: activityKind,
            visibility: visibility,
            newestFirst: newestFirst
        )
    }

    /// Resolves an online fallback target when the requested PR host is offline and another
    /// connected environment has a checkout of the same repository (RN `usePullRequestEnvironmentFallback.ts`).
    public func applyOnlineFallback(
        environments: [PullRequestEnvironmentOption],
        projects: [PullRequestProjectOption]
    ) -> Bool {
        guard let fallback = PullRequestEnvironmentFallback.resolveDetailFallback(
            target: target,
            environments: environments,
            projects: projects
        ) else {
            return false
        }
        target = fallback
        return true
    }

    // MARK: - Loading & Refresh

    public func loadAll() async {
        await performLoadAll()
    }

    private func performLoadAll() async {
        loadGeneration &+= 1
        stackGeneration &+= 1
        let generation = loadGeneration
        let stackGen = stackGeneration
        let viewedGenAtStart = viewedMutationGeneration
        if detail == nil { isLoading = true }
        loadErrorMessage = nil
        let client = coordinator.client
        let target = self.target

        async let detailRes = Self.captureResult { try await client.loadPullRequestDetailV2(target: target) }
        async let activityRes = Self.captureResult { try await client.loadPullRequestActivity(target: target) }
        async let diffRes = Self.captureResult { try await client.loadPullRequestDiff(target: target, commit: nil, cursor: nil) }
        async let viewedRes = Self.captureResult { try await client.loadPullRequestFilesViewed(target: target) }
        async let breakdownRes = Self.captureResult { try await client.loadPullRequestChangeBreakdown(target: target) }
        async let stackRes = Self.captureResult { try await client.loadPullRequestStack(target: target) }
        async let threadsRes = Self.captureResult { try await client.loadPullRequestLinkedThreads(target: target) }
        async let guideRes = Self.captureResult { try await client.loadPullRequestReviewGuide(target: target) }

        let detailResult = await detailRes
        let activityResult = await activityRes
        let diffResult = await diffRes
        let viewedResult = await viewedRes
        let breakdownResult = await breakdownRes
        let stackResult = await stackRes
        let threadsResult = await threadsRes
        let guideResult = await guideRes
        guard generation == loadGeneration, !Task.isCancelled else { return }

        let needsOnlineFallback: Bool = {
            switch detailResult {
            case .success(let loaded):
                return !loaded.isConnected
            case .failure(let error):
                return PullRequestEnvironmentFallback.isOfflineError(error)
            }
        }()
        if !hasAttemptedOnlineFallback, needsOnlineFallback {
            hasAttemptedOnlineFallback = true
            if let catalog = (coordinator.underlyingClient as? any PullRequestEnvironmentCatalogProviding)?
                .cachedPullRequestEnvironmentsAndProjects(),
               applyOnlineFallback(environments: catalog.environments, projects: catalog.projects) {
                guard !Task.isCancelled else { return }
                await performLoadAll()
                return
            }
        }
        guard generation == loadGeneration, !Task.isCancelled else { return }

        switch detailResult {
        case .success(let loaded):
            detail = loaded
            detailLoadCount &+= 1
            coordinator.prStore.upsertDetail(loaded)
            loadErrorMessage = nil
        case .failure(let error):
            if detail == nil { loadErrorMessage = Self.errorMessage(error, fallback: ForgeText.failedDetail.string()) }
        }
        if case .success(let loaded) = activityResult { activity = loaded }
        if case .success(let loaded) = diffResult {
            diffPage = loaded
            diffFiles = loaded.files
            nextDiffCursor = loaded.nextCursor
        }
        if case .success(let loaded) = viewedResult, viewedMutationGeneration == viewedGenAtStart {
            confirmedViewedPaths = loaded
            viewedPaths = applyPendingViewedOverrides(to: confirmedViewedPaths)
        }
        if case .success(let loaded) = breakdownResult { changeBreakdown = loaded }
        if stackGen == stackGeneration {
            switch stackResult {
            case .success(let loaded): stack = loaded; isStackLoaded = true; stackLoadError = nil
            case .failure(let error): isStackLoaded = false; stackLoadError = Self.errorMessage(error, fallback: ForgeText.failedStack.string())
            }
        }
        if case .success(let loaded) = threadsResult { linkedThreads = loaded }
        switch guideResult {
        case .success(let loaded): guideEnvelope = loaded; guideErrorMessage = nil
        case .failure(let error): guideErrorMessage = Self.errorMessage(error, fallback: ForgeText.failedGuide.string())
        }

        if selectedTab == .guide && !showGuideTab { selectedTab = .overview }
        isLoading = false
        resolveLink()
        if let current = detail, current.entry.state == .open || current.entry.state == .draft {
            await refreshLiveChecks()
        }
    }

    /// Retries stack membership lookup after a failed load (RN `PullRequestMergeControls.tsx:279-281`).
    public func reloadStack() async {
        guard !isReloadingStack else { return }
        isReloadingStack = true
        stackGeneration &+= 1
        let generation = stackGeneration
        defer { isReloadingStack = false }
        do {
            let loaded = try await coordinator.client.loadPullRequestStack(target: target)
            guard generation == stackGeneration else { return }
            stack = loaded
            isStackLoaded = true
            stackLoadError = nil
        } catch {
            guard generation == stackGeneration else { return }
            isStackLoaded = false
            stackLoadError = Self.errorMessage(error, fallback: ForgeText.failedStack.string())
        }
    }

    /// Refreshes live check runs for an open pull request (RN `usePullRequestLiveChecks.ts:17-37`).
    /// Guards generation and merges fresh checks + Rust `PrStoreHandle` rollup into the latest `detail`.
    public func refreshLiveChecks() async {
        guard detail != nil else { return }
        checksGeneration &+= 1
        let generation = checksGeneration
        let loadGen = loadGeneration
        guard let freshChecks = try? await coordinator.client.loadPullRequestChecks(target: target),
              generation == checksGeneration,
              loadGen == loadGeneration,
              let latest = detail else { return }
        let updatedEntry: PullRequestListEntry
        if let rollupState = coordinator.prStore.upsertChecks(
            prID: latest.entry.id,
            expectedHeadSha: latest.entry.headSha,
            checks: freshChecks
        ) {
            updatedEntry = RustPrStoreBridge.entryWithChecksState(latest.entry, checksState: rollupState)
        } else {
            updatedEntry = latest.entry
        }
        detail = PullRequestDetailRecord(
            entry: updatedEntry, body: latest.body, checks: freshChecks, checksUrl: latest.checksUrl,
            reviewers: latest.reviewers, maintainerCanModify: latest.maintainerCanModify,
            autoMergeMethod: latest.autoMergeMethod, mergeBlockedReason: latest.mergeBlockedReason,
            behindBy: latest.behindBy, reactions: latest.reactions, capabilities: latest.capabilities,
            isConnected: latest.isConnected, mergeQueue: latest.mergeQueue
        )
    }

    public func refresh() async {
        isRefreshing = true
        defer { isRefreshing = false }
        let ref = PullRequestReference(projectId: target.projectId, repository: target.repository, number: target.number, host: target.host)
        _ = try? await coordinator.client.invalidatePullRequests(environmentID: target.environmentId, reference: ref)
        await loadAll()
        tabRefreshNonce &+= 1
    }

    public func loadGuide() async {
        isGuideBusy = true
        guideErrorMessage = nil
        defer { isGuideBusy = false }
        do {
            guideEnvelope = try await coordinator.client.loadPullRequestReviewGuide(target: target)
        } catch {
            guideErrorMessage = Self.errorMessage(error, fallback: ForgeText.failedGuide.string())
        }
    }

    public func generateGuide() async {
        isGuideBusy = true
        guideErrorMessage = nil
        defer { isGuideBusy = false }
        do {
            guideEnvelope = try await coordinator.client.generatePullRequestReviewGuide(target: target)
        } catch {
            guideErrorMessage = Self.errorMessage(error, fallback: ForgeText.failedGenerateGuide.string())
        }
    }

    // MARK: - Activity & Diff Controls

    public func toggleBotComments() {
        var next = activityVisibility
        next.bots.toggle()
        link.showsAllActivity = false
        activityVisibility = next
    }

    public func toggleResolvedActivity() {
        var next = activityVisibility
        next.resolved.toggle()
        link.showsAllActivity = false
        activityVisibility = next
    }

    public func toggleHideTestFiles() { coordinator.preferences.setHideTestFiles(!hideTestFiles) }
    public func selectMergeMethod(_ method: PrMergeMethod) { coordinator.preferences.setMergeMethod(method) }

    public func loadMoreDiffFiles() async {
        guard !isLoadingMoreDiff, let cursor = nextDiffCursor else { return }
        isLoadingMoreDiff = true
        defer { isLoadingMoreDiff = false }
        do {
            let page = try await coordinator.client.loadPullRequestDiff(target: target, commit: nil, cursor: cursor)
            let existing = Set(diffFiles.map(\.summary.path))
            diffFiles.append(contentsOf: page.files.filter { !existing.contains($0.summary.path) })
            nextDiffCursor = page.nextCursor
            diffPage = page
        } catch {
            showFeedback(Self.errorMessage(error, fallback: ForgeText.failedMoreFiles.string()), isError: true)
        }
    }

    public func toggleFileViewed(path: String) async {
        guard detail?.capabilities.canToggleFilesViewed == true else { return }
        let nextViewed = !viewedPaths.contains(path)
        viewedMutationGeneration &+= 1
        let generation = viewedMutationGeneration
        pendingViewedOverrides[path] = (desired: nextViewed, generation: generation)
        viewedPaths = applyPendingViewedOverrides(to: confirmedViewedPaths)
        do {
            let serverPaths = try await coordinator.client.setPullRequestFilesViewed(target: target, updates: [path: nextViewed])
            if pendingViewedOverrides[path]?.generation == generation {
                pendingViewedOverrides.removeValue(forKey: path)
            }
            // S1-P1-9: Ignore out-of-order older server snapshots so an earlier completion never
            // overwrites a newer toggle on this or another file.
            if generation >= lastAppliedViewedGeneration {
                lastAppliedViewedGeneration = generation
                confirmedViewedPaths = serverPaths
            }
            viewedPaths = applyPendingViewedOverrides(to: confirmedViewedPaths)
        } catch {
            // S1-P1-9: Roll back ONLY `path` to server-confirmed state (never an optimistic intermediate
            // value and never affecting concurrent toggles on other files).
            if pendingViewedOverrides[path]?.generation == generation {
                pendingViewedOverrides.removeValue(forKey: path)
                viewedPaths = applyPendingViewedOverrides(to: confirmedViewedPaths)
            }
            showFeedback(Self.errorMessage(error, fallback: ForgeText.failedViewed.string()), isError: true)
        }
    }

    private func applyPendingViewedOverrides(to base: Set<String>) -> Set<String> {
        guard !pendingViewedOverrides.isEmpty else { return base }
        var merged = base
        for (path, override) in pendingViewedOverrides {
            if override.desired {
                merged.insert(path)
            } else {
                merged.remove(path)
            }
        }
        return merged
    }

    // MARK: - Mutations & Confirmation

    /// Ties a merge to the commit on screen. A merge queue picks the commit itself and the host refuses a head there,
    /// as it does for auto-merge.
    private func tiedToHead(_ action: PullRequestMutationAction) -> PullRequestMutationAction {
        guard case .merge(let method, nil) = action, let detail, detail.mergeQueue?.enabled != true,
              !detail.entry.headSha.isEmpty else { return action }
        return .merge(method: method, headSha: detail.entry.headSha)
    }

    public func requestConfirmation(for requested: PullRequestMutationAction) {
        let action = tiedToHead(requested)
        askedAboutHead = detail?.entry.headSha
        let singular = ForgeText.term(detail?.entry.changeRequestSingular)
        let num = "#\(target.number)"
        switch action {
        case .merge(let method, _):
            pendingConfirmation = PullRequestActionConfirmation(
                title: ForgeText.mergeTitle.format(GoatL10n.activeLocale, num), message: ForgeText.mergeBody.format(GoatL10n.activeLocale, singular, method.rawValue.lowercased()),
                confirmTitle: ForgeText.mergeWith.format(GoatL10n.activeLocale, method.rawValue), isDestructive: false, action: action
            )
        case .mergeStack(_, let method, let expectedHeads):
            // S1-P1-9: Never ask the user to confirm a stack merge when the environment/transport cannot run it.
            guard supportsStackActions else {
                showFeedback(ForgeText.stackMergeUnsupported.string(), isError: true)
                return
            }
            let layersText = expectedHeads.map { "#\($0.number)" }.joined(separator: " → ")
            let base = stack?.baseBranch ?? detail?.entry.baseBranch ?? "base"
            let title = expectedHeads.count > 1 ? ForgeText.mergeStackTitle.format(GoatL10n.activeLocale, "\(expectedHeads.count)") : ForgeText.mergeTitle.format(GoatL10n.activeLocale, num)
            let msg = ForgeText.mergeStackBody.format(GoatL10n.activeLocale, layersText, base, method.rawValue.lowercased(), num)
            let confirm = expectedHeads.count > 1 ? ForgeText.mergeStackWith.format(GoatL10n.activeLocale, method.rawValue, "\(expectedHeads.count)") : ForgeText.mergeWith.format(GoatL10n.activeLocale, method.rawValue)
            pendingConfirmation = PullRequestActionConfirmation(
                title: title, message: msg, confirmTitle: confirm, isDestructive: false, action: action
            )
        case .enableAutoMerge(let method):
            pendingConfirmation = PullRequestActionConfirmation(
                title: ForgeText.enableAutoTitle.string(), message: ForgeText.enableAutoBody.format(GoatL10n.activeLocale, num, method.rawValue.lowercased()),
                confirmTitle: ForgeText.enableAutoMerge.string(), isDestructive: false, action: action
            )
        case .disableAutoMerge:
            pendingConfirmation = PullRequestActionConfirmation(
                title: ForgeText.disableAutoTitle.string(), message: ForgeText.disableAutoBody.format(GoatL10n.activeLocale, num),
                confirmTitle: ForgeText.disableAutoMerge.string(), isDestructive: false, action: action
            )
        case .close:
            pendingConfirmation = PullRequestActionConfirmation(
                title: ForgeText.closeTitle.format(GoatL10n.activeLocale, singular), message: ForgeText.closeBody.format(GoatL10n.activeLocale, num),
                confirmTitle: ForgeText.closeTerm.format(GoatL10n.activeLocale, singular), isDestructive: true, action: action
            )
        case .reopen:
            pendingConfirmation = PullRequestActionConfirmation(
                title: ForgeText.reopenTitle.format(GoatL10n.activeLocale, singular), message: ForgeText.reopenBody.format(GoatL10n.activeLocale, num),
                confirmTitle: ForgeText.reopenTerm.format(GoatL10n.activeLocale, singular), isDestructive: false, action: action
            )
        case .revert:
            pendingConfirmation = PullRequestActionConfirmation(
                title: ForgeText.revertTitle.format(GoatL10n.activeLocale, singular), message: ForgeText.revertBody.format(GoatL10n.activeLocale, singular, num),
                confirmTitle: ForgeText.revert.string(), isDestructive: true, action: action
            )
        case .deleteBranch:
            let branch = detail?.entry.headBranch ?? ForgeText.headBranch.string()
            pendingConfirmation = PullRequestActionConfirmation(
                title: ForgeText.deleteBranchTitle.string(), message: ForgeText.deleteBranchBody.format(GoatL10n.activeLocale, branch),
                confirmTitle: ForgeText.deleteBranch.string(), isDestructive: true, action: action
            )
        case .approveWorkflows:
            let count = detail?.capabilities.waitingWorkflowsCount ?? 0
            pendingConfirmation = PullRequestActionConfirmation(
                title: ForgeText.approveTitle.string(),
                message: count > 0 ? ForgeText.approveBodyCount.format(GoatL10n.activeLocale, "\(count)", num) : ForgeText.approveBody.format(GoatL10n.activeLocale, num),
                confirmTitle: ForgeText.approveWorkflows.string(), isDestructive: false, action: action
            )
        case .ready, .draft, .updateBranch:
            Task { await runAction(action) }
        }
    }

    /// Takes the action the dialog showed: the dialog clears `pendingConfirmation` before its button's task runs.
    public func confirmPendingAction(_ pending: PullRequestActionConfirmation) async {
        pendingConfirmation = nil
        await runAction(pending.action, seenHead: askedAboutHead)
    }

    public func runAction(_ requested: PullRequestMutationAction) async {
        await runAction(requested, seenHead: detail?.entry.headSha)
    }

    private func runAction(_ requested: PullRequestMutationAction, seenHead: String?) async {
        guard !isPerformingAction else { return }
        var action = tiedToHead(requested)
        if case .mergeStack = action, !supportsStackActions {
            showFeedback(ForgeText.stackMergeUnsupported.string(), isError: true)
            return
        }
        // The queue went away and the page read a new commit while the question was open.
        if requested.mergesWithoutHead, !action.mergesWithoutHead, detail?.entry.headSha != seenHead {
            showFeedback(ForgeText.headChanged.string(), isError: true)
            return
        }
        isPerformingAction = true
        defer { isPerformingAction = false }
        if action.mergesWithoutHead {
            do {
                let now = try await coordinator.client.rereadPullRequest(target)
                detail = now
                coordinator.prStore.upsertDetail(now)
                guard now.entry.headSha == seenHead ?? "" else {
                    showFeedback(ForgeText.headChanged.string(), isError: true)
                    await loadAll()
                    return
                }
                // Without its merge queue the pull request would merge at once, so the commit goes along again.
                action = tiedToHead(requested)
            } catch {
                showFeedback(Self.errorMessage(error, fallback: ForgeText.failedAction.string()), isError: true)
                return
            }
        }
        do {
            let updated = try await coordinator.client.runPullRequestAction(target: target, action: action)
            detail = updated
            coordinator.prStore.upsertDetail(updated)
            coordinator.bumpRefresh(for: target)
            let singular = detail?.entry.changeRequestSingular ?? "pull request"
            showFeedback(Self.actionSuccessMessage(for: action, singular: singular), isError: false)
        } catch {
            showFeedback(Self.errorMessage(error, fallback: ForgeText.failedAction.string()), isError: true)
            // The usual reason is a newer commit, so show it before the person decides again.
            switch action {
            case .merge, .mergeStack: await loadAll()
            default: break
            }
        }
    }

    public func toggleMaintainerEdits() async {
        guard let detail, detail.capabilities.canEditMaintainerEdits, !isPerformingAction else { return }
        isPerformingAction = true
        defer { isPerformingAction = false }
        let next = !detail.maintainerCanModify
        do {
            self.detail = try await coordinator.client.updatePullRequest(target: target, update: PullRequestFieldUpdate(maintainerCanModify: next))
            coordinator.bumpRefresh(for: target)
            showFeedback(next ? ForgeText.maintainerOn.string() : ForgeText.maintainerOff.string(), isError: false)
        } catch {
            showFeedback(Self.errorMessage(error, fallback: ForgeText.failedMaintainer.string()), isError: true)
        }
    }

    public func toggleTaskItem(lineIndex: Int) async {
        guard let detail, detail.capabilities.canEditChangeRequest, canWrite, !isPerformingAction else { return }
        var lines = detail.body.components(separatedBy: "\n")
        guard lines.indices.contains(lineIndex) else { return }
        let line = lines[lineIndex]
        if let range = line.range(of: "- [ ] ") {
            lines[lineIndex] = line.replacingCharacters(in: range, with: "- [x] ")
        } else if let range = line.range(of: "- [x] ") ?? line.range(of: "- [X] ") {
            lines[lineIndex] = line.replacingCharacters(in: range, with: "- [ ] ")
        } else {
            return
        }
        isPerformingAction = true
        defer { isPerformingAction = false }
        do {
            self.detail = try await coordinator.client.updatePullRequest(target: target, update: PullRequestFieldUpdate(body: lines.joined(separator: "\n")))
            coordinator.bumpRefresh(for: target)
        } catch {
            showFeedback(Self.errorMessage(error, fallback: ForgeText.failedChecklist.string()), isError: true)
        }
    }

    public func toggleReaction(subjectID: String?, content: PullRequestReactionKind, reacted: Bool) async {
        guard detail?.capabilities.canReact == true, isConnected else { return }
        do {
            try await coordinator.client.setPullRequestReaction(target: target, subjectID: subjectID, content: content, reacted: reacted)
            applyReactionLocally(subjectID: subjectID, content: content, reacted: reacted)
        } catch {
            showFeedback(Self.errorMessage(error, fallback: ForgeText.failedReaction.string()), isError: true)
        }
    }

    public func showFeedback(_ message: String, isError: Bool) { feedbackMessage = message; feedbackIsError = isError }
    public func clearFeedback() { feedbackMessage = nil; feedbackIsError = false }

    // MARK: - Private Helpers

    private func applyReactionLocally(subjectID: String?, content: PullRequestReactionKind, reacted: Bool) {
        if subjectID == nil, let current = detail {
            detail = PullRequestDetailRecord(
                entry: current.entry, body: current.body, checks: current.checks, checksUrl: current.checksUrl,
                reviewers: current.reviewers, maintainerCanModify: current.maintainerCanModify,
                autoMergeMethod: current.autoMergeMethod, mergeBlockedReason: current.mergeBlockedReason,
                behindBy: current.behindBy, reactions: Self.toggledReactions(current.reactions, content: content, reacted: reacted),
                capabilities: current.capabilities, isConnected: current.isConnected, mergeQueue: current.mergeQueue
            )
        } else if let subjectID, let currentActivity = activity {
            let nextComments = currentActivity.comments.map { comment -> PullRequestActivityComment in
                guard comment.id == subjectID else { return comment }
                var copy = comment
                copy.reactions = Self.toggledReactions(comment.reactions, content: content, reacted: reacted)
                return copy
            }
            activity = PullRequestActivityRecord(
                comments: nextComments, discussions: currentActivity.discussions, commits: currentActivity.commits,
                prReactions: currentActivity.prReactions, truncated: currentActivity.truncated
            )
        }
    }

    private static func toggledReactions(
        _ list: [PullRequestReactionSummary],
        content: PullRequestReactionKind,
        reacted: Bool
    ) -> [PullRequestReactionSummary] {
        var next = list
        if let idx = next.firstIndex(where: { $0.content == content }) {
            let delta = reacted ? (next[idx].viewerHasReacted ? 0 : 1) : (next[idx].viewerHasReacted ? -1 : 0)
            let count = max(0, next[idx].count + delta)
            if count == 0 { next.remove(at: idx) } else { next[idx] = PullRequestReactionSummary(content: content, count: count, viewerHasReacted: reacted) }
        } else if reacted {
            next.append(PullRequestReactionSummary(content: content, count: 1, viewerHasReacted: true))
        }
        return next
    }

    private nonisolated static func captureResult<T: Sendable>(
        _ operation: @Sendable () async throws -> T
    ) async -> Result<T, any Error> {
        do { return .success(try await operation()) } catch { return .failure(error) }
    }

    public static func actionSuccessMessage(
        for action: PullRequestMutationAction,
        singular: String = "pull request"
    ) -> String {
        let term = ForgeText.term(singular)
        switch action {
        case .merge: return ForgeText.didMerge.sentence(term)
        case .mergeStack: return ForgeText.didMergeStack.string()
        case .enableAutoMerge: return ForgeText.didEnableAuto.string()
        case .disableAutoMerge: return ForgeText.didDisableAuto.string()
        case .close: return ForgeText.didClose.sentence(term)
        case .reopen: return ForgeText.didReopen.sentence(term)
        case .ready: return ForgeText.didMarkReady.string()
        case .draft: return ForgeText.didConvertToDraft.string()
        case .revert: return ForgeText.didRevert.format(GoatL10n.activeLocale, term)
        case .deleteBranch: return ForgeText.didDeleteBranch.string()
        case .approveWorkflows: return ForgeText.didApproveWorkflows.string()
        case .updateBranch: return ForgeText.didUpdateBranch.string()
        }
    }

    private static func errorMessage(_ error: any Error, fallback: String) -> String {
        let raw = ((error as? any LocalizedError)?.errorDescription ?? error.localizedDescription)
            .trimmingCharacters(in: .whitespacesAndNewlines)
        return raw.isEmpty ? fallback : raw
    }

    // MARK: - PAR-11 Live PR Subscription & PAR-13 Diff File Contents

    public private(set) var liveUpdateCount: Int = 0
    /// The last state the host sent that is on screen, kept while the screen is covered.
    @ObservationIgnored private var lastLiveDetailJSON: String?
    @ObservationIgnored private var detailLoadCount = 0

    /// Subscribes to `subscribe_pull_request` for this PR while the detail screen is mounted;
    /// cancels cleanly and emits `unsubscribe` on view disappear.
    public func observeLivePullRequest() async {
        guard let liveSubs = coordinator.underlyingClient as? any GoatLiveSubscriptionsClientProtocol else {
            return
        }
        var isFirst = true
        for await event in liveSubs.subscribePullRequest(target: target) {
            if Task.isCancelled { break }
            guard event.rawDetailJSON != lastLiveDetailJSON else { isFirst = false; continue }
            // The first snapshot of a stay repeats what was just loaded, unless the pull request changed while another screen
            // covered this one and nobody listened.
            if isFirst, let detail, !showsOlderState(than: event, detail) {
                isFirst = false
                lastLiveDetailJSON = event.rawDetailJSON
                continue
            }
            isFirst = false
            liveUpdateCount &+= 1
            let loads = detailLoadCount
            await loadAll()
            // A read that failed leaves the change to the next snapshot or visit.
            if detailLoadCount != loads { lastLiveDetailJSON = event.rawDetailJSON }
        }
    }

    private func showsOlderState(than event: LivePullRequestSubscriptionEvent, _ detail: PullRequestDetailRecord) -> Bool {
        guard let root = LiveGoatCoreClientProjections.parseJSONObject(event.rawDetailJSON) else { return true }
        let live = LiveGoatCoreClient.parsePullRequestDetailRecord(root, target: target, environmentLabel: detail.entry.environmentLabel)
        // A comment changes nothing but the time.
        let namesUpdate = (root["summary"] as? [String: Any])?["updatedAt"] is String
        return live.differsInContent(from: detail) || (namesUpdate && live.entry.updatedAtMs != detail.entry.updatedAtMs)
    }

    /// Loads full old/new diff file contents via `pull_request_diff_file_contents` (`PAR-13`).
    public func loadDiffFileContents(
        commit: String? = nil,
        changeType: PullRequestDiffChangeType,
        oldPath: String,
        newPath: String
    ) async throws -> PullRequestDiffFileContentsSnapshot {
        guard let ops = coordinator.underlyingClient as? any GoatGitAndWorkspaceOpsClientProtocol else {
            throw GoatCoreError.coreBindingNotAttached(operation: "loadPullRequestDiffFileContents")
        }
        return try await ops.loadPullRequestDiffFileContents(
            target: target,
            commit: commit,
            changeType: changeType,
            oldPath: oldPath,
            newPath: newPath
        )
    }
}
