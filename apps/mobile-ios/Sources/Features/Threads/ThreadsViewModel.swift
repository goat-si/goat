import CoreGraphics
import Foundation
import Observation

/// An alert RN raises with `Dialog.alert` after a failed thread action.
public struct ThreadsAlert: Identifiable, Equatable, Sendable {
    public let id = UUID()
    public let title: String
    public let message: String

    public static func == (lhs: ThreadsAlert, rhs: ThreadsAlert) -> Bool {
        lhs.title == rhs.title && lhs.message == rhs.message
    }
}

/// RN `thread-undo-notice.ts`: "Settled thread", "Snoozed thread" or "Unpinned thread" with Undo for 5 seconds.
public struct ThreadsUndoNotice: Identifiable, Equatable, Sendable {
    public enum Kind: String, Sendable { case settled = "Settled", snoozed = "Snoozed", unpinned = "Unpinned" }

    public let id = UUID()
    public let kind: Kind
    public let threadID: String
    let restorePin: Bool
    let restoreSnooze: Date?

    public var message: String { "\(kind.rawValue) thread" }

    public static func == (lhs: ThreadsUndoNotice, rhs: ThreadsUndoNotice) -> Bool { lhs.id == rhs.id }
}

/// Clipboard and haptics the tab uses, injectable for tests.
public struct ThreadsPlatformEffects: Sendable {
    public var copy: @MainActor @Sendable (String) -> Void
    public var lightImpact: @MainActor @Sendable () -> Void

    public init(copy: @escaping @MainActor @Sendable (String) -> Void,
                lightImpact: @escaping @MainActor @Sendable () -> Void) {
        self.copy = copy
        self.lightImpact = lightImpact
    }
}

/// View model of the Threads tab: filters, search, the lifecycle snapshot, Priority holds and row actions.
@Observable
@MainActor
public final class ThreadsViewModel {
    public let preferences: ThreadListPreferencesStore
    public let tabFilter: ThreadsTabFilterStore
    @ObservationIgnored let effects: ThreadsPlatformEffects
    @ObservationIgnored let now: @MainActor () -> Date

    public var searchQuery: String = ""
    public private(set) var isSearchPresented = false
    /// The list's scroll offset when search opened; cancel restores it (RN `searchEntryOffset`).
    public private(set) var searchEntryOffset: CGFloat?
    public private(set) var searchMatches: [ThreadSummary] = []
    public private(set) var isSearchPending = false
    public private(set) var searchFailed = false

    public private(set) var lifecycle: ThreadListLifecycleSnapshot = .empty
    public private(set) var priorityHolds: [String: Bool] = [:]
    public private(set) var settledLimit = ThreadListPartition.settledPageCount
    public private(set) var terminalSessions: [TerminalSessionItem] = []
    public private(set) var terminalsLoaded = false
    /// Older threads paged in after the snapshot's first page (`WorkspaceSnapshot.nextThreadsCursor`).
    public private(set) var olderThreads: [ThreadSummary] = []
    @ObservationIgnored private var olderCursor: String?
    public private(set) var olderExhausted = false
    @ObservationIgnored private var loadingOlder = false

    public var alert: ThreadsAlert?
    public var renameTarget: ThreadSummary?
    public var renameText = ""
    public var deleteTarget: ThreadSummary?
    public var customSnoozeTarget: ThreadSummary?
    public internal(set) var undoNotice: ThreadsUndoNotice?

    /// Bumped when the earliest snooze ends, so the list repartitions then (RN `HomeScreen.tsx:525-540`).
    public internal(set) var clockTick: UInt64 = 0
    public private(set) var olderLoadFailed = false

    @ObservationIgnored private var searchGeneration: UInt64 = 0
    @ObservationIgnored private var lifecycleGeneration: UInt64 = 0
    @ObservationIgnored private var olderGeneration: UInt64 = 0
    @ObservationIgnored private var terminalGeneration: UInt64 = 0
    /// Per-thread action generation: a newer action on a thread retires its undo (RN `ThreadUndo.invalidate`).
    @ObservationIgnored var actionGenerations: [String: UInt64] = [:]
    /// Global claim: only the most recently started thread action may show the undo notice (RN `claim.isCurrent`).
    @ObservationIgnored var lastActionSequence: UInt64 = 0

    public init(
        preferences: ThreadListPreferencesStore? = nil,
        tabFilter: ThreadsTabFilterStore? = nil,
        effects: ThreadsPlatformEffects = .system,
        now: @escaping @MainActor () -> Date = { Date() }
    ) {
        self.preferences = preferences ?? ThreadListPreferencesStore()
        self.tabFilter = tabFilter ?? .shared
        self.effects = effects
        self.now = now
    }

    // MARK: Filters

    public var selectedMachineID: String? { preferences.environmentId }
    public var selectedProjectName: String? { preferences.projectKey }
    public var showsTerminals: Bool { tabFilter.showsTerminals }

    /// RN shows the reset button when a machine is chosen, or a project while projects are shown.
    public var showsResetFilters: Bool {
        selectedMachineID != nil || (!showsTerminals && selectedProjectName != nil)
    }

    public func selectProject(_ project: String?) {
        preferences.projectKey = project
    }

    public func selectMachine(_ machineID: String?) {
        preferences.environmentId = machineID
    }

    public func resetFilters() {
        preferences.environmentId = nil
        if !showsTerminals { preferences.projectKey = nil }
    }

    public func toggleTerminals() {
        tabFilter.selection = showsTerminals ? .all : .terminals
    }

    /// RN shows the chip on the phone and hides it while searching unless selected (`HomeScreen.tsx:248-256`). Its rows
    /// open ThreadTerminal, so the entry point waits until a screen draws that route.
    public func showsTerminalsChip(terminalRouteAvailable: Bool) -> Bool {
        terminalRouteAvailable && (!isSearchPresented || showsTerminals)
    }

    public func showsTerminalsRoster(terminalRouteAvailable: Bool) -> Bool {
        terminalRouteAvailable && showsTerminals
    }

    public enum ComposeTarget: Sendable, Equatable { case newThread, newTerminal }

    /// What the dock's composer pill opens on this tab: New terminal while the roster shows
    /// (RN `WorkspaceMuseDock.tsx:149-168`, `WorkspaceRootScreen.tsx:271-274`), else New thread.
    public func composeTarget(terminalRouteAvailable: Bool) -> ComposeTarget {
        showsTerminalsRoster(terminalRouteAvailable: terminalRouteAvailable) ? .newTerminal : .newThread
    }

    /// Distinct projects of the listed threads, most recent first (RN `homeProjectFilterOptions`).
    public func projectOptions(from threads: [ThreadSummary]) -> [String] {
        var seen = Set<String>()
        return threads.filter { !$0.isArchived && !$0.projectName.isEmpty }
            .map(\.projectName)
            .filter { seen.insert($0).inserted }
    }

    // MARK: Search (RN ThreadsTabHeader.tsx:40-118)

    public func openSearch(entryOffset: CGFloat?) {
        guard !isSearchPresented else { return }
        tabFilter.selection = .all
        searchEntryOffset = entryOffset
        isSearchPresented = true
    }

    /// Closes search and returns the offset to scroll back to.
    @discardableResult
    public func cancelSearch() -> CGFloat? {
        let anchor = searchEntryOffset
        searchGeneration &+= 1
        isSearchPresented = false
        searchQuery = ""
        searchMatches = []
        isSearchPending = false
        searchFailed = false
        searchEntryOffset = nil
        return anchor
    }

    /// RN cancels search when a phone opens a thread over the list (`HomeRouteScreen.tsx:120-132`).
    public func threadWillOpen(stackedLayout: Bool) -> CGFloat? {
        guard stackedLayout, isSearchPresented, !searchQuery.isEmpty else { return nil }
        return cancelSearch()
    }

    public func runSearch(using client: any GoatCoreClientProtocol) async {
        searchGeneration &+= 1
        let generation = searchGeneration
        let query = searchQuery.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !query.isEmpty else {
            searchMatches = []
            isSearchPending = false
            searchFailed = false
            return
        }
        isSearchPending = true
        searchFailed = false
        do {
            let page = try await client.searchThreads(query: ThreadSearchQuery(
                query: query, machineID: selectedMachineID, runState: nil, runStates: nil,
                ownedAgentsOnly: false, includeArchived: false, cursor: nil, limit: 20))
            guard generation == searchGeneration else { return }
            searchMatches = page.items
            isSearchPending = false
        } catch {
            guard generation == searchGeneration else { return }
            searchMatches = []
            isSearchPending = false
            searchFailed = true
        }
    }

    // MARK: Layout

    public func layout(threads: [ThreadSummary], selectedThreadID: String?) -> ThreadListLayout {
        _ = clockTick
        var input = ThreadListPartitionInput(threads: threads)
        input.lifecycle = lifecycle
        input.searchQuery = isSearchPresented ? searchQuery : ""
        input.searchMatches = searchMatches
        input.machineID = selectedMachineID
        input.projectName = showsTerminals ? nil : selectedProjectName
        input.preferences = preferences.shelves
        input.selectedThreadID = selectedThreadID
        input.priorityHolds = priorityHolds
        input.settledLimit = settledLimit
        input.now = now()
        return ThreadListPartition.build(input)
    }

    /// RN holds every row Priority shows until Clear read threads releases it (`threadListPriority.ts:187-205`).
    public func notePriorityRows(_ ids: [String]) {
        for id in ids where priorityHolds[id] == nil {
            priorityHolds[id] = lifecycle.lifecycle(for: id).settled
        }
    }

    /// Clear read threads: drop held rows that no longer qualify on their own.
    public func clearReadThreads(threads: [ThreadSummary]) {
        priorityHolds = priorityHolds.filter { id, _ in
            guard let thread = threads.first(where: { $0.id == id }) else { return false }
            let life = lifecycle.lifecycle(for: id)
            return ThreadListPartition.priorityRank(thread, lifecycle: life, settled: life.settled, heldSettled: nil) != nil
        }
    }

    public func canClearRead(threads: [ThreadSummary]) -> Bool {
        priorityHolds.keys.contains { id in
            guard let thread = threads.first(where: { $0.id == id }) else { return true }
            let life = lifecycle.lifecycle(for: id)
            return ThreadListPartition.priorityRank(thread, lifecycle: life, settled: life.settled, heldSettled: nil) == nil
        }
    }

    public func toggleShelf(_ shelf: ThreadListShelf) {
        // RN resets the Settled pages when the shelf collapses (`HomeScreen.tsx:640-645`).
        if shelf == .settled && preferences.shelves.settledShelfExpanded {
            settledLimit = ThreadListPartition.settledPageCount
        }
        preferences.toggle(shelf)
    }

    public func showMoreSettled() { settledLimit += ThreadListPartition.settledPageCount }
    public func showLessSettled() { settledLimit = ThreadListPartition.settledPageCount }

    // MARK: Loading

    /// The snapshot's threads followed by older pages, without duplicates.
    public func allThreads(snapshot: WorkspaceSnapshot?) -> [ThreadSummary] {
        guard let snapshot else { return [] }
        let ids = Set(snapshot.threads.map(\.id))
        return snapshot.threads + olderThreads.filter { !ids.contains($0.id) }
    }

    public func hasOlderThreads(snapshot: WorkspaceSnapshot) -> Bool {
        olderThreads.isEmpty ? snapshot.hasMoreThreads : !olderExhausted
    }

    public func loadOlderThreads(snapshot: WorkspaceSnapshot, client: any GoatCoreClientProtocol) async {
        guard !loadingOlder, let cursor = olderCursor ?? snapshot.nextThreadsCursor else { return }
        loadingOlder = true
        let generation = olderGeneration
        defer { if generation == olderGeneration { loadingOlder = false } }
        do {
            let page = try await client.searchThreads(query: ThreadSearchQuery(
                query: "", machineID: nil, runState: nil, runStates: nil, ownedAgentsOnly: false,
                includeArchived: false, cursor: cursor, limit: 20))
            guard generation == olderGeneration else { return }
            olderLoadFailed = false
            var seen = Set(olderThreads.map(\.id))
            olderThreads += page.items.filter { seen.insert($0.id).inserted }
            olderCursor = page.nextCursor
            olderExhausted = !page.hasMore || page.nextCursor == nil
        } catch {
            guard generation == olderGeneration else { return }
            // A failed page stays retryable: the loader row asks again when it next appears.
            olderLoadFailed = true
        }
    }

    public func resetOlderThreads() {
        olderGeneration &+= 1
        loadingOlder = false
        olderLoadFailed = false
        olderThreads = []
        olderCursor = nil
        olderExhausted = false
    }

    /// A removed machine takes its paged threads and its filter with it.
    public func invalidateForMachineChange(validMachineIDs: Set<String>) {
        olderGeneration &+= 1
        terminalGeneration &+= 1
        loadingOlder = false
        olderThreads.removeAll { !validMachineIDs.contains($0.machineID) }
        if let machine = selectedMachineID, !validMachineIDs.contains(machine) {
            preferences.environmentId = nil
        }
        terminalSessions.removeAll { !validMachineIDs.contains($0.environmentID) }
    }

    public func loadLifecycle(threads: [ThreadSummary], client: any GoatCoreClientProtocol) async {
        lifecycleGeneration &+= 1
        let generation = lifecycleGeneration
        guard let listClient = ThreadListClientResolver.resolve(client) else {
            lifecycle = .empty
            return
        }
        do {
            let snapshot = try await listClient.loadThreadListLifecycle(threadIDs: threads.map(\.id))
            guard generation == lifecycleGeneration else { return }
            lifecycle = snapshot
        } catch {
            // Keep the last known lifecycle; a failed refresh must not turn shelves and menus back to defaults.
            guard generation == lifecycleGeneration else { return }
        }
    }

    /// The roster lists every connected machine's terminals, scoped to the chosen machine.
    public func loadTerminals(client: any GoatCoreClientProtocol) async {
        terminalGeneration &+= 1
        let generation = terminalGeneration
        do {
            let snapshot = try await client.loadTerminalSnapshot(threadID: nil)
            guard generation == terminalGeneration else { return }
            terminalSessions = snapshot.sessions
        } catch {
            guard generation == terminalGeneration else { return }
            terminalSessions = []
        }
        terminalsLoaded = true
    }

    /// The earliest snooze still pending among these threads (RN `nextSnoozeWakeAt`).
    public func nextSnoozeWake(threads: [ThreadSummary]) -> Date? {
        let current = now()
        return threads.compactMap { lifecycle.lifecycle(for: $0.id).snoozedUntil }.filter { $0 > current }.min()
    }

    public func snoozeWakeReached() { clockTick &+= 1 }

    /// RN lists terminals of connected machines only, narrowed to the chosen machine (`useThreadsTabTerminals`).
    public func scopedTerminalSessions(connectedMachineIDs: Set<String>) -> [TerminalSessionItem] {
        terminalSessions.filter { session in
            connectedMachineIDs.contains(session.environmentID)
                && (selectedMachineID == nil || session.environmentID == selectedMachineID)
        }
    }

    // MARK: Undo notice

    func showUndo(_ notice: ThreadsUndoNotice, generation: UInt64, sequence: UInt64) {
        guard actionGenerations[notice.threadID, default: 0] == generation, sequence == lastActionSequence else { return }
        undoNotice = notice
        let id = notice.id
        Task { @MainActor [weak self] in
            try? await Task.sleep(for: .seconds(5))
            if self?.undoNotice?.id == id { self?.undoNotice = nil }
        }
    }

    public func dismissUndo() { undoNotice = nil }
}
