import Foundation
import Observation

/// One archived thread the page can show. remoteMachineName marks a thread that must be managed on that machine
/// (ArchivedThreadsScreen.tsx:244-246, thread-swipe-actions.tsx is skipped for remote rows at :256).
public struct SettingsArchivedThread: Identifiable, Equatable, Sendable {
    public var id: String
    public var title: String
    public var projectTitle: String
    public var machineID: String
    public var machineLabel: String
    public var branch: String?
    /// Nil when the client does not report when the thread was archived (ThreadSummary has no archive date).
    public var archivedAt: Date?
    public var remoteMachineName: String?
    /// The paired computer forwards Unarchive and Delete to that machine (HostStatus.remoteDeleteArchive).
    public var forwardsActions: Bool

    public init(
        id: String, title: String, projectTitle: String, machineID: String, machineLabel: String, branch: String?,
        archivedAt: Date?, remoteMachineName: String?, forwardsActions: Bool = false
    ) {
        self.id = id
        self.title = title
        self.projectTitle = projectTitle
        self.machineID = machineID
        self.machineLabel = machineLabel
        self.branch = branch
        self.archivedAt = archivedAt
        self.remoteMachineName = remoteMachineName
        self.forwardsActions = forwardsActions
    }

    public var isRemote: Bool { remoteMachineName != nil }
    public var hasActions: Bool { !isRemote || forwardsActions }
}

public struct SettingsArchiveEnvironment: Identifiable, Equatable, Sendable {
    public var id: String
    public var label: String
    public init(id: String, label: String) {
        self.id = id
        self.label = label
    }
}

public struct SettingsArchivedThreadRow: Identifiable, Equatable, Sendable {
    public var id: String
    public var title: String
    public var projectTitle: String
    public var subtitle: String
    public var remoteNote: String?

    public init(id: String, title: String, projectTitle: String, subtitle: String, remoteNote: String?) {
        self.id = id
        self.title = title
        self.projectTitle = projectTitle
        self.subtitle = subtitle
        self.remoteNote = remoteNote
    }
}

/// 7-day soft-delete recovery receipt row (`U-P0-12`).
public struct SettingsDeletedThreadReceipt: Identifiable, Equatable, Sendable {
    public var id: String { "\(machineID)::\(receiptID)" }
    public var receiptID: String
    public var threadID: String
    public var title: String?
    public var projectID: String?
    public var machineID: String
    public var machineLabel: String
    public var branch: String?
    public var deletedAt: Date?
    public var expiresAt: Date?
    public var deletedAtRaw: String
    public var expiresAtRaw: String

    public init(
        receiptID: String,
        threadID: String,
        title: String? = nil,
        projectID: String? = nil,
        machineID: String,
        machineLabel: String,
        branch: String? = nil,
        deletedAt: Date? = nil,
        expiresAt: Date? = nil,
        deletedAtRaw: String = "",
        expiresAtRaw: String = ""
    ) {
        self.receiptID = receiptID
        self.threadID = threadID
        self.title = title
        self.projectID = projectID
        self.machineID = machineID
        self.machineLabel = machineLabel
        self.branch = branch
        self.deletedAt = deletedAt
        self.expiresAt = expiresAt
        self.deletedAtRaw = deletedAtRaw
        self.expiresAtRaw = expiresAtRaw
    }

    public func displayTitle(locale: Locale = .current) -> String {
        let trimmed = title?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        if !trimmed.isEmpty { return trimmed }
        return GoatL10n.string(forKey: "threads_untitled", defaultValue: "Untitled thread", locale: locale)
    }

    public func subtitle(locale: Locale = .current) -> String {
        _ = locale
        return [machineLabel, branch]
            .compactMap { $0?.trimmingCharacters(in: .whitespacesAndNewlines) }
            .filter { !$0.isEmpty }
            .joined(separator: " · ")
    }

    public func expiryLabel(now: Date = Date(), locale: Locale = .current) -> String {
        guard let expiresAt else {
            return GoatL10n.sourceText("Expires after 7 days", locale: locale)
        }
        let remainingMs = expiresAt.timeIntervalSince(now) * 1000
        if remainingMs <= 0 {
            return GoatL10n.sourceText("Expiring soon", locale: locale)
        }
        let formatted = UsageFormatting.formatDuration(remainingMs, locale: locale)
        return GoatL10n.sourceText("Expires in \(formatted)", locale: locale)
    }
}

public enum SettingsDeletedReceiptActionKind: Sendable, Equatable {
    case restore
    case purge
}

/// What the host says a deletion does. Nil means it has not said whether it keeps deleted threads.
public struct SettingsArchivedThreadDeletionFacts: Equatable, Sendable {
    public var softDeleteReceipts: Bool?
    /// Set when another machine owns the thread: it deletes there, and only that machine can restore it.
    public var remoteMachineName: String?

    public init(softDeleteReceipts: Bool?, remoteMachineName: String? = nil) {
        self.softDeleteReceipts = softDeleteReceipts
        self.remoteMachineName = remoteMachineName
    }
}

public struct SettingsArchivedThreadDeletePrompt: Equatable, Sendable {
    public var thread: SettingsArchivedThread
    public var facts: SettingsArchivedThreadDeletionFacts
    public var title: String
    public var message: String

    /// RN threadDeletionMessage (useThreadListActions.ts:255-287). This page has the Recently deleted list, so the
    /// recoverable wording points here.
    init(thread: SettingsArchivedThread, facts: SettingsArchivedThreadDeletionFacts, locale: Locale) {
        self.thread = thread
        self.facts = facts
        let name = thread.title
        title = SettingsL10n.pair(en: "Delete thread?", ko: "스레드를 삭제할까요?", locale: locale)
        if let machine = facts.remoteMachineName {
            message = SettingsL10n.pair(
                en: "“\(name)” is deleted on \(machine). Only \(machine) can restore it, from its Recently deleted list if it keeps one.",
                ko: "“\(name)” 스레드가 \(machine)에서 삭제됩니다. \(machine)이 최근 삭제 목록을 보관하는 경우 그 컴퓨터에서만 복원할 수 있습니다.",
                locale: locale
            )
        } else if facts.softDeleteReceipts == true {
            message = SettingsL10n.pair(
                en: "“\(name)” moves to Recently deleted. You can restore it from this page for 7 days.",
                ko: "“\(name)” 스레드가 최근 삭제된 스레드로 이동합니다. 7일 동안 이 화면에서 복원할 수 있습니다.",
                locale: locale
            )
        } else if facts.softDeleteReceipts == false {
            message = SettingsL10n.pair(
                en: "“\(name)” and its conversation history are deleted permanently.",
                ko: "“\(name)” 스레드와 대화 기록이 영구 삭제됩니다.",
                locale: locale
            )
        } else {
            message = SettingsL10n.pair(
                en: "“\(name)” may be deleted permanently: the paired host has not said whether it keeps deleted threads for 7 days.",
                ko: "“\(name)” 스레드가 영구 삭제될 수 있습니다. 연결된 호스트가 삭제된 스레드를 7일간 보관하는지 알려 주지 않았습니다.",
                locale: locale
            )
        }
    }
}

/// ThreadSearchQuery.includeArchived includes archived threads with live ones. It is not an archived-only filter
/// (GoatCoreThreadModels.swift ThreadSearchQuery). Searching would mix live threads into this list.
public enum SettingsArchivedThreadFilter {
    public static let clientCanQueryArchivedOnly = false
}

@MainActor
public protocol SettingsArchivedThreadsSourcing: AnyObject {
    func load(query: String, machineID: String?) async throws -> [SettingsArchivedThread]
    func unarchive(threadID: String) async throws
    /// False hides Delete, for a client without the delete call.
    var supportsDelete: Bool { get }
    func deletionFacts(for thread: SettingsArchivedThread) async -> SettingsArchivedThreadDeletionFacts
    func delete(_ thread: SettingsArchivedThread) async throws
    func loadDeleteReceipts(machineID: String?, machines: [SettingsMachineRecord]) async throws -> [SettingsDeletedThreadReceipt]
    func restoreDeletedThread(receiptID: String, machineID: String) async throws
    func purgeDeleteReceipt(receiptID: String, machineID: String) async throws
}

public extension SettingsArchivedThreadsSourcing {
    var supportsDelete: Bool { false }

    func deletionFacts(for thread: SettingsArchivedThread) async -> SettingsArchivedThreadDeletionFacts {
        SettingsArchivedThreadDeletionFacts(softDeleteReceipts: nil)
    }

    func delete(_ thread: SettingsArchivedThread) async throws {
        throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("Deleting threads is unavailable on this connection."))
    }

    func loadDeleteReceipts(machineID: String?, machines: [SettingsMachineRecord]) async throws -> [SettingsDeletedThreadReceipt] {
        _ = (machineID, machines)
        return []
    }

    func restoreDeletedThread(receiptID: String, machineID: String) async throws {
        _ = (receiptID, machineID)
        throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("Deleted thread recovery is unavailable on this connection."))
    }

    func purgeDeleteReceipt(receiptID: String, machineID: String) async throws {
        _ = (receiptID, machineID)
        throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("Permanent deletion of recovery receipts is unavailable on this connection."))
    }
}

/// Production source: the client's thread search with archived threads included, keeping the archived ones.
/// Pages until the client reports no more (RN reads the archive snapshot per environment, useArchivedThreadSnapshots.ts).
@MainActor
public final class GoatClientArchivedThreadsSource: SettingsArchivedThreadsSourcing {
    private let client: any GoatCoreClientProtocol
    private let pageSize: Int
    private let maxPages: Int

    public init(client: any GoatCoreClientProtocol, pageSize: Int = 100, maxPages: Int = 20) {
        self.client = client
        self.pageSize = pageSize
        self.maxPages = maxPages
    }

    public func load(query: String, machineID: String?) async throws -> [SettingsArchivedThread] {
        var archived: [SettingsArchivedThread] = []
        var cursor: String?
        for _ in 0..<maxPages {
            let page = try await client.searchThreads(query: ThreadSearchQuery(
                query: query, machineID: machineID, includeArchived: true, cursor: cursor, limit: pageSize
            ))
            archived += page.items.filter(\.isArchived).map { summary in
                // RN titles the group with the project record and sorts by archivedAt ?? updatedAt
                // (archivedThreadList.ts:24-27, 60-63). The client has no archive time, so updatedAt stands in.
                // projectLabel is the Threads lane's label: the record's title or folder, never a project id.
                SettingsArchivedThread(
                    id: summary.id, title: summary.title, projectTitle: summary.projectLabel ?? "",
                    machineID: summary.machineID, machineLabel: summary.machineName, branch: nil,
                    archivedAt: summary.updatedAt, remoteMachineName: nil
                )
            }
            guard page.hasMore, let next = page.nextCursor else { break }
            cursor = next
        }
        return await markingRemote(archived)
    }

    /// Names the machine of each thread that runs behind a paired computer, and whether that computer forwards its actions.
    private func markingRemote(_ archived: [SettingsArchivedThread]) async -> [SettingsArchivedThread] {
        guard !archived.isEmpty, let list = ThreadListClientResolver.resolve(client),
              let snapshot = try? await list.loadThreadListLifecycle(threadIDs: archived.map(\.id)) else { return archived }
        return archived.map { thread in
            guard let name = snapshot.lifecycle(for: thread.id).remoteMachineName else { return thread }
            var remote = thread
            remote.remoteMachineName = name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? thread.machineLabel : name
            remote.forwardsActions = snapshot.capabilities(forMachine: thread.machineID).contains(.remoteDeleteArchive)
            return remote
        }
    }

    public func unarchive(threadID: String) async throws {
        _ = try await client.setThreadArchived(threadID: threadID, isArchived: false)
    }

    public var supportsDelete: Bool { ThreadListClientResolver.resolve(client) != nil }

    public func deletionFacts(for thread: SettingsArchivedThread) async -> SettingsArchivedThreadDeletionFacts {
        guard let list = ThreadListClientResolver.resolve(client),
              let snapshot = try? await list.loadThreadListLifecycle(threadIDs: [thread.id]) else {
            return SettingsArchivedThreadDeletionFacts(softDeleteReceipts: nil)
        }
        let remote = snapshot.lifecycle(for: thread.id).remoteMachineName.map { name in
            name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? thread.machineLabel : name
        }
        return SettingsArchivedThreadDeletionFacts(
            softDeleteReceipts: snapshot.softDeleteReceipts[thread.machineID], remoteMachineName: remote
        )
    }

    public func delete(_ thread: SettingsArchivedThread) async throws {
        guard let list = ThreadListClientResolver.resolve(client) else {
            throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("Deleting threads is unavailable on this connection."))
        }
        try await list.deleteThread(threadID: thread.id)
    }

    public func loadDeleteReceipts(
        machineID: String?,
        machines: [SettingsMachineRecord]
    ) async throws -> [SettingsDeletedThreadReceipt] {
        guard let rpcs = client as? any GoatGroupsAttentionAndExtendedRpcsProtocol else {
            return []
        }
        let targets: [SettingsMachineRecord]
        if let machineID, !machineID.isEmpty {
            if let matched = machines.first(where: { $0.id == machineID }) {
                targets = [matched]
            } else {
                targets = [SettingsMachineRecord(id: machineID, label: machineID, status: .online)]
            }
        } else {
            let online = machines.filter { $0.status == .online || $0.status == .degraded }
            targets = online.isEmpty ? machines : online
        }
        guard !targets.isEmpty else {
            let records = try await rpcs.listDeleteReceipts(environmentID: machineID)
            return Self.mapReceipts(records, labelByMachineID: [:])
        }
        let labelByID = Dictionary(targets.map { ($0.id, $0.label) }, uniquingKeysWith: { _, latest in latest })
        var all: [SettingsDeletedThreadReceipt] = []
        var firstError: (any Error)?
        var anySucceeded = false
        for target in targets {
            do {
                let records = try await rpcs.listDeleteReceipts(environmentID: target.id)
                anySucceeded = true
                all.append(contentsOf: Self.mapReceipts(records, labelByMachineID: labelByID))
            } catch {
                if firstError == nil { firstError = error }
            }
        }
        if !anySucceeded, let firstError {
            throw firstError
        }
        return all
    }

    public func restoreDeletedThread(receiptID: String, machineID: String) async throws {
        guard let rpcs = client as? any GoatGroupsAttentionAndExtendedRpcsProtocol else {
            throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("Deleted thread recovery is unavailable on this connection."))
        }
        _ = try await rpcs.restoreDeletedThread(environmentID: machineID.isEmpty ? nil : machineID, receiptID: receiptID)
    }

    public func purgeDeleteReceipt(receiptID: String, machineID: String) async throws {
        guard let rpcs = client as? any GoatGroupsAttentionAndExtendedRpcsProtocol else {
            throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("Permanent deletion of recovery receipts is unavailable on this connection."))
        }
        _ = try await rpcs.purgeDeleteReceipt(environmentID: machineID.isEmpty ? nil : machineID, receiptID: receiptID)
    }

    private static func mapReceipts(
        _ records: [ThreadDeleteReceiptRecord],
        labelByMachineID: [String: String]
    ) -> [SettingsDeletedThreadReceipt] {
        records
            .filter { $0.restoredAt == nil }
            .map { rec in
                SettingsDeletedThreadReceipt(
                    receiptID: rec.receiptID,
                    threadID: rec.threadID,
                    title: rec.title,
                    projectID: rec.projectID,
                    machineID: rec.environmentID,
                    machineLabel: labelByMachineID[rec.environmentID] ?? rec.environmentID,
                    branch: rec.branch,
                    deletedAt: RFC3339FastParser.parseDate(rec.deletedAt),
                    expiresAt: RFC3339FastParser.parseDate(rec.expiresAt),
                    deletedAtRaw: rec.deletedAt,
                    expiresAtRaw: rec.expiresAt
                )
            }
    }
}

/// Archived threads (ArchivedThreadsScreen.tsx and archivedThreadList.ts).
@Observable
@MainActor
public final class SettingsArchivedThreadsViewModel {
    public var searchQuery = ""
    public var sortNewestFirst = true
    public var selectedMachineID: String?

    public private(set) var isLoading = false
    public private(set) var errorMessage: String?
    public private(set) var isLoadingDeleted = false
    public private(set) var deletedErrorMessage: String?
    public private(set) var pendingDeletedReceiptID: String?
    public private(set) var pendingDeletedAction: SettingsDeletedReceiptActionKind?
    public private(set) var deletePrompt: SettingsArchivedThreadDeletePrompt?
    public private(set) var deletingThreadID: String?
    /// A delete or Undo that failed, shown as an alert.
    public private(set) var deleteFailure: SettingsNotice?
    /// The receipt of the thread just deleted, while Undo is offered.
    public private(set) var deleteUndo: SettingsDeletedThreadReceipt?
    public var offersDelete: Bool { source.supportsDelete }

    @ObservationIgnored private let source: any SettingsArchivedThreadsSourcing
    private var machines: [SettingsMachineRecord]
    private var threads: [SettingsArchivedThread] = []
    private var deletedReceipts: [SettingsDeletedThreadReceipt] = []

    public init(source: any SettingsArchivedThreadsSourcing, machines: [SettingsMachineRecord]) {
        self.source = source
        self.machines = machines
    }

    public func load() async {
        await reload()
        await reloadDeletedReceipts()
    }

    public func refresh() async {
        await reload()
        await reloadDeletedReceipts()
    }

    public func refreshDeletedReceipts() async {
        await reloadDeletedReceipts()
    }

    public func dismissDeletedError() {
        deletedErrorMessage = nil
    }

    public var menuTitles: [String] {
        ["Archived thread options", "Environment", "All environments", "Sort by archived date", "Newest first", "Oldest first", "Refresh archived threads"]
    }

    public var environments: [SettingsArchiveEnvironment] {
        machines.map { SettingsArchiveEnvironment(id: $0.id, label: $0.label) }
    }

    public var environmentTitles: [String] {
        ["All environments"] + environments.map(\.label)
    }

    public var rows: [SettingsArchivedThreadRow] {
        filtered.map { thread in
            let remote = thread.hasActions ? nil : thread.remoteMachineName.map { GoatL10n.sourceText("Manage this thread on \($0).") }
            let subtitle = [thread.machineLabel, thread.branch].compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: " · ")
            return SettingsArchivedThreadRow(
                id: thread.id, title: thread.title, projectTitle: thread.projectTitle, subtitle: subtitle, remoteNote: remote
            )
        }
    }

    public var loadingLabel: String? {
        isLoading && threads.isEmpty && errorMessage == nil ? GoatL10n.sourceText("Loading archive…") : nil
    }

    public var errorTitle: String? { errorMessage == nil ? nil : GoatL10n.sourceText("Could not load every archive") }
    public var emptyTitle: String? {
        guard rows.isEmpty, loadingLabel == nil else { return nil }
        return GoatL10n.sourceText(isFiltered ? "No matching threads" : "No archived threads")
    }
    public var emptyDetail: String? {
        guard emptyTitle != nil else { return nil }
        return GoatL10n.sourceText(isFiltered ? "Try another search or environment." : "Threads you archive will appear here.")
    }

    public func swipeTitles(for id: String) -> [String] {
        guard let thread = threads.first(where: { $0.id == id }), thread.hasActions else { return [] }
        return offersDelete ? ["Unarchive", "Delete"] : ["Unarchive"]
    }

    public func unarchiveAccessibility(for id: String) -> String? {
        guard let thread = threads.first(where: { $0.id == id }), thread.hasActions else { return nil }
        return GoatL10n.sourceText("Unarchive \(thread.title)")
    }

    public func unarchive(_ id: String) async {
        guard swipeTitles(for: id).contains("Unarchive"), deletingThreadID != id else { return }
        do {
            try await source.unarchive(threadID: id)
            threads.removeAll { $0.id == id }
        } catch {
            errorMessage = SettingsHostErrorText.message(error)
        }
    }

    // MARK: - Delete (RN confirmThreadDeletion, useThreadListActions.ts:295-313)

    /// Asks the host what a deletion does, then shows the confirmation.
    public func requestDelete(_ id: String, locale: Locale = .current) async {
        guard deletingThreadID == nil, swipeTitles(for: id).contains("Delete"),
              let thread = threads.first(where: { $0.id == id }) else { return }
        let facts = await source.deletionFacts(for: thread)
        guard !Task.isCancelled, threads.contains(where: { $0.id == id }) else { return }
        deletePrompt = SettingsArchivedThreadDeletePrompt(thread: thread, facts: facts, locale: locale)
    }

    public func cancelDelete() { deletePrompt = nil }

    public func confirmDelete() async {
        guard let prompt = deletePrompt, deletingThreadID == nil else { return }
        deletePrompt = nil
        deleteUndo = nil
        let thread = prompt.thread
        deletingThreadID = thread.id
        defer { deletingThreadID = nil }
        do {
            try await source.delete(thread)
        } catch {
            deleteFailure = SettingsNotice(title: Self.deleteFailureTitle, message: SettingsHostErrorText.message(error))
            return
        }
        threads.removeAll { $0.id == thread.id }
        await reloadDeletedReceipts()
        guard prompt.facts.remoteMachineName == nil, prompt.facts.softDeleteReceipts != false else { return }
        let rawID = HostScopedThreadID.rawThreadID(from: thread.id)
        deleteUndo = deletedReceipts.first {
            $0.machineID == thread.machineID && HostScopedThreadID.rawThreadID(from: $0.threadID) == rawID
        }
    }

    /// Restores the thread just deleted and lists it again.
    public func undoDelete() async {
        guard let receipt = deleteUndo, pendingDeletedReceiptID == nil else { return }
        deleteUndo = nil
        pendingDeletedReceiptID = receipt.id
        pendingDeletedAction = .restore
        defer {
            pendingDeletedReceiptID = nil
            pendingDeletedAction = nil
        }
        do {
            try await source.restoreDeletedThread(receiptID: receipt.receiptID, machineID: receipt.machineID)
        } catch {
            deleteFailure = SettingsNotice(title: Self.undoFailureTitle, message: SettingsHostErrorText.message(error))
            return
        }
        deletedReceipts.removeAll { $0.id == receipt.id }
        await reload()
    }

    public func dismissDeleteUndo() { deleteUndo = nil }
    public func dismissDeleteFailure() { deleteFailure = nil }

    private static var deleteFailureTitle: String { SettingsL10n.pair(en: "Could not delete thread", ko: "스레드를 삭제할 수 없습니다") }
    private static var undoFailureTitle: String { SettingsL10n.pair(en: "Could not restore thread", ko: "스레드를 복원할 수 없습니다") }

    public func selectEnvironment(_ id: String?) { selectedMachineID = id }
    public func selectNewestFirst(_ newest: Bool) { sortNewestFirst = newest }

    private var isFiltered: Bool {
        !searchQuery.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || selectedMachineID != nil
    }

    private var filtered: [SettingsArchivedThread] {
        let query = searchQuery.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let matched = threads.filter { thread in
            if let selectedMachineID, thread.machineID != selectedMachineID { return false }
            guard !query.isEmpty else { return true }
            let fields = [thread.title, thread.projectTitle, thread.machineLabel, thread.branch ?? ""]
            return fields.contains { $0.lowercased().contains(query) }
        }
        return matched.sorted { left, right in
            if let leftDate = left.archivedAt, let rightDate = right.archivedAt, leftDate != rightDate {
                return sortNewestFirst ? leftDate > rightDate : leftDate < rightDate
            }
            if left.title != right.title { return left.title < right.title }
            return left.id < right.id
        }
    }

    public var deletedRows: [SettingsDeletedThreadReceipt] {
        let query = searchQuery.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let matched = deletedReceipts.filter { receipt in
            if let selectedMachineID, receipt.machineID != selectedMachineID { return false }
            guard !query.isEmpty else { return true }
            let fields = [receipt.title ?? "", receipt.machineLabel, receipt.branch ?? "", receipt.threadID]
            return fields.contains { $0.lowercased().contains(query) }
        }
        return matched.sorted { left, right in
            if let lDate = left.deletedAt, let rDate = right.deletedAt, lDate != rDate {
                return sortNewestFirst ? lDate > rDate : lDate < rDate
            }
            return left.receiptID < right.receiptID
        }
    }

    public func restoreDeletedReceipt(_ receipt: SettingsDeletedThreadReceipt) async {
        guard pendingDeletedReceiptID == nil else { return }
        deletedErrorMessage = nil
        if deleteUndo?.id == receipt.id { deleteUndo = nil }
        pendingDeletedReceiptID = receipt.id
        pendingDeletedAction = .restore
        defer {
            pendingDeletedReceiptID = nil
            pendingDeletedAction = nil
        }
        do {
            try await source.restoreDeletedThread(receiptID: receipt.receiptID, machineID: receipt.machineID)
            deletedReceipts.removeAll { $0.id == receipt.id }
        } catch {
            deletedErrorMessage = SettingsHostErrorText.message(error)
        }
    }

    public func purgeDeletedReceipt(_ receipt: SettingsDeletedThreadReceipt) async {
        guard pendingDeletedReceiptID == nil else { return }
        deletedErrorMessage = nil
        if deleteUndo?.id == receipt.id { deleteUndo = nil }
        pendingDeletedReceiptID = receipt.id
        pendingDeletedAction = .purge
        defer {
            pendingDeletedReceiptID = nil
            pendingDeletedAction = nil
        }
        do {
            try await source.purgeDeleteReceipt(receiptID: receipt.receiptID, machineID: receipt.machineID)
            deletedReceipts.removeAll { $0.id == receipt.id }
        } catch {
            deletedErrorMessage = SettingsHostErrorText.message(error)
        }
    }

    private func reloadDeletedReceipts() async {
        isLoadingDeleted = true
        defer { isLoadingDeleted = false }
        do {
            deletedReceipts = try await source.loadDeleteReceipts(machineID: selectedMachineID, machines: machines)
            deletedErrorMessage = nil
        } catch {
            deletedReceipts = []
            deletedErrorMessage = SettingsHostErrorText.message(error)
        }
    }

    private func reload() async {
        isLoading = true
        defer { isLoading = false }
        do {
            threads = try await source.load(query: searchQuery, machineID: selectedMachineID)
            errorMessage = nil
        } catch {
            threads = []
            errorMessage = SettingsHostErrorText.message(error)
        }
    }
}
