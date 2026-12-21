import Foundation
import UniformTypeIdentifiers

/// Composer attachment staging: copies picked files into the app staging folder off the main actor and
/// removes owned copies once they are sent or dropped.
extension ThreadDetailViewModel {
    public func addStagedAttachment(_ attachment: ComposerAttachmentItem) {
        guard !stagedAttachments.contains(where: { $0.id == attachment.id }) else { return }
        stagedAttachments.append(attachment)
    }

    /// Production file-picker entry point called by `ThreadComposerComponents.fileImporter`.
    /// Immediately marks `isStagingAttachments = true` (gating sends) and dispatches zero-copy
    /// `FileManager.copyItem` work completely off `@MainActor` (C-Gate P1).
    public func stageImportedFileURLs(_ urls: [URL]) {
        guard !urls.isEmpty else { return }
        sendErrorMessage = nil
        beginStagingOperation()
        let scopedInputs = urls.map { url in
            ScopedAttachmentURL(url: url, didStartScope: url.startAccessingSecurityScopedResource())
        }
        let task = Task { @MainActor [weak self] in
            let result = await Task.detached(priority: .userInitiated) {
                Self.copyScopedAttachmentsToStaging(inputs: scopedInputs, stagingDirectory: nil)
            }.value
            guard let self else {
                // ViewModel deallocated mid-copy: immediately clean up orphaned staged copies (C-Gate R3 P2).
                let orphaned = Array(result.ownedURLsByID.values)
                if !orphaned.isEmpty {
                    Task.detached(priority: .utility) {
                        let fm = FileManager.default
                        for url in orphaned {
                            try? fm.removeItem(at: url)
                        }
                    }
                }
                return
            }
            self.applyStagingResult(result)
            self.endStagingOperation()
        }
        pendingStagingTasks.append(task)
    }

    /// Synchronous test-compatible overload accepting an explicit `stagingDirectory` while still using
    /// zero-copy `FileManager.copyItem` (avoiding `Data(contentsOf:)` full-file RAM spikes).
    public func stageImportedFileURLs(_ urls: [URL], stagingDirectory: URL) {
        sendErrorMessage = nil
        let scopedInputs = urls.map { url in
            ScopedAttachmentURL(url: url, didStartScope: url.startAccessingSecurityScopedResource())
        }
        let result = Self.copyScopedAttachmentsToStaging(inputs: scopedInputs, stagingDirectory: stagingDirectory)
        applyStagingResult(result)
    }

    /// Async entry point performing attachment file validation and zero-copy staging completely off `@MainActor`.
    public func stageImportedFileURLsAsync(_ urls: [URL], stagingDirectory: URL? = nil) async {
        guard !urls.isEmpty else { return }
        sendErrorMessage = nil
        beginStagingOperation()
        let scopedInputs = urls.map { url in
            ScopedAttachmentURL(url: url, didStartScope: url.startAccessingSecurityScopedResource())
        }
        let result = await Task.detached(priority: .userInitiated) {
            Self.copyScopedAttachmentsToStaging(inputs: scopedInputs, stagingDirectory: stagingDirectory)
        }.value
        applyStagingResult(result)
        endStagingOperation()
    }

    /// Awaits all background attachment staging operations started via `stageImportedFileURLs(_:)`.
    public func waitForPendingAttachmentStaging() async {
        while !pendingStagingTasks.isEmpty {
            let tasks = pendingStagingTasks
            pendingStagingTasks.removeAll()
            for task in tasks {
                await task.value
            }
        }
    }

    /// Deterministically awaits all background staged-file unlink tasks.
    public func waitForPendingAttachmentCleanup() async {
        while !pendingCleanupTasks.isEmpty {
            let tasks = Array(pendingCleanupTasks.values)
            for task in tasks {
                await task.value
            }
            await Task.yield()
        }
    }

    struct ScopedAttachmentURL: Sendable {
        let url: URL
        let didStartScope: Bool
    }

    struct AttachmentStagingBatchResult: Sendable {
        let items: [ComposerAttachmentItem]
        let ownedURLsByID: [String: URL]
        let lastError: String?
    }

    func beginStagingOperation() {
        activeStagingOperationCount += 1
        isStagingAttachments = true
    }

    func endStagingOperation() {
        activeStagingOperationCount = max(0, activeStagingOperationCount - 1)
        isStagingAttachments = activeStagingOperationCount > 0
    }

    func applyStagingResult(_ result: AttachmentStagingBatchResult) {
        if let err = result.lastError {
            sendErrorMessage = err
        }
        for (id, url) in result.ownedURLsByID {
            ownedStagedFileURLsByID[id] = url
        }
        for item in result.items {
            addStagedAttachment(item)
        }
    }

    nonisolated static func copyScopedAttachmentsToStaging(
        inputs: [ScopedAttachmentURL],
        stagingDirectory: URL?
    ) -> AttachmentStagingBatchResult {
        defer {
            for input in inputs where input.didStartScope {
                input.url.stopAccessingSecurityScopedResource()
            }
        }
        let fileManager = FileManager.default
        let targetDir: URL
        if let stagingDirectory {
            targetDir = stagingDirectory
        } else {
            let base = fileManager.urls(for: .cachesDirectory, in: .userDomainMask).first
                ?? fileManager.temporaryDirectory
            targetDir = base.appendingPathComponent(appStagingDirectoryName, isDirectory: true)
        }

        do {
            try fileManager.createDirectory(at: targetDir, withIntermediateDirectories: true)
        } catch {
            return AttachmentStagingBatchResult(
                items: [],
                ownedURLsByID: [:],
                lastError: "Could not prepare attachment staging folder: \(error.localizedDescription)"
            )
        }

        var stagedItems: [ComposerAttachmentItem] = []
        var ownedURLs: [String: URL] = [:]
        var lastError: String?

        for input in inputs {
            let url = input.url
            guard url.isFileURL else {
                lastError = "Only local files can be attached."
                continue
            }
            guard fileManager.fileExists(atPath: url.path),
                  fileManager.isReadableFile(atPath: url.path) else {
                lastError = "Selected file '\(url.lastPathComponent)' could not be read."
                continue
            }
            let values: URLResourceValues
            do {
                values = try url.resourceValues(forKeys: [.isRegularFileKey, .contentTypeKey, .fileSizeKey])
            } catch {
                lastError = "Could not inspect '\(url.lastPathComponent)': \(error.localizedDescription)"
                continue
            }
            guard values.isRegularFile == true else {
                lastError = "Folders cannot be attached directly."
                continue
            }

            let sanitizedName = url.lastPathComponent.replacingOccurrences(of: "/", with: "_")
            let stagedURL = targetDir.appendingPathComponent("\(UUID().uuidString.prefix(8))-\(sanitizedName)")
            do {
                try fileManager.copyItem(at: url, to: stagedURL)
                let byteCount: Int64
                if let size = values.fileSize {
                    byteCount = Int64(size)
                } else if let attrs = try? fileManager.attributesOfItem(atPath: stagedURL.path),
                          let num = attrs[.size] as? NSNumber {
                    byteCount = num.int64Value
                } else {
                    byteCount = 0
                }
                let mimeType = values.contentType?.preferredMIMEType ?? "application/octet-stream"
                let itemID = "att-\(stagedURL.lastPathComponent)"
                let item = ComposerAttachmentItem(
                    id: itemID,
                    fileName: sanitizedName,
                    mimeType: mimeType,
                    sizeLabel: StorageCacheBreakdown.formatBytes(byteCount),
                    localURI: stagedURL.absoluteString
                )
                stagedItems.append(item)
                ownedURLs[itemID] = stagedURL
            } catch {
                lastError = "Could not copy '\(sanitizedName)' into staging: \(error.localizedDescription)"
            }
        }

        return AttachmentStagingBatchResult(
            items: stagedItems,
            ownedURLsByID: ownedURLs,
            lastError: lastError
        )
    }

    /// Canonical app-owned staging root (`Caches/t3-composer-attachments`).
    internal nonisolated static func defaultAppStagingRootURL() -> URL {
        let fileManager = FileManager.default
        let base = fileManager.urls(for: .cachesDirectory, in: .userDomainMask).first
            ?? fileManager.temporaryDirectory
        return base.appendingPathComponent(appStagingDirectoryName, isDirectory: true)
            .resolvingSymlinksInPath()
            .standardizedFileURL
    }

    /// Strict ownership check for persisted outbox cleanup: ONLY direct regular non-symlink files
    /// residing immediately inside the exact canonical `defaultAppStagingRootURL()` qualify.
    /// Rejects arbitrary paths outside the real staging root (even if they contain a folder named
    /// `t3-composer-attachments`), symlinks, and directories (C-Gate R3 P1).
    nonisolated static func isDirectRegularFileInExactAppStagingRoot(_ url: URL) -> Bool {
        guard url.isFileURL else { return false }
        let appRoot = defaultAppStagingRootURL()
        let standardized = url.standardizedFileURL
        guard standardized.deletingLastPathComponent().resolvingSymlinksInPath().standardizedFileURL.path == appRoot.path else {
            return false
        }
        guard let values = try? standardized.resourceValues(forKeys: [.isRegularFileKey, .isSymbolicLinkKey]),
              values.isRegularFile == true,
              values.isSymbolicLink != true
        else {
            return false
        }
        let resolvedTarget = standardized.resolvingSymlinksInPath().standardizedFileURL
        return resolvedTarget.deletingLastPathComponent().path == appRoot.path
    }

    /// Deletes app-owned staged attachment copies (explicitly tracked in `ownedStagedFileURLsByID` OR
    /// verified as direct regular non-symlink files inside the exact canonical app staging root).
    func deleteOwnedStagedFiles(for attachments: [ComposerAttachmentItem]) {
        var urlsToDelete: [URL] = []
        var seenPaths: Set<String> = []
        for attachment in attachments {
            if let ownedURL = ownedStagedFileURLsByID.removeValue(forKey: attachment.id) {
                let path = ownedURL.standardizedFileURL.path
                if seenPaths.insert(path).inserted {
                    urlsToDelete.append(ownedURL)
                }
            } else if let uri = URL(string: attachment.localURI),
                      Self.isDirectRegularFileInExactAppStagingRoot(uri)
            {
                let path = uri.standardizedFileURL.path
                if seenPaths.insert(path).inserted {
                    urlsToDelete.append(uri)
                }
            }
        }
        enqueueBackgroundUnlink(urlsToDelete)
    }

    func enqueueBackgroundUnlink(_ urls: [URL]) {
        guard !urls.isEmpty else { return }
        let token = UUID()
        let task = Task.detached(priority: .utility) {
            let fm = FileManager.default
            for url in urls {
                try? fm.removeItem(at: url)
            }
        }
        pendingCleanupTasks[token] = task
        Task { @MainActor [weak self] in
            await task.value
            self?.pendingCleanupTasks.removeValue(forKey: token)
        }
    }

    /// Tracks a server-uploaded draft attachment ID so removing the staged attachment triggers `delete_attachment_upload`.
    public func registerUploadedAttachment(
        localID: String,
        transportEnvironmentID: String,
        uploadedAttachmentID: String
    ) {
        uploadedAttachmentIDsByLocalID[localID] = (
            transportEnvironmentID: transportEnvironmentID,
            uploadedAttachmentID: uploadedAttachmentID
        )
    }

    public func removeStagedAttachment(id: String) {
        let matching = stagedAttachments.filter { $0.id == id }
        stagedAttachments.removeAll { $0.id == id }
        if !matching.isEmpty {
            deleteOwnedStagedFiles(for: matching)
        } else if let ownedURL = ownedStagedFileURLsByID.removeValue(forKey: id) {
            enqueueBackgroundUnlink([ownedURL])
        }
        if let uploaded = uploadedAttachmentIDsByLocalID.removeValue(forKey: id),
           let fleetClient = client as? any GoatCoreNewTaskFleetClient {
            let transportEnvID = uploaded.transportEnvironmentID
            let uploadedAttachmentID = uploaded.uploadedAttachmentID
            Task.detached(priority: .utility) {
                try? await fleetClient.deleteAttachmentUpload(
                    transportEnvironmentId: transportEnvID,
                    attachmentId: uploadedAttachmentID
                )
            }
        }
    }

    // MARK: - Feed html.render Attachment URL Resolution (`threadFeedAttachmentURL`)

    /// Environment ID used when minting host capability URLs (`create_asset_url`) for `html.render` feed items.
    public var resolvedAttachmentEnvironmentID: String? {
        if let explicit = machineID?.trimmingCharacters(in: .whitespacesAndNewlines), !explicit.isEmpty {
            return explicit
        }
        if case .loaded(let detail) = loadState {
            let loaded = detail.summary.machineID.trimmingCharacters(in: .whitespacesAndNewlines)
            if !loaded.isEmpty { return loaded }
        }
        return HostScopedThreadID.environmentID(from: threadID)
    }

    /// Machine-isolated cache scope preventing collisions across paired machines even when `machineID == nil`.
    public var resolvedAttachmentCacheScope: ThreadFeedAttachmentCacheScope {
        let env = resolvedAttachmentEnvironmentID ?? "default"
        let normalizedThread = HostScopedThreadID.rawThreadID(from: threadID)
            .trimmingCharacters(in: .whitespacesAndNewlines)
        return ThreadFeedAttachmentCacheScope(environmentID: env, threadID: normalizedThread)
    }

    /// Synchronous `threadFeedAttachmentURL` closure for `EnvironmentValues.threadFeedAttachmentURL`.
    /// Returns the authenticated loopback/HTTPS URL from the thread's expiry-checked cache once resolved.
    public func threadFeedAttachmentURLResolver(
        cache: ThreadFeedAttachmentURLCache = .shared
    ) -> (@Sendable (String) -> URL?) {
        let scope = resolvedAttachmentCacheScope
        return { attachmentID in
            cache.validURL(scope: scope, attachmentID: attachmentID)
        }
    }

    /// Async capability-URL loader for `html.render` cards (`create_asset_url` -> Pen HTTP -> `LiveLoopbackAssetServer`).
    /// Preserves remote `goat2-remote:<nodeId>:<inner>` and fleet-peer routing via `GoatCoreMcpAppClient.mcpAppAssetURL`.
    public func makeThreadFeedAttachmentURLLoader(
        cache: ThreadFeedAttachmentURLCache = .shared
    ) -> (@Sendable (String) async throws -> GoatMcpAppAssetURL)? {
        guard let assetClient = client as? any GoatCoreMcpAppClient else { return nil }
        let trimmedThreadID = threadID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedThreadID.isEmpty else { return nil }
        let envID = resolvedAttachmentEnvironmentID
        let scope = resolvedAttachmentCacheScope
        return { attachmentID in
            let trimmedAttachment = attachmentID.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !trimmedAttachment.isEmpty else {
                throw GoatCoreError.rpcFailure(message: "Attachment ID is required.")
            }
            if let cached = cache.validAsset(scope: scope, attachmentID: trimmedAttachment) {
                return cached
            }
            let asset = try await assetClient.mcpAppAssetURL(
                threadID: trimmedThreadID,
                environmentID: envID,
                attachmentID: trimmedAttachment
            )
            guard LiveHtmlSecurityPolicy.isValidAssetSourceURL(asset.url) else {
                throw GoatCoreError.rpcFailure(message: "Host returned an unsafe HTML render asset URL.")
            }
            cache.store(
                scope: scope,
                attachmentID: trimmedAttachment,
                url: asset.url,
                expiresAt: asset.expiresAt
            )
            return asset
        }
    }

    /// Evicts a cached capability URL so a manual Retry mints a fresh `create_asset_url` token.
    public func makeThreadFeedAttachmentURLInvalidator(
        cache: ThreadFeedAttachmentURLCache = .shared
    ) -> (@Sendable (String) -> Void) {
        let scope = resolvedAttachmentCacheScope
        return { attachmentID in
            cache.invalidate(scope: scope, attachmentID: attachmentID)
        }
    }
}

/// Composite `(environmentID, threadID)` scope isolating cached `html.render` URLs per machine and thread.
public struct ThreadFeedAttachmentCacheScope: Hashable, Sendable {
    public let environmentID: String
    public let threadID: String

    public init(environmentID: String, threadID: String) {
        self.environmentID = environmentID
        self.threadID = threadID
    }
}

/// Bounded, thread-safe, expiry-aware cache backing synchronous `EnvironmentValues.threadFeedAttachmentURL`
/// lookups for `html.render` cards across `LazyVStack` recycling.
public final class ThreadFeedAttachmentURLCache: @unchecked Sendable {
    public static let shared = ThreadFeedAttachmentURLCache()
    private static let maxEntries = 64
    static let expirySafetyMargin: TimeInterval = 5

    private struct CacheKey: Hashable {
        let scope: ThreadFeedAttachmentCacheScope
        let attachmentID: String
    }

    private struct Entry {
        let url: URL
        let expiresAt: Date
    }

    private let lock = NSLock()
    private var entriesByKey: [CacheKey: Entry] = [:]
    private var lruKeys: [CacheKey] = []

    public init() {}

    public func validAsset(
        scope: ThreadFeedAttachmentCacheScope,
        attachmentID: String,
        now: Date = Date()
    ) -> GoatMcpAppAssetURL? {
        let trimmed = attachmentID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !scope.environmentID.isEmpty, !scope.threadID.isEmpty, !trimmed.isEmpty else { return nil }
        let key = CacheKey(scope: scope, attachmentID: trimmed)
        return lock.withLock {
            guard let entry = entriesByKey[key] else { return nil }
            guard entry.expiresAt > now.addingTimeInterval(Self.expirySafetyMargin) else {
                entriesByKey.removeValue(forKey: key)
                lruKeys.removeAll { $0 == key }
                return nil
            }
            lruKeys.removeAll { $0 == key }
            lruKeys.append(key)
            return GoatMcpAppAssetURL(url: entry.url, expiresAt: entry.expiresAt)
        }
    }

    public func validURL(
        scope: ThreadFeedAttachmentCacheScope,
        attachmentID: String,
        now: Date = Date()
    ) -> URL? {
        validAsset(scope: scope, attachmentID: attachmentID, now: now)?.url
    }

    public func store(scope: ThreadFeedAttachmentCacheScope, attachmentID: String, url: URL, expiresAt: Date) {
        let trimmed = attachmentID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !scope.environmentID.isEmpty, !scope.threadID.isEmpty, !trimmed.isEmpty,
              LiveHtmlSecurityPolicy.isValidAssetSourceURL(url) else { return }
        let key = CacheKey(scope: scope, attachmentID: trimmed)
        lock.withLock {
            entriesByKey[key] = Entry(url: url, expiresAt: expiresAt)
            lruKeys.removeAll { $0 == key }
            lruKeys.append(key)
            while lruKeys.count > Self.maxEntries {
                let evicted = lruKeys.removeFirst()
                entriesByKey.removeValue(forKey: evicted)
            }
        }
    }

    public func invalidate(scope: ThreadFeedAttachmentCacheScope, attachmentID: String) {
        let trimmed = attachmentID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !scope.environmentID.isEmpty, !scope.threadID.isEmpty, !trimmed.isEmpty else { return }
        let key = CacheKey(scope: scope, attachmentID: trimmed)
        lock.withLock {
            entriesByKey.removeValue(forKey: key)
            lruKeys.removeAll { $0 == key }
        }
    }
}
