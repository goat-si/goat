import Foundation
import Observation

@Observable
@MainActor
public final class PullRequestsViewModel {
    public let coordinator: PullRequestCoordinatorStore

    public var searchQuery: String = "" {
        didSet {
            if searchQuery != oldValue {
                scheduleOffMainActorFilter()
            }
        }
    }
    public var selectedSavedViewID: String?
    public var pendingConfirmation: PendingPullRequestListConfirmation?
    public var activeAlert: PullRequestListAlert?

    public private(set) var loadState: PullRequestsListLoadState = .idle
    public private(set) var isRefreshing: Bool = false
    public private(set) var isLoadingMore: Bool = false
    public private(set) var loadMoreError: String?
    public private(set) var rawEntries: [PullRequestListEntry] = []
    public private(set) var nextCursor: String?
    public private(set) var environments: [PullRequestEnvironmentOption] = []
    public private(set) var projects: [PullRequestProjectOption] = []
    public private(set) var knownLabels: [String] = []
    public private(set) var knownAuthors: [String] = []
    public private(set) var labelColorsByLowercasedName: [String: String] = [:]
    public private(set) var listErrors: [String] = []
    public private(set) var hasProviders: Bool = true
    public private(set) var hasLoadedOnce: Bool = false
    public private(set) var busyEntryKey: String?
    public private(set) var lastExecutedSearchQuery: String = ""
    public private(set) var lastLoadedFiltersDocument: PullRequestListFiltersDocument?

    private struct FilterSignature: Equatable {
        let entries: [PullRequestListEntry]
        let controls: PullRequestListControls
        let query: String
        let environmentId: String?
    }

    private var cachedFilteredEntries: [PullRequestListEntry] = []
    @ObservationIgnored private var cachedFilterSignature: FilterSignature?
    @ObservationIgnored private var filterGeneration: UInt64 = 0
    @ObservationIgnored private var filterTask: Task<Void, Never>?
    @ObservationIgnored private var scheduledLoadTask: Task<Void, Never>?
    @ObservationIgnored private var activeScheduledLoadToken: UInt64?
    @ObservationIgnored private var nextScheduledLoadToken: UInt64 = 0
    @ObservationIgnored private var listGeneration: UInt64 = 0
    @ObservationIgnored private var facetsEnvironmentID: String?
    /// Ephemeral online fallback environment used when the persisted `preferences.selectedEnvironmentId`
    /// is offline while an online host exists — never mutates persisted `UserDefaults` on transient blips.
    private var ephemeralOnlineFallbackEnvironmentId: String?

    public init(
        coordinator: PullRequestCoordinatorStore,
        initialPage: PullRequestListPage? = nil
    ) {
        self.coordinator = coordinator
        if let initialPage {
            applyPageLocally(initialPage, appending: false)
            hasLoadedOnce = true
            loadState = .loaded
            scheduleOffMainActorSyncAndFilter(replacingAll: true)
        }
    }

    public convenience init(client: any GoatCoreClientProtocol) {
        self.init(coordinator: PullRequestCoordinatorStore(client: client))
    }

    public var client: PullRequestRoutingClient {
        coordinator.client
    }

    public var preferences: PullRequestPreferencesStore {
        coordinator.preferences
    }

    public var selectedEnvironmentId: String? {
        if let fallback = ephemeralOnlineFallbackEnvironmentId, !fallback.isEmpty,
           environments.isEmpty || environments.contains(where: { $0.id == fallback && $0.isConnected }) {
            return fallback
        }
        guard let stored = preferences.selectedEnvironmentId, !stored.isEmpty else { return nil }
        if environments.isEmpty || environments.contains(where: { $0.id == stored }) {
            return stored
        }
        return nil
    }

    public var activeControls: PullRequestListControls {
        preferences.filtersDocument.controls(for: selectedEnvironmentId)
    }

    public var filteredEntries: [PullRequestListEntry] {
        let signature = currentFilterSignature()
        if cachedFilterSignature == signature {
            return cachedFilteredEntries
        }
        // Never invoke synchronous `PrStoreHandle` FFI or lock acquisition on MainActor during SwiftUI body evaluation;
        // serve pure-Swift projection immediately while off-MainActor Rust reconciliation catches up (`P1-6`).
        return PullRequestFilterRules.filterList(
            signature.entries,
            controls: signature.controls,
            query: signature.query,
            environmentId: signature.environmentId
        )
    }

    private func currentFilterSignature() -> FilterSignature {
        FilterSignature(
            entries: rawEntries,
            controls: activeControls,
            query: searchQuery,
            environmentId: selectedEnvironmentId
        )
    }

    private func syncAndFilterOffMainActor(replacingAll: Bool) async {
        filterGeneration &+= 1
        let gen = filterGeneration
        filterTask?.cancel()
        filterTask = nil
        let signature = currentFilterSignature()
        let store = coordinator.prStore
        let filtered = await store.syncAndFilterOffMainActor(
            signature.entries,
            replacingAll: replacingAll,
            controls: signature.controls,
            query: signature.query,
            environmentId: signature.environmentId
        )
        guard !Task.isCancelled, gen == filterGeneration, signature == currentFilterSignature() else { return }
        cachedFilteredEntries = filtered
        cachedFilterSignature = signature
    }

    private func scheduleOffMainActorSyncAndFilter(replacingAll: Bool) {
        filterGeneration &+= 1
        let gen = filterGeneration
        filterTask?.cancel()
        let signature = currentFilterSignature()
        let store = coordinator.prStore
        filterTask = Task { @MainActor [weak self] in
            let filtered = await store.syncAndFilterOffMainActor(
                signature.entries,
                replacingAll: replacingAll,
                controls: signature.controls,
                query: signature.query,
                environmentId: signature.environmentId
            )
            guard let self, !Task.isCancelled, gen == self.filterGeneration, signature == self.currentFilterSignature() else {
                return
            }
            self.cachedFilteredEntries = filtered
            self.cachedFilterSignature = signature
        }
    }

    private func scheduleOffMainActorFilter() {
        filterGeneration &+= 1
        let gen = filterGeneration
        filterTask?.cancel()
        let signature = currentFilterSignature()
        let store = coordinator.prStore
        filterTask = Task { @MainActor [weak self] in
            let filtered = await store.filterEntriesOffMainActor(
                signature.entries,
                controls: signature.controls,
                query: signature.query,
                environmentId: signature.environmentId
            )
            guard let self, !Task.isCancelled, gen == self.filterGeneration, signature == self.currentFilterSignature() else {
                return
            }
            self.cachedFilteredEntries = filtered
            self.cachedFilterSignature = signature
        }
    }

    public var visibleProjects: [PullRequestProjectOption] {
        guard let envID = selectedEnvironmentId else { return projects }
        return projects.filter { $0.environmentId == envID }
    }

    public var targetEnvironmentIDs: [String] {
        environments
            .filter { env in
                if let selected = selectedEnvironmentId, env.id != selected { return false }
                if let projEnv = activeControls.projectEnvironmentId, !projEnv.isEmpty, env.id != projEnv {
                    return false
                }
                return true
            }
            .map(\.id)
    }

    public var connectedEnvironmentIDs: [String] {
        let targets = Set(targetEnvironmentIDs)
        return environments
            .filter { targets.contains($0.id) && $0.isConnected }
            .map(\.id)
    }

    public var hasMore: Bool {
        nextCursor != nil
    }

    public var savedViewScope: PullRequestSavedViewScope {
        PullRequestSavedViewScope(
            environmentId: selectedEnvironmentId,
            controls: activeControls,
            query: searchQuery
        )
    }

    public var emptyReason: PullRequestListEmptyReason {
        if case .failed(let message) = loadState {
            return .error(message)
        }
        if !listErrors.isEmpty {
            return .error(listErrors.map { PullRequestErrorText.known($0) }.joined(separator: "\n"))
        }
        if environments.isEmpty && hasLoadedOnce {
            return .connectEnvironment
        }
        if !targetEnvironmentIDs.isEmpty && connectedEnvironmentIDs.isEmpty {
            return .environmentOffline
        }
        let trimmedQuery = searchQuery.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmedQuery.isEmpty && hasLoadedOnce && !hasProviders {
            if let projectId = activeControls.projectId, !projectId.isEmpty {
                return .unavailableForProject
            }
            return .noRepositories
        }
        if !trimmedQuery.isEmpty {
            return .noSearchResults
        }
        return .noMatchingPullRequests
    }

    public func canMutateEntry(_ entry: PullRequestListEntry) -> Bool {
        guard entry.canWrite else { return false }
        if environments.isEmpty { return true }
        return connectedEnvironmentIDs.contains(entry.environmentId)
    }

    // MARK: - Loading & Pagination

    /// Schedules a list reload, cancelling any superseded scheduled reload task first.
    @discardableResult
    public func scheduleLoad(refresh: Bool = false) -> Task<Void, Never> {
        scheduledLoadTask?.cancel()
        nextScheduledLoadToken &+= 1
        let token = nextScheduledLoadToken
        activeScheduledLoadToken = token
        let task = Task { [weak self] in
            guard let self, !Task.isCancelled else { return }
            defer {
                if self.activeScheduledLoadToken == token {
                    self.scheduledLoadTask = nil
                    self.activeScheduledLoadToken = nil
                }
            }
            await self.performLoad(refresh: refresh, scheduledToken: token)
        }
        scheduledLoadTask = task
        return task
    }

    /// Cancels any pending scheduled reload or off-MainActor filter task (e.g. on view disappear).
    public func cancelPendingLoad() {
        scheduledLoadTask?.cancel()
        scheduledLoadTask = nil
        activeScheduledLoadToken = nil
        filterTask?.cancel()
        filterTask = nil
    }

    public func load(refresh: Bool = false) async {
        await performLoad(refresh: refresh, scheduledToken: nil)
    }

    private func performLoad(refresh: Bool, scheduledToken: UInt64?, allowOnlineFallback: Bool = true) async {
        guard !Task.isCancelled else { return }
        if let scheduledToken {
            guard activeScheduledLoadToken == scheduledToken else { return }
        } else {
            scheduledLoadTask?.cancel()
            scheduledLoadTask = nil
            activeScheduledLoadToken = nil
        }
        listGeneration &+= 1
        let gen = listGeneration
        let querySnapshot = searchQuery
        let trimmedQuery = querySnapshot.trimmingCharacters(in: .whitespacesAndNewlines)
        let previousState = loadState
        lastLoadedFiltersDocument = preferences.filtersDocument
        if !hasLoadedOnce {
            loadState = .loading
        }
        loadMoreError = nil

        let requestedEnvID = selectedEnvironmentId
        let request = PullRequestListRequest(
            environmentId: requestedEnvID,
            controls: activeControls,
            query: trimmedQuery,
            cursor: nil,
            limit: 30,
            refresh: refresh
        )

        do {
            let page = try await client.loadPullRequestList(request: request)
            if Task.isCancelled {
                restoreCancelledState(generation: gen, previousState: previousState)
                return
            }
            guard gen == listGeneration else { return }
            if allowOnlineFallback,
               let storedEnvID = preferences.selectedEnvironmentId, !storedEnvID.isEmpty,
               page.environments.contains(where: { $0.id == storedEnvID && $0.isConnected }) {
                ephemeralOnlineFallbackEnvironmentId = nil
            } else if allowOnlineFallback,
                      let requestedEnvID,
                      let fallbackEnv = PullRequestEnvironmentFallback.resolveListEnvironment(
                          selectedEnvironmentId: requestedEnvID,
                          environments: page.environments
                      ),
                      fallbackEnv != requestedEnvID {
                // Keep fallback ephemeral so persisted `UserDefaults` preference survives transient blips.
                ephemeralOnlineFallbackEnvironmentId = fallbackEnv
                await performLoad(refresh: refresh, scheduledToken: nil, allowOnlineFallback: false)
                return
            }
            applyPageLocally(page, appending: false)
            await syncAndFilterOffMainActor(replacingAll: true)
            guard gen == listGeneration else { return }
            lastExecutedSearchQuery = querySnapshot
            hasLoadedOnce = true
            loadState = .loaded
            await hydrateMissingStats(for: page.items, generation: gen)
        } catch is CancellationError {
            restoreCancelledState(generation: gen, previousState: previousState)
        } catch {
            if Task.isCancelled {
                restoreCancelledState(generation: gen, previousState: previousState)
                return
            }
            guard gen == listGeneration else { return }
            loadState = .failed(PullRequestErrorText.message(error))
        }
    }

    public func pullToRefresh() async {
        guard !isRefreshing else { return }
        scheduledLoadTask?.cancel()
        scheduledLoadTask = nil
        activeScheduledLoadToken = nil
        isRefreshing = true
        defer { isRefreshing = false }

        var envIDs = connectedEnvironmentIDs.isEmpty ? targetEnvironmentIDs : connectedEnvironmentIDs
        if envIDs.isEmpty, let selected = selectedEnvironmentId {
            envIDs = [selected]
        }
        for envID in envIDs {
            try? await client.invalidatePullRequests(environmentID: envID, reference: nil)
        }
        await load(refresh: true)
    }

    public func loadMore(retry: Bool = false) async {
        guard !isLoadingMore, let cursor = nextCursor else { return }
        if !retry, loadMoreError != nil { return }
        isLoadingMore = true
        loadMoreError = nil
        let gen = listGeneration
        defer { isLoadingMore = false }

        let request = PullRequestListRequest(
            environmentId: selectedEnvironmentId,
            controls: activeControls,
            query: searchQuery.trimmingCharacters(in: .whitespacesAndNewlines),
            cursor: cursor,
            limit: 30,
            refresh: false
        )
        do {
            let page = try await client.loadPullRequestList(request: request)
            guard gen == listGeneration else { return }
            applyPageLocally(page, appending: true)
            if page.nextCursor != nil { loadMoreError = page.errors.first.map { PullRequestErrorText.known($0) } }
            await syncAndFilterOffMainActor(replacingAll: false)
        } catch is CancellationError {
            return
        } catch {
            guard gen == listGeneration else { return }
            loadMoreError = PullRequestErrorText.message(error)
        }
    }

    // MARK: - Filter & View Controls

    public func selectEnvironment(_ environmentId: String?) async {
        ephemeralOnlineFallbackEnvironmentId = nil
        preferences.selectEnvironment(environmentId)
        await load()
    }

    public func updateControls(_ mutate: (inout PullRequestListControls) -> Void) async {
        preferences.updateControls(for: selectedEnvironmentId, mutate)
        await load()
    }

    public func resetFilters(clearEnvironment: Bool = false) async {
        if clearEnvironment { ephemeralOnlineFallbackEnvironmentId = nil }
        preferences.resetFilters(clearEnvironment: clearEnvironment)
        await load()
    }

    public func applySavedView(_ view: PullRequestSavedView) async {
        ephemeralOnlineFallbackEnvironmentId = nil
        preferences.applySavedView(view)
        selectedSavedViewID = view.id
        searchQuery = view.query.trimmingCharacters(in: .whitespacesAndNewlines)
        await load()
    }

    public func filterSearchParams(for kind: GoatPullRequestFilterSearchParams.Kind) -> GoatPullRequestFilterSearchParams {
        let suggestions: [String] = switch kind {
        case .labels: knownLabels
        case .authors: knownAuthors
        case .references: []
        }
        return GoatPullRequestFilterSearchParams(
            kind: kind,
            environmentId: selectedEnvironmentId,
            environmentIds: targetEnvironmentIDs,
            suggestions: suggestions,
            labelColors: labelColorsByLowercasedName
        )
    }

    // MARK: - Row Quick Actions

    public func requestMutationConfirmation(
        for entry: PullRequestListEntry,
        mutation: PullRequestMutationAction
    ) {
        pendingConfirmation = PendingPullRequestListConfirmation(entry: entry, mutation: mutation)
    }

    public func cancelConfirmation() {
        pendingConfirmation = nil
    }

    /// Takes the action the dialog showed: the dialog clears `pendingConfirmation` before its button's task runs.
    public func confirmPendingAction(_ pending: PendingPullRequestListConfirmation) async {
        pendingConfirmation = nil
        await performMutation(entry: pending.entry, action: pending.mutation)
    }

    public func prepareRequestReview(for entry: PullRequestListEntry) async -> GoatPullRequestTarget? {
        guard busyEntryKey == nil else { return nil }
        busyEntryKey = entry.id
        defer { busyEntryKey = nil }
        do {
            let detail = try await client.loadPullRequestDetailV2(target: entry.target)
            guard (detail.entry.state == .open || detail.entry.state == .draft),
                  detail.capabilities.requestReviewers,
                  detail.capabilities.canWrite
            else {
                activeAlert = PullRequestListAlert(
                    title: GoatL10n.sourceText("Couldn't update this \(ForgeText.term(entry.changeRequestSingular))"),
                    message: GoatL10n.sourceText("Review requests aren't available for this \(ForgeText.term(entry.changeRequestSingular)).")
                )
                return nil
            }
            return entry.target
        } catch {
            activeAlert = PullRequestListAlert(
                title: GoatL10n.sourceText("Couldn't update this \(ForgeText.term(entry.changeRequestSingular))"),
                message: PullRequestErrorText.message(error)
            )
            return nil
        }
    }

    public func performMutation(entry: PullRequestListEntry, action: PullRequestMutationAction) async {
        guard busyEntryKey == nil else { return }
        busyEntryKey = entry.id
        defer { busyEntryKey = nil }
        do {
            let detail = try await client.loadPullRequestDetailV2(target: entry.target)
            guard detail.capabilities.canWrite else {
                activeAlert = PullRequestListAlert(
                    title: GoatL10n.sourceText("Couldn't update this \(ForgeText.term(entry.changeRequestSingular))"),
                    message: GoatL10n.sourceText("This action isn't available for this \(ForgeText.term(entry.changeRequestSingular)).")
                )
                return
            }
            let updated = try await client.runPullRequestAction(target: entry.target, action: action)
            await replaceEntry(updated.entry)
            coordinator.bumpRefresh(for: entry.target)
        } catch {
            activeAlert = PullRequestListAlert(
                title: GoatL10n.sourceText("Couldn't update this \(ForgeText.term(entry.changeRequestSingular))"),
                message: PullRequestErrorText.message(error)
            )
        }
    }

    // MARK: - Internal Helpers

    private func restoreCancelledState(generation: UInt64, previousState: PullRequestsListLoadState) {
        guard generation == listGeneration else { return }
        if hasLoadedOnce {
            loadState = .loaded
        } else if case .loading = previousState {
            loadState = .idle
        } else {
            loadState = previousState
        }
    }

    /// Hydrates diff counts for visible PR rows that arrived with `0+0` (RN `usePullRequestList.ts:272-298`).
    private func hydrateMissingStats(for loadedEntries: [PullRequestListEntry], generation: UInt64) async {
        let missing = Array(loadedEntries.filter { $0.additions == 0 && $0.deletions == 0 }.prefix(8))
        guard !missing.isEmpty else { return }
        let byEnv = Dictionary(grouping: missing, by: \.environmentId)
        var didUpdateStats = false
        for (envID, envEntries) in byEnv {
            let refs = envEntries.map {
                PullRequestReference(projectId: $0.projectId, repository: $0.repository, number: $0.number, host: $0.host)
            }
            guard let stats = try? await client.loadPullRequestListStats(environmentID: envID, refs: refs),
                  generation == listGeneration,
                  !stats.isEmpty else { continue }
            rawEntries = rawEntries.map { item in
                let ref = PullRequestReference(projectId: item.projectId, repository: item.repository, number: item.number, host: item.host)
                guard item.environmentId == envID, let counts = stats[ref.key] else { return item }
                return item.updating(
                    additions: counts.additions,
                    deletions: counts.deletions,
                    changedFiles: counts.changedFiles > 0 ? counts.changedFiles : item.changedFiles
                )
            }
            didUpdateStats = true
        }
        if didUpdateStats, generation == listGeneration {
            scheduleOffMainActorSyncAndFilter(replacingAll: false)
        }
    }

    private func applyPageLocally(_ page: PullRequestListPage, appending: Bool) {
        if appending {
            var existingKeys = Set(rawEntries.map(\.id))
            for item in page.items where existingKeys.insert(item.id).inserted {
                rawEntries.append(item)
            }
        } else {
            rawEntries = page.items
            environments = page.environments
            projects = page.projects
            listErrors = page.errors
            hasProviders = page.hasProviders
        }
        let signature = currentFilterSignature()
        cachedFilteredEntries = PullRequestFilterRules.filterList(
            signature.entries,
            controls: signature.controls,
            query: signature.query,
            environmentId: signature.environmentId
        )
        cachedFilterSignature = nil
        nextCursor = page.nextCursor
        mergeFacets(from: page)
    }

    private func mergeFacets(from page: PullRequestListPage) {
        let envID = selectedEnvironmentId
        let reset = facetsEnvironmentID != envID
        facetsEnvironmentID = envID

        var labels = reset ? [] : knownLabels
        var authors = reset ? [] : knownAuthors
        var colors = reset ? [:] : labelColorsByLowercasedName

        for item in page.labelFacets {
            labels.append(item.name)
            if let color = item.color, !color.isEmpty {
                colors[item.name.lowercased()] = color
            }
        }
        for entry in page.items {
            for label in entry.labels {
                labels.append(label.name)
                if let color = label.color, !color.isEmpty {
                    colors[label.name.lowercased()] = color
                }
            }
            if let login = entry.author?.login, !login.isEmpty {
                authors.append(login)
            }
        }
        authors.append(contentsOf: page.authorFacets)

        knownLabels = PullRequestListFormatting.distinctIgnoringCase(labels).sorted {
            $0.localizedCaseInsensitiveCompare($1) == .orderedAscending
        }
        knownAuthors = PullRequestListFormatting.distinctIgnoringCase(authors).sorted {
            $0.localizedCaseInsensitiveCompare($1) == .orderedAscending
        }
        labelColorsByLowercasedName = colors
    }

    private func replaceEntry(_ updated: PullRequestListEntry) async {
        if let idx = rawEntries.firstIndex(where: { $0.id == updated.id }) {
            rawEntries[idx] = updated
        }
        await syncAndFilterOffMainActor(replacingAll: false)
    }

    // MARK: - PAR-11 Live PR Refresh Subscription

    public private(set) var lastRefreshEpoch: UInt64?

    /// Subscribes to `subscribe_pull_request_refreshes` while `PullRequestsView` is visible;
    /// cancels cleanly and emits `unsubscribe` when the view disappears or environment changes.
    public func observeLiveRefreshes() async {
        guard let liveSubs = coordinator.underlyingClient as? any GoatLiveSubscriptionsClientProtocol else {
            return
        }
        lastRefreshEpoch = nil
        let targetEnv = preferences.filtersDocument.environmentId
        for await event in liveSubs.subscribePullRequestRefreshes(environmentID: targetEnv) {
            if Task.isCancelled { break }
            if let previous = lastRefreshEpoch {
                guard event.epoch != previous else { continue }
                lastRefreshEpoch = event.epoch
                await load(refresh: true)
            } else {
                // Record the initial epoch baseline on subscribe without double-loading; subsequent
                // changes bypass the 20s list cache via `refresh: true`.
                lastRefreshEpoch = event.epoch
            }
        }
    }
}
