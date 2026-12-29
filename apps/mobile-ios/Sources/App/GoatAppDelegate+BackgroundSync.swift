import Foundation
#if canImport(BackgroundTasks) && os(iOS)
import BackgroundTasks
#endif

// MARK: - U-P0-14: BGTaskScheduler App Refresh & Resumable Pending Attachment Upload Handoff

public struct BackgroundAttachmentUploadHandoffRecord: Codable, Sendable, Equatable, Identifiable {
    public var entryID: String
    public var environmentID: String
    public var threadID: String
    public var attachmentCount: Int
    public var attemptCount: Int
    public var maxAttempts: Int
    public var updatedAtMs: Int64

    public var id: String { entryID }

    public init(
        entryID: String,
        environmentID: String,
        threadID: String,
        attachmentCount: Int,
        attemptCount: Int = 0,
        maxAttempts: Int = 5,
        updatedAtMs: Int64 = Int64(Date().timeIntervalSince1970 * 1000)
    ) {
        self.entryID = entryID
        self.environmentID = environmentID
        self.threadID = threadID
        self.attachmentCount = max(1, attachmentCount)
        self.attemptCount = max(0, attemptCount)
        self.maxAttempts = max(1, maxAttempts)
        self.updatedAtMs = updatedAtMs
    }

    public var isEligibleForRetry: Bool {
        attemptCount < maxAttempts
    }
}

/// Atomic persistence for pending resumable attachment upload handoffs that survive iOS suspension.
public actor BackgroundAttachmentUploadHandoffStore {
    public static let shared = BackgroundAttachmentUploadHandoffStore.liveDefault()

    private let directoryURL: URL
    private let fileName: String

    public init(directoryURL: URL, fileName: String = "pending-upload-handoffs.json") {
        self.directoryURL = directoryURL
        self.fileName = fileName
    }

    public static func liveDefault(bundleIdentifier: String = GoatAppIdentity.current().bundleIdentifier) -> BackgroundAttachmentUploadHandoffStore {
        let base = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first
            ?? FileManager.default.temporaryDirectory
        let safeBundle = bundleIdentifier
            .replacingOccurrences(of: "/", with: "_")
            .replacingOccurrences(of: "..", with: "_")
        let dir = base
            .appendingPathComponent("goat-bg-upload-handoff", isDirectory: true)
            .appendingPathComponent(safeBundle.isEmpty ? "default" : safeBundle, isDirectory: true)
        return BackgroundAttachmentUploadHandoffStore(directoryURL: dir)
    }

    private var fileURL: URL { directoryURL.appendingPathComponent(fileName) }

    public func loadAll() -> [BackgroundAttachmentUploadHandoffRecord] {
        guard FileManager.default.fileExists(atPath: fileURL.path),
              let data = try? Data(contentsOf: fileURL),
              !data.isEmpty,
              let decoded = try? JSONDecoder().decode([BackgroundAttachmentUploadHandoffRecord].self, from: data)
        else {
            return []
        }
        return decoded
    }

    public func recordPending(_ record: BackgroundAttachmentUploadHandoffRecord) {
        var records = loadAll()
        if let idx = records.firstIndex(where: { $0.entryID == record.entryID }) {
            let existingAttempts = records[idx].attemptCount
            var updated = record
            updated.attemptCount = max(existingAttempts, record.attemptCount)
            records[idx] = updated
        } else {
            records.append(record)
        }
        persist(records)
    }

    public func pendingEntries(maxCount: Int) -> [BackgroundAttachmentUploadHandoffRecord] {
        guard maxCount > 0 else { return [] }
        return Array(
            loadAll()
                .filter(\.isEligibleForRetry)
                .sorted { $0.updatedAtMs < $1.updatedAtMs }
                .prefix(maxCount)
        )
    }

    public func markDelivered(entryID: String) {
        var records = loadAll()
        let before = records.count
        records.removeAll { $0.entryID == entryID }
        if records.count != before { persist(records) }
    }

    public func markAttemptFailed(entryID: String, permanent: Bool, nowMs: Int64 = Int64(Date().timeIntervalSince1970 * 1000)) {
        var records = loadAll()
        guard let idx = records.firstIndex(where: { $0.entryID == entryID }) else { return }
        if permanent {
            records.remove(at: idx)
        } else {
            records[idx].attemptCount += 1
            records[idx].updatedAtMs = nowMs
            if !records[idx].isEligibleForRetry {
                records.remove(at: idx)
            }
        }
        persist(records)
    }

    public func clearAll() {
        try? FileManager.default.removeItem(at: fileURL)
    }

    private func persist(_ records: [BackgroundAttachmentUploadHandoffRecord]) {
        let fm = FileManager.default
        if records.isEmpty {
            try? fm.removeItem(at: fileURL)
            return
        }
        if !fm.fileExists(atPath: directoryURL.path) {
            try? fm.createDirectory(at: directoryURL, withIntermediateDirectories: true)
            var values = URLResourceValues()
            values.isExcludedFromBackup = true
            var dir = directoryURL
            try? dir.setResourceValues(values)
        }
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
        if let data = try? encoder.encode(records) {
            try? data.write(to: fileURL, options: [.atomic])
        }
    }
}

public struct BackgroundRefreshOutcome: Sendable, Equatable {
    public enum Status: String, Sendable, Equatable {
        case completed
        case skippedLockedOrPreCutover
        case skippedAlreadyInFlight
        case expiredOrCancelled
        case failed
    }

    public let status: Status
    public let retriedAttachmentUploads: Int
    public let deliveredAttachmentUploads: Int
    public let syncedWorkspaceSnapshot: Bool

    public var succeeded: Bool {
        status == .completed || status == .skippedLockedOrPreCutover || status == .skippedAlreadyInFlight
    }
}

/// Bounded `BGAppRefreshTask` coordinator (`U-P0-14`) that guards iOS runtime registration,
/// obeys `0xdead10cc` / Keychain cutover boundaries, avoids battery/CPU spin, syncs multi-host
/// badge state, and triggers resumable pending attachment upload handoffs.
public final class BackgroundAppRefreshCoordinator: @unchecked Sendable {
    public static let shared = BackgroundAppRefreshCoordinator()

    public static let normalRefreshIntervalSeconds: TimeInterval = 15 * 60
    public static let lowPowerRefreshIntervalSeconds: TimeInterval = 30 * 60
    public static let defaultRefreshTimeoutSeconds: TimeInterval = 18.0
    public static let maxAttachmentRetriesPerRefresh = 4

    private let lock = NSLock()
    private var didRegisterTask = false
    private var isRefreshInFlight = false
    private var activeTask: Task<BackgroundRefreshOutcome, Never>?
    private let uploadHandoffStore: BackgroundAttachmentUploadHandoffStore

    public init(uploadHandoffStore: BackgroundAttachmentUploadHandoffStore = .shared) {
        self.uploadHandoffStore = uploadHandoffStore
    }

    public static func taskIdentifier(forBundleIdentifier bundleIdentifier: String) -> String {
        let trimmed = bundleIdentifier.trimmingCharacters(in: .whitespacesAndNewlines)
        let base = trimmed.isEmpty ? GoatAppIdentity.preview.bundleIdentifier : trimmed
        return "\(base).refresh"
    }

    public static func isTaskIdentifierPermitted(
        _ identifier: String,
        infoDictionary: [String: Any]? = Bundle.main.infoDictionary
    ) -> Bool {
        guard let permitted = infoDictionary?["BGTaskSchedulerPermittedIdentifiers"] as? [String] else {
            return false
        }
        return permitted.contains(identifier)
    }

    public static func earliestBeginDate(now: Date = Date(), isLowPowerMode: Bool) -> Date {
        let interval = isLowPowerMode ? lowPowerRefreshIntervalSeconds : normalRefreshIntervalSeconds
        return now.addingTimeInterval(interval)
    }

    public func registerIfAvailable(
        bootstrap: GoatAppBootstrap,
        infoDictionary: [String: Any]? = Bundle.main.infoDictionary
    ) {
        #if canImport(BackgroundTasks) && os(iOS)
        guard Bundle.main.bundleURL.pathExtension == "app",
              NSClassFromString("XCTestCase") == nil
        else {
            return
        }
        let identifier = Self.taskIdentifier(forBundleIdentifier: bootstrap.identity.bundleIdentifier)
        guard Self.isTaskIdentifierPermitted(identifier, infoDictionary: infoDictionary) else {
            return
        }
        let shouldRegister = lock.withLock { () -> Bool in
            guard !didRegisterTask else { return false }
            didRegisterTask = true
            return true
        }
        guard shouldRegister else { return }
        BGTaskScheduler.shared.register(forTaskWithIdentifier: identifier, using: nil) { [weak self, weak bootstrap] task in
            guard let refreshTask = task as? BGAppRefreshTask else {
                task.setTaskCompleted(success: false)
                return
            }
            guard let self, let bootstrap else {
                refreshTask.setTaskCompleted(success: false)
                return
            }
            self.handleBGAppRefreshTask(refreshTask, bootstrap: bootstrap)
        }
        #else
        _ = (bootstrap, infoDictionary)
        #endif
    }

    public func scheduleIfAvailable(
        bundleIdentifier: String,
        infoDictionary: [String: Any]? = Bundle.main.infoDictionary,
        isLowPowerMode: Bool = ProcessInfo.processInfo.isLowPowerModeEnabled
    ) {
        #if canImport(BackgroundTasks) && os(iOS)
        guard Bundle.main.bundleURL.pathExtension == "app",
              NSClassFromString("XCTestCase") == nil
        else {
            return
        }
        let identifier = Self.taskIdentifier(forBundleIdentifier: bundleIdentifier)
        guard Self.isTaskIdentifierPermitted(identifier, infoDictionary: infoDictionary) else {
            return
        }
        let request = BGAppRefreshTaskRequest(identifier: identifier)
        request.earliestBeginDate = Self.earliestBeginDate(isLowPowerMode: isLowPowerMode)
        do {
            try BGTaskScheduler.shared.submit(request)
        } catch {
            GoatCoreLog.warning("BGAppRefreshTask submit deferred (\(identifier)): \(error.localizedDescription)")
        }
        #else
        _ = (bundleIdentifier, infoDictionary, isLowPowerMode)
        #endif
    }

    /// Deterministically quiesces SQLite and sockets when a background wake (BGAppRefreshTask or
    /// background interactive notification action) completes while the app is in `.background`,
    /// awaiting `SerialSuspensionCoordinator.afterQueuedCalls` to prevent `0xdead10cc` (C-Gate R1 #2).
    public static func quiesceBackgroundSQLiteIfNeeded(bootstrap: GoatAppBootstrap) async {
        guard bootstrap.suspensionCoordinator.currentState == .background else { return }
        bootstrap.handleBackgroundTimeExpiring()
        await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
            bootstrap.suspensionCoordinator.afterQueuedCalls {
                continuation.resume()
            }
        }
    }

    /// Foreground resume trigger so pending attachment uploads interrupted before suspension
    /// resume promptly once the app becomes active post-cutover.
    public func resumePendingAttachmentUploadsIfNeeded(bootstrap: GoatAppBootstrap) {
        guard bootstrap.protectedDataGate.isAvailableNow,
              bootstrap.cutoverGate.allowsClientStartupSync,
              let client = bootstrap.existingLiveClientIfInitialized()
        else {
            return
        }
        let store = uploadHandoffStore
        Task.detached(priority: .utility) {
            _ = await Self.drainResumableAttachmentUploads(
                client: client,
                store: store,
                maxRetries: Self.maxAttachmentRetriesPerRefresh
            )
        }
    }

    /// Executes one bounded background refresh pass (single-flight, cutover & protected-data gated,
    /// resumable attachment upload drain + workspace badge sync).
    public func performBoundedRefresh(
        isProtectedDataAvailable: Bool,
        allowsClientStartup: Bool,
        clientProvider: @escaping @Sendable () -> (any GoatCoreClientProtocol)?,
        badgeCoordinator: MultiHostBadgeCoordinator = .shared,
        timeoutSeconds: TimeInterval = defaultRefreshTimeoutSeconds
    ) async -> BackgroundRefreshOutcome {
        guard isProtectedDataAvailable, allowsClientStartup else {
            return BackgroundRefreshOutcome(
                status: .skippedLockedOrPreCutover,
                retriedAttachmentUploads: 0,
                deliveredAttachmentUploads: 0,
                syncedWorkspaceSnapshot: false
            )
        }
        let acquired = lock.withLock { () -> Bool in
            guard !isRefreshInFlight else { return false }
            isRefreshInFlight = true
            return true
        }
        guard acquired else {
            return BackgroundRefreshOutcome(
                status: .skippedAlreadyInFlight,
                retriedAttachmentUploads: 0,
                deliveredAttachmentUploads: 0,
                syncedWorkspaceSnapshot: false
            )
        }

        let store = uploadHandoffStore
        let clampedTimeout = max(0.05, timeoutSeconds)
        let workTask = Task<BackgroundRefreshOutcome, Never> {
            guard let client = clientProvider() else {
                return BackgroundRefreshOutcome(
                    status: .skippedLockedOrPreCutover,
                    retriedAttachmentUploads: 0,
                    deliveredAttachmentUploads: 0,
                    syncedWorkspaceSnapshot: false
                )
            }
            return await withTaskGroup(of: BackgroundRefreshOutcome.self) { group in
                group.addTask {
                    await Self.executeRefreshBody(client: client, store: store, badgeCoordinator: badgeCoordinator)
                }
                group.addTask {
                    try? await Task.sleep(for: .seconds(clampedTimeout))
                    return BackgroundRefreshOutcome(
                        status: .expiredOrCancelled,
                        retriedAttachmentUploads: 0,
                        deliveredAttachmentUploads: 0,
                        syncedWorkspaceSnapshot: false
                    )
                }
                let first = await group.next() ?? BackgroundRefreshOutcome(
                    status: .expiredOrCancelled,
                    retriedAttachmentUploads: 0,
                    deliveredAttachmentUploads: 0,
                    syncedWorkspaceSnapshot: false
                )
                group.cancelAll()
                return first
            }
        }
        lock.withLock { activeTask = workTask }
        let outcome = await workTask.value
        lock.withLock {
            activeTask = nil
            isRefreshInFlight = false
        }
        return outcome
    }

    public func cancelActiveRefresh() {
        let task = lock.withLock { activeTask }
        task?.cancel()
    }

    #if canImport(BackgroundTasks) && os(iOS)
    private final class BGAppRefreshCompletionBox: @unchecked Sendable {
        private let lock = NSLock()
        private var task: BGAppRefreshTask?

        init(_ task: BGAppRefreshTask) {
            self.task = task
        }

        func complete(success: Bool) {
            let pending = lock.withLock { () -> BGAppRefreshTask? in
                defer { task = nil }
                return task
            }
            pending?.setTaskCompleted(success: success)
        }
    }

    private func handleBGAppRefreshTask(_ task: BGAppRefreshTask, bootstrap: GoatAppBootstrap) {
        scheduleIfAvailable(bundleIdentifier: bootstrap.identity.bundleIdentifier)
        let completionBox = BGAppRefreshCompletionBox(task)
        task.expirationHandler = { @Sendable [weak self, weak bootstrap] in
            self?.cancelActiveRefresh()
            if let bootstrap {
                bootstrap.handleBackgroundTimeExpiring()
                bootstrap.suspensionCoordinator.afterQueuedCalls {
                    completionBox.complete(success: false)
                }
            } else {
                completionBox.complete(success: false)
            }
        }
        Task.detached(priority: .utility) { [weak self, weak bootstrap] in
            guard let self, let bootstrap else {
                completionBox.complete(success: false)
                return
            }
            let isProtectedDataReady = bootstrap.protectedDataGate.isAvailableNow
            let cutoverAllows: Bool
            if isProtectedDataReady {
                let cutover = await bootstrap.awaitCutoverMigration(waitForUnlock: false)
                cutoverAllows = cutover.allowsClientStartup
            } else {
                cutoverAllows = false
            }
            let outcome = await self.performBoundedRefresh(
                isProtectedDataAvailable: isProtectedDataReady,
                allowsClientStartup: cutoverAllows,
                clientProvider: { bootstrap.resolveLiveClientPostCutover() }
            )
            await Self.quiesceBackgroundSQLiteIfNeeded(bootstrap: bootstrap)
            completionBox.complete(success: outcome.succeeded)
        }
    }
    #endif

    private static func executeRefreshBody(
        client: any GoatCoreClientProtocol,
        store: BackgroundAttachmentUploadHandoffStore,
        badgeCoordinator: MultiHostBadgeCoordinator
    ) async -> BackgroundRefreshOutcome {
        if Task.isCancelled {
            return BackgroundRefreshOutcome(
                status: .expiredOrCancelled,
                retriedAttachmentUploads: 0,
                deliveredAttachmentUploads: 0,
                syncedWorkspaceSnapshot: false
            )
        }

        if let live = client as? LiveGoatCoreClient,
           let docsURI = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask).first?.absoluteString
        {
            _ = try? live.rebaseOutboxAttachments(currentDocumentsURI: docsURI)
        }

        // Sync workspace first so paired sockets dial/connect before draining pending attachment uploads (C-Gate R1 #9).
        var syncedSnapshot = false
        do {
            let snapshot = try await client.loadWorkspaceSnapshot()
            _ = badgeCoordinator.syncWorkspaceHosts(
                machines: snapshot.machines,
                inboxItems: snapshot.inboxItems,
                isLiveWorkspaceLoaded: true
            )
            syncedSnapshot = true
        } catch is CancellationError {
            return BackgroundRefreshOutcome(
                status: .expiredOrCancelled,
                retriedAttachmentUploads: 0,
                deliveredAttachmentUploads: 0,
                syncedWorkspaceSnapshot: false
            )
        } catch {
            syncedSnapshot = false
        }

        if Task.isCancelled {
            return BackgroundRefreshOutcome(
                status: .expiredOrCancelled,
                retriedAttachmentUploads: 0,
                deliveredAttachmentUploads: 0,
                syncedWorkspaceSnapshot: syncedSnapshot
            )
        }

        let (retried, delivered) = await drainResumableAttachmentUploads(
            client: client,
            store: store,
            maxRetries: maxAttachmentRetriesPerRefresh
        )
        if Task.isCancelled {
            return BackgroundRefreshOutcome(
                status: .expiredOrCancelled,
                retriedAttachmentUploads: retried,
                deliveredAttachmentUploads: delivered,
                syncedWorkspaceSnapshot: syncedSnapshot
            )
        }

        let status: BackgroundRefreshOutcome.Status = (syncedSnapshot || delivered > 0) ? .completed : .failed
        return BackgroundRefreshOutcome(
            status: status,
            retriedAttachmentUploads: retried,
            deliveredAttachmentUploads: delivered,
            syncedWorkspaceSnapshot: syncedSnapshot
        )
    }

    private static func drainResumableAttachmentUploads(
        client: any GoatCoreClientProtocol,
        store: BackgroundAttachmentUploadHandoffStore,
        maxRetries: Int
    ) async -> (retried: Int, delivered: Int) {
        // Only record `.failed` new-thread creations: `LiveGoatCoreClient.retryOutboxMessage` rejects already-`.queued` rows (C-Gate R1 #9).
        if let pendingCreations = try? await client.pendingNewThreadCreations() {
            for creation in pendingCreations where creation.attachmentCount > 0 {
                if case .failed = creation.status {
                    await store.recordPending(
                        BackgroundAttachmentUploadHandoffRecord(
                            entryID: creation.outboxEntryID,
                            environmentID: creation.environmentId,
                            threadID: creation.threadRef.threadId,
                            attachmentCount: creation.attachmentCount
                        )
                    )
                }
            }
        }

        let candidates = await store.pendingEntries(maxCount: maxRetries)
        guard !candidates.isEmpty else { return (0, 0) }
        var retried = 0
        var delivered = 0
        for candidate in candidates {
            guard !Task.isCancelled else { break }
            retried += 1
            do {
                let sent = try await client.retryOutboxMessage(entryID: candidate.entryID)
                // `new-thread-*` retry flips failed -> queued for outbox drain (localTime == .queued),
                // whereas direct thread outbox retry delivers immediately (localTime == .now).
                await store.markDelivered(entryID: candidate.entryID)
                if case .now = sent.localTime {
                    delivered += 1
                }
            } catch is CancellationError {
                break
            } catch GoatCoreError.environmentOffline {
                await store.markAttemptFailed(entryID: candidate.entryID, permanent: false)
                break
            } catch {
                let permanent = LiveGoatCoreClient.isPermanentOutboxDrainError(error)
                await store.markAttemptFailed(entryID: candidate.entryID, permanent: permanent)
            }
        }
        return (retried, delivered)
    }
}
