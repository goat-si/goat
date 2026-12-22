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

    public init(id: String, title: String, projectTitle: String, machineID: String, machineLabel: String, branch: String?, archivedAt: Date?, remoteMachineName: String?) {
        self.id = id
        self.title = title
        self.projectTitle = projectTitle
        self.machineID = machineID
        self.machineLabel = machineLabel
        self.branch = branch
        self.archivedAt = archivedAt
        self.remoteMachineName = remoteMachineName
    }

    public var isRemote: Bool { remoteMachineName != nil }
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
        return GoatL10n.isKoreanLocale(locale) ? "제목 없는 스레드" : "Untitled thread"
    }

    public func subtitle(locale: Locale = .current) -> String {
        _ = locale
        return [machineLabel, branch]
            .compactMap { $0?.trimmingCharacters(in: .whitespacesAndNewlines) }
            .filter { !$0.isEmpty }
            .joined(separator: " · ")
    }

    public func expiryLabel(now: Date = Date(), locale: Locale = .current) -> String {
        let isKo = GoatL10n.isKoreanLocale(locale)
        guard let expiresAt else {
            return isKo ? "7일 보관 후 자동 삭제" : "Expires after 7 days"
        }
        let remainingMs = expiresAt.timeIntervalSince(now) * 1000
        if remainingMs <= 0 {
            return isKo ? "곧 영구 삭제됨" : "Expiring soon"
        }
        let formatted = UsageFormatting.formatDuration(remainingMs)
        return isKo ? "영구 삭제까지 \(formatted) 남음" : "Expires in \(formatted)"
    }
}

public enum SettingsDeletedReceiptActionKind: Sendable, Equatable {
    case restore
    case purge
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
    func loadDeleteReceipts(machineID: String?, machines: [SettingsMachineRecord]) async throws -> [SettingsDeletedThreadReceipt]
    func restoreDeletedThread(receiptID: String, machineID: String) async throws
    func purgeDeleteReceipt(receiptID: String, machineID: String) async throws
}

public extension SettingsArchivedThreadsSourcing {
    func loadDeleteReceipts(machineID: String?, machines: [SettingsMachineRecord]) async throws -> [SettingsDeletedThreadReceipt] {
        _ = (machineID, machines)
        return []
    }

    func restoreDeletedThread(receiptID: String, machineID: String) async throws {
        _ = (receiptID, machineID)
        throw GoatCoreError.rpcFailure(message: "Deleted thread recovery is unavailable on this connection.")
    }

    func purgeDeleteReceipt(receiptID: String, machineID: String) async throws {
        _ = (receiptID, machineID)
        throw GoatCoreError.rpcFailure(message: "Permanent deletion of recovery receipts is unavailable on this connection.")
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
        return archived
    }

    public func unarchive(threadID: String) async throws {
        _ = try await client.setThreadArchived(threadID: threadID, isArchived: false)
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
        let labelByID = Dictionary(uniqueKeysWithValues: targets.map { ($0.id, $0.label) })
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
            throw GoatCoreError.rpcFailure(message: "Deleted thread recovery is unavailable on this connection.")
        }
        _ = try await rpcs.restoreDeletedThread(environmentID: machineID.isEmpty ? nil : machineID, receiptID: receiptID)
    }

    public func purgeDeleteReceipt(receiptID: String, machineID: String) async throws {
        guard let rpcs = client as? any GoatGroupsAttentionAndExtendedRpcsProtocol else {
            throw GoatCoreError.rpcFailure(message: "Permanent deletion of recovery receipts is unavailable on this connection.")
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
/// Delete is omitted: GoatCoreClientProtocol has no thread-delete call (U4-18).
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
    public let offersDelete = false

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
            let remote = thread.remoteMachineName.map { "Manage this thread on \($0)." }
            let subtitle = [thread.machineLabel, thread.branch].compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: " · ")
            return SettingsArchivedThreadRow(
                id: thread.id, title: thread.title, projectTitle: thread.projectTitle, subtitle: subtitle, remoteNote: remote
            )
        }
    }

    public var loadingLabel: String? {
        isLoading && threads.isEmpty && errorMessage == nil ? "Loading archive…" : nil
    }

    public var errorTitle: String? { errorMessage == nil ? nil : "Could not load every archive" }
    public var emptyTitle: String? {
        guard rows.isEmpty, loadingLabel == nil else { return nil }
        return isFiltered ? "No matching threads" : "No archived threads"
    }
    public var emptyDetail: String? {
        guard emptyTitle != nil else { return nil }
        return isFiltered ? "Try another search or environment." : "Threads you archive will appear here."
    }

    public func swipeTitles(for id: String) -> [String] {
        guard let thread = threads.first(where: { $0.id == id }), !thread.isRemote else { return [] }
        return ["Unarchive"]
    }

    public func unarchiveAccessibility(for id: String) -> String? {
        guard let thread = threads.first(where: { $0.id == id }), !thread.isRemote else { return nil }
        return "Unarchive \(thread.title)"
    }

    public func unarchive(_ id: String) async {
        guard swipeTitles(for: id) == ["Unarchive"] else { return }
        do {
            try await source.unarchive(threadID: id)
            threads.removeAll { $0.id == id }
        } catch {
            errorMessage = SettingsHostErrorText.message(error)
        }
    }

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
