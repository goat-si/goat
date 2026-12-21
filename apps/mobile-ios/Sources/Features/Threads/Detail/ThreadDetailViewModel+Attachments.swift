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
}
