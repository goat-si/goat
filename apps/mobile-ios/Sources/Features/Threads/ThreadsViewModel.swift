import Foundation
import Observation

/// Presentation ViewModel for the Threads tab supporting FTS-ready search, project-grouped vs flat mode,
/// machine/project/status/`OwnedAgentsOnly` filters, pin/archive/unarchive reverse states, and keyset pagination.
@Observable
@MainActor
public final class ThreadsViewModel {
    public var searchQuery: String = ""
    public var isSearchPresented: Bool = false
    public var filterScope: ThreadsFilterScope = .all
    public var layoutMode: ThreadsLayoutMode = .grouped
    public var selectedMachineID: String?
    public var selectedProjectName: String?
    public var ownedAgentsOnly: Bool = false

    public private(set) var pagedItems: [ThreadSummary] = []
    public private(set) var nextCursor: String?
    public private(set) var hasMore: Bool = false
    public private(set) var isLoadingMore: Bool = false
    public private(set) var hasSyncedRemoteSearch: Bool = false
    public private(set) var actionErrorMessage: String?

    public var isNewThreadSheetPresented: Bool = false
    public var composeBotID: String?
    public var composePromptText: String = ""
    public private(set) var composeState: BotQuickLaunchState = .idle
    private var searchGeneration: UInt64 = 0
    private var composeGeneration: UInt64 = 0

    public init() {}

    public var hasActiveFilters: Bool {
        selectedMachineID != nil
            || selectedProjectName != nil
            || filterScope != .all
            || ownedAgentsOnly
    }

    public func toggleSearch() {
        if isSearchPresented {
            isSearchPresented = false
            if !searchQuery.isEmpty {
                searchQuery = ""
            }
        } else {
            isSearchPresented = true
        }
    }

    public var activeSearchQuery: ThreadSearchQuery {
        let runStates: Set<ThreadRunState>? = (filterScope == .active) ? [.running, .needsApproval] : nil
        return ThreadSearchQuery(
            query: searchQuery.trimmingCharacters(in: .whitespacesAndNewlines),
            machineID: selectedMachineID,
            runState: nil,
            runStates: runStates,
            ownedAgentsOnly: ownedAgentsOnly,
            includeArchived: filterScope == .archived,
            cursor: nil,
            limit: 20
        )
    }

    public func availableProjects(from threads: [ThreadSummary]) -> [String] {
        var seen = Set<String>()
        var result: [String] = []
        for thread in threads where !thread.projectName.isEmpty {
            if seen.insert(thread.projectName).inserted {
                result.append(thread.projectName)
            }
        }
        return result
    }

    public func resolvedThreads(from snapshotThreads: [ThreadSummary]) -> [ThreadSummary] {
        let base = hasSyncedRemoteSearch ? pagedItems : snapshotThreads
        return filteredThreads(from: base)
    }

    public func filteredThreads(from threads: [ThreadSummary]) -> [ThreadSummary] {
        let scoped = threads.filter { thread in
            if ownedAgentsOnly && !thread.isOwnedAgent {
                return false
            }
            if let selectedMachineID, !selectedMachineID.isEmpty, thread.machineID != selectedMachineID {
                return false
            }
            if let selectedProjectName, !selectedProjectName.isEmpty, thread.projectName != selectedProjectName {
                return false
            }
            switch filterScope {
            case .all:
                return !thread.isArchived
            case .active:
                return !thread.isArchived && (thread.runState == .running || thread.runState == .needsApproval)
            case .pinned:
                return !thread.isArchived && thread.isPinned
            case .archived:
                return thread.isArchived
            }
        }
        let trimmed = searchQuery.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return scoped }
        return scoped.filter {
            $0.title.localizedCaseInsensitiveContains(trimmed)
                || $0.projectName.localizedCaseInsensitiveContains(trimmed)
                || $0.previewText.localizedCaseInsensitiveContains(trimmed)
                || $0.machineName.localizedCaseInsensitiveContains(trimmed)
        }
    }

    public func groupedByProject(from threads: [ThreadSummary]) -> [(project: String, items: [ThreadSummary])] {
        let filtered = filteredThreads(from: threads)
        var order: [String] = []
        var map: [String: [ThreadSummary]] = [:]
        for item in filtered {
            if map[item.projectName] == nil {
                order.append(item.projectName)
            }
            map[item.projectName, default: []].append(item)
        }
        return order.map { ($0, map[$0] ?? []) }
    }

    public func executeSearch(using client: any GoatCoreClientProtocol) async {
        searchGeneration &+= 1
        let gen = searchGeneration
        nextCursor = nil
        hasMore = false
        actionErrorMessage = nil
        do {
            let page = try await client.searchThreads(query: activeSearchQuery)
            guard gen == searchGeneration else { return }
            pagedItems = page.items
            nextCursor = page.nextCursor
            hasMore = page.hasMore
            hasSyncedRemoteSearch = true
        } catch {
            guard gen == searchGeneration else { return }
            actionErrorMessage = error.localizedDescription
        }
    }

    /// Invalidates cached remote search pages and stale machine filters whenever the host list
    /// or active host changes (preventing removed-machine rows from lingering).
    public func invalidateForMachineChange(validMachineIDs: Set<String>) {
        searchGeneration &+= 1
        pagedItems = []
        nextCursor = nil
        hasMore = false
        hasSyncedRemoteSearch = false
        if let selected = selectedMachineID, !validMachineIDs.contains(selected) {
            selectedMachineID = nil
        }
    }

    public func loadMore(using client: any GoatCoreClientProtocol) async {
        guard !isLoadingMore, let cursor = nextCursor else { return }
        let gen = searchGeneration
        isLoadingMore = true
        actionErrorMessage = nil
        defer { isLoadingMore = false }

        let nextQuery = ThreadSearchQuery(
            query: activeSearchQuery.query,
            machineID: activeSearchQuery.machineID,
            runState: activeSearchQuery.runState,
            runStates: activeSearchQuery.runStates,
            ownedAgentsOnly: activeSearchQuery.ownedAgentsOnly,
            includeArchived: activeSearchQuery.includeArchived,
            cursor: cursor,
            limit: activeSearchQuery.limit
        )
        do {
            let page = try await client.searchThreads(query: nextQuery)
            guard gen == searchGeneration else { return }
            var seen = Set(pagedItems.map(\.id))
            var merged = pagedItems
            for item in page.items where !seen.contains(item.id) {
                seen.insert(item.id)
                merged.append(item)
            }
            pagedItems = merged
            nextCursor = page.nextCursor
            hasMore = page.hasMore
            hasSyncedRemoteSearch = true
        } catch {
            guard gen == searchGeneration else { return }
            actionErrorMessage = error.localizedDescription
        }
    }

    public func togglePin(thread: ThreadSummary, using client: any GoatCoreClientProtocol) async -> ThreadSummary? {
        actionErrorMessage = nil
        do {
            let updated = try await client.setThreadPinned(threadID: thread.id, isPinned: !thread.isPinned)
            replacePagedItem(updated)
            return updated
        } catch {
            actionErrorMessage = error.localizedDescription
            return nil
        }
    }

    public func toggleArchive(thread: ThreadSummary, using client: any GoatCoreClientProtocol) async -> ThreadSummary? {
        actionErrorMessage = nil
        do {
            let updated = try await client.setThreadArchived(threadID: thread.id, isArchived: !thread.isArchived)
            replacePagedItem(updated)
            return updated
        } catch {
            actionErrorMessage = error.localizedDescription
            return nil
        }
    }

    public func resolvePrimaryHeaderAction(snapshot: WorkspaceSnapshot?) -> ThreadsPrimaryHeaderAction {
        guard let snapshot, let activeMachine = snapshot.activeMachine, !snapshot.bots.isEmpty else {
            return .pairMachine
        }
        let defaultBot = snapshot.bots.first(where: {
            $0.isOwnedAgent && ($0.machineName == activeMachine.name || $0.machineName == activeMachine.id)
        })
            ?? snapshot.bots.first(where: {
                $0.machineName == activeMachine.name || $0.machineName == activeMachine.id
            })
            ?? snapshot.bots.first(where: \.isOwnedAgent)
            ?? snapshot.bots[0]
        return .composeNewThread(defaultBot: defaultBot, availableBots: snapshot.bots)
    }

    public func beginNewThreadCompose(defaultBot: BotRosterItem) {
        composeGeneration &+= 1
        composeBotID = defaultBot.id
        composePromptText = ""
        composeState = .idle
        isNewThreadSheetPresented = true
    }

    public func cancelNewThreadCompose() {
        if composeState == .launching {
            composeGeneration &+= 1
            composeState = .idle
        }
    }

    public func submitNewThread(using client: any GoatCoreClientProtocol) async -> ThreadSummary? {
        guard composeState != .launching else { return nil }
        guard let botID = composeBotID, !botID.isEmpty else {
            composeState = .failed("Select a bot before starting a new thread.")
            return nil
        }
        let trimmed = composePromptText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            composeState = .failed("Enter a prompt to start a new thread.")
            return nil
        }
        composeGeneration &+= 1
        let gen = composeGeneration
        composeState = .launching
        do {
            let created = try await client.launchBotPrompt(botID: botID, prompt: trimmed, modelID: nil)
            guard gen == composeGeneration else { return nil }
            composeState = .launched(created)
            composePromptText = ""
            isNewThreadSheetPresented = false
            return created
        } catch {
            guard gen == composeGeneration else { return nil }
            composeState = .failed(error.localizedDescription)
            return nil
        }
    }

    public func clearAllFilters() {
        searchQuery = ""
        filterScope = .all
        selectedMachineID = nil
        selectedProjectName = nil
        ownedAgentsOnly = false
    }

    private func replacePagedItem(_ updated: ThreadSummary) {
        if let idx = pagedItems.firstIndex(where: { $0.id == updated.id }) {
            pagedItems[idx] = updated
        }
    }
}
