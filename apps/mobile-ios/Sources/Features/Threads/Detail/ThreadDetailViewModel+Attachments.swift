import Foundation
import UniformTypeIdentifiers

/// Composer attachment staging: copies picked files into the app staging folder off the main actor and
/// removes owned copies once they are sent or dropped.
extension ThreadDetailViewModel {
    /// Contract attachment caps (`packages/contracts/src/chatAttachment.ts:14-17`, Android `ComposerAttachLogic.kt:13-39`, S2-P1-7).
    public nonisolated static let maxAttachmentsPerMessage = 100
    public nonisolated static let maxImageAttachmentBytes: Int64 = 10 * 1024 * 1024
    public nonisolated static let maxFileAttachmentBytes: Int64 = 50 * 1024 * 1024
    public nonisolated static let maxTotalImageAttachmentBytes: Int64 = 80 * 1024 * 1024

    private nonisolated static let imageFileExtensions: Set<String> = [
        "jpg", "jpeg", "png", "gif", "webp", "heic", "heif", "bmp",
    ]

    public nonisolated static func isImageAttachment(fileName: String, mimeType: String?) -> Bool {
        let normalizedMime = mimeType?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() ?? ""
        if normalizedMime.hasPrefix("image/") { return true }
        let ext = URL(fileURLWithPath: fileName).pathExtension.lowercased()
        return imageFileExtensions.contains(ext)
    }

    public nonisolated static func attachmentByteSize(for attachment: ComposerAttachmentItem) -> Int64 {
        let trimmedURI = attachment.localURI.trimmingCharacters(in: .whitespacesAndNewlines)
        let fileURL: URL? = if let parsed = URL(string: trimmedURI), parsed.isFileURL {
            parsed
        } else if trimmedURI.hasPrefix("/") {
            URL(fileURLWithPath: trimmedURI)
        } else {
            nil
        }
        if let fileURL {
            if let values = try? fileURL.resourceValues(forKeys: [.fileSizeKey]), let size = values.fileSize {
                return Int64(max(0, size))
            }
            if let attrs = try? FileManager.default.attributesOfItem(atPath: fileURL.path),
               let num = attrs[.size] as? NSNumber {
                return max(0, num.int64Value)
            }
        }
        return parseSizeLabelBytes(attachment.sizeLabel)
    }

    public nonisolated static func totalImageAttachmentBytes(for attachments: [ComposerAttachmentItem]) -> Int64 {
        var total: Int64 = 0
        for attachment in attachments where isImageAttachment(fileName: attachment.fileName, mimeType: attachment.mimeType) {
            let (next, overflow) = total.addingReportingOverflow(attachmentByteSize(for: attachment))
            total = overflow ? Int64.max : next
        }
        return total
    }

    public func validateStagedAttachmentsForSend(_ attachments: [ComposerAttachmentItem]) -> String? {
        guard !attachments.isEmpty else { return nil }
        let isKo = GoatL10n.isKoreanLocale(GoatL10n.activeLocale)
        if attachments.count > Self.maxAttachmentsPerMessage {
            return Self.attachmentCountLimitErrorMessage(isKorean: isKo)
        }
        var totalImages: Int64 = 0
        for item in attachments {
            let size = Self.attachmentByteSize(for: item)
            if Self.isImageAttachment(fileName: item.fileName, mimeType: item.mimeType) {
                if size > Self.maxImageAttachmentBytes {
                    return Self.imageSizeLimitErrorMessage(fileName: item.fileName, isKorean: isKo)
                }
                let (next, overflow) = totalImages.addingReportingOverflow(size)
                if overflow || next > Self.maxTotalImageAttachmentBytes {
                    return Self.totalImageLimitErrorMessage(isKorean: isKo)
                }
                totalImages = next
            } else if size > Self.maxFileAttachmentBytes {
                return Self.fileSizeLimitErrorMessage(fileName: item.fileName, isKorean: isKo)
            }
        }
        return nil
    }

    private nonisolated static func parseSizeLabelBytes(_ label: String) -> Int64 {
        let trimmed = label.trimmingCharacters(in: .whitespacesAndNewlines).uppercased()
        guard !trimmed.isEmpty else { return 0 }
        let parts = trimmed.split(separator: " ")
        guard let first = parts.first, let value = Double(first), value.isFinite, value >= 0 else { return 0 }
        let unit = parts.dropFirst().first.map(String.init) ?? "B"
        let multiplier: Double = switch unit {
        case "GB", "GIB": 1024 * 1024 * 1024
        case "MB", "MIB": 1024 * 1024
        case "KB", "KIB": 1024
        default: 1
        }
        let product = (value * multiplier).rounded()
        guard product.isFinite, product >= 0 else { return 0 }
        if product >= Double(Int64.max) { return Int64.max }
        return Int64(product)
    }

    /// The language of the limit messages. Callers only say if it is Korean. Any other language is the app's own.
    private nonisolated static func limitLocale(isKorean: Bool) -> Locale {
        isKorean ? Locale(identifier: "ko") : GoatL10n.activeLocale
    }

    nonisolated static func attachmentCountLimitErrorMessage(isKorean: Bool) -> String {
        GoatL10n.sourceText("You can attach up to \(maxAttachmentsPerMessage) files per message.", locale: limitLocale(isKorean: isKorean))
    }

    nonisolated static func imageSizeLimitErrorMessage(fileName: String, isKorean: Bool) -> String {
        GoatL10n.sourceText("'\(fileName)' exceeds the 10 MB image size limit.", locale: limitLocale(isKorean: isKorean))
    }

    nonisolated static func fileSizeLimitErrorMessage(fileName: String, isKorean: Bool) -> String {
        GoatL10n.sourceText("'\(fileName)' exceeds the 50 MB file size limit.", locale: limitLocale(isKorean: isKorean))
    }

    nonisolated static func totalImageLimitErrorMessage(isKorean: Bool) -> String {
        GoatL10n.sourceText("Attached images exceed the 80 MB per-message limit.", locale: limitLocale(isKorean: isKorean))
    }

    public func addStagedAttachment(_ attachment: ComposerAttachmentItem) {
        guard !stagedAttachments.contains(where: { $0.id == attachment.id }) else { return }
        let isKo = GoatL10n.isKoreanLocale(GoatL10n.activeLocale)
        guard stagedAttachments.count < Self.maxAttachmentsPerMessage else {
            sendErrorMessage = Self.attachmentCountLimitErrorMessage(isKorean: isKo)
            return
        }
        if Self.isImageAttachment(fileName: attachment.fileName, mimeType: attachment.mimeType) {
            let itemBytes = Self.attachmentByteSize(for: attachment)
            if itemBytes > Self.maxImageAttachmentBytes {
                if resizeAndStage(attachment) { return }
                sendErrorMessage = Self.imageSizeLimitErrorMessage(fileName: attachment.fileName, isKorean: isKo)
                return
            }
            let currentImageBytes = Self.totalImageAttachmentBytes(for: stagedAttachments)
            let (nextTotal, overflow) = currentImageBytes.addingReportingOverflow(itemBytes)
            if overflow || nextTotal > Self.maxTotalImageAttachmentBytes {
                sendErrorMessage = Self.totalImageLimitErrorMessage(isKorean: isKo)
                return
            }
        } else {
            let itemBytes = Self.attachmentByteSize(for: attachment)
            if itemBytes > Self.maxFileAttachmentBytes {
                sendErrorMessage = Self.fileSizeLimitErrorMessage(fileName: attachment.fileName, isKorean: isKo)
                return
            }
        }
        stagedAttachments.append(attachment)
    }

    /// Stages a smaller copy of an image over the limit (a pasted one). False when the file is not an image it can resize.
    private func resizeAndStage(_ attachment: ComposerAttachmentItem) -> Bool {
        guard let url = URL(string: attachment.localURI), url.isFileURL, ComposerImageFit.canResize(url) else { return false }
        let owned = ownedStagedFileURLsByID.removeValue(forKey: attachment.id)
        let isKorean = GoatL10n.isKoreanLocale(GoatL10n.activeLocale)
        beginStagingOperation()
        pendingStagingTasks.append(Task { @MainActor [weak self] in
            let result = await Task.detached(priority: .userInitiated) {
                let result = Self.copyScopedAttachmentsToStaging(
                    inputs: [ScopedAttachmentURL(url: url, didStartScope: false)], stagingDirectory: nil, isKorean: isKorean
                )
                if let owned { try? FileManager.default.removeItem(at: owned) }
                return result
            }.value
            guard let self else {
                for copy in result.ownedURLsByID.values { try? FileManager.default.removeItem(at: copy) }
                return
            }
            self.applyStagingResult(result)
            self.endStagingOperation()
        })
        return true
    }

    /// Production file-picker entry point called by `ThreadComposerComponents.fileImporter`.
    /// Immediately marks `isStagingAttachments = true` (gating sends) and dispatches zero-copy
    /// `FileManager.copyItem` work completely off `@MainActor` (C-Gate P1).
    public func stageImportedFileURLs(_ urls: [URL]) {
        guard !urls.isEmpty else { return }
        sendErrorMessage = nil
        beginStagingOperation()
        let existingCount = stagedAttachments.count
        let existingImageBytes = Self.totalImageAttachmentBytes(for: stagedAttachments)
        let isKorean = GoatL10n.isKoreanLocale(GoatL10n.activeLocale)
        let scopedInputs = urls.map { url in
            ScopedAttachmentURL(url: url, didStartScope: url.startAccessingSecurityScopedResource())
        }
        let task = Task { @MainActor [weak self] in
            let result = await Task.detached(priority: .userInitiated) {
                Self.copyScopedAttachmentsToStaging(
                    inputs: scopedInputs,
                    stagingDirectory: nil,
                    existingCount: existingCount,
                    existingImageBytes: existingImageBytes,
                    isKorean: isKorean
                )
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
        let existingCount = stagedAttachments.count
        let existingImageBytes = Self.totalImageAttachmentBytes(for: stagedAttachments)
        let isKorean = GoatL10n.isKoreanLocale(GoatL10n.activeLocale)
        let scopedInputs = urls.map { url in
            ScopedAttachmentURL(url: url, didStartScope: url.startAccessingSecurityScopedResource())
        }
        let result = Self.copyScopedAttachmentsToStaging(
            inputs: scopedInputs,
            stagingDirectory: stagingDirectory,
            existingCount: existingCount,
            existingImageBytes: existingImageBytes,
            isKorean: isKorean
        )
        applyStagingResult(result)
    }

    /// Async entry point performing attachment file validation and zero-copy staging completely off `@MainActor`.
    public func stageImportedFileURLsAsync(_ urls: [URL], stagingDirectory: URL? = nil, isWanted: @MainActor () -> Bool = { true }) async {
        guard !urls.isEmpty else { return }
        sendErrorMessage = nil
        beginStagingOperation()
        let existingCount = stagedAttachments.count
        let existingImageBytes = Self.totalImageAttachmentBytes(for: stagedAttachments)
        let isKorean = GoatL10n.isKoreanLocale(GoatL10n.activeLocale)
        let scopedInputs = urls.map { url in
            ScopedAttachmentURL(url: url, didStartScope: url.startAccessingSecurityScopedResource())
        }
        let result = await Task.detached(priority: .userInitiated) {
            Self.copyScopedAttachmentsToStaging(
                inputs: scopedInputs,
                stagingDirectory: stagingDirectory,
                existingCount: existingCount,
                existingImageBytes: existingImageBytes,
                isKorean: isKorean
            )
        }.value
        if isWanted() { applyStagingResult(result) } else { enqueueBackgroundUnlink(Array(result.ownedURLsByID.values)) }
        endStagingOperation()
    }

    /// Attachments in the draft and those still on their way into it.
    var attachmentSlotsInUse: Int { stagedAttachments.count + attachmentImports.items.count }

    /// The composer shows its attachment row for these too. A queued message that is being edited has its own files.
    var pendingAttachmentImports: [ComposerAttachmentImports.Item] {
        editingQueuedEntry == nil ? attachmentImports.items : []
    }

    /// Takes what the photo picker handed over. Send waits from here on until each file is in the draft, has failed or was
    /// removed. A file that fails is named above the composer, also when others arrive after it.
    @discardableResult
    func importPickedFiles(_ files: [ComposerPickedFile]) -> Task<Void, Never>? {
        guard !files.isEmpty else { return nil }
        sendErrorMessage = nil
        return attachmentImports.start(files) { [self] result, isWanted in
            let earlierFailure = sendErrorMessage
            switch result {
            case .success(let url): await stageImportedFileURLsAsync([url], isWanted: isWanted)
            case .failure(let error): sendErrorMessage = error.localizedDescription
            }
            if let earlierFailure { sendErrorMessage = earlierFailure }
        }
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
    }

    func endStagingOperation() {
        activeStagingOperationCount = max(0, activeStagingOperationCount - 1)
    }

    func applyStagingResult(_ result: AttachmentStagingBatchResult) {
        if let err = result.lastError {
            sendErrorMessage = err
        }
        var rejectedURLs: [URL] = []
        for item in result.items {
            let countBefore = stagedAttachments.count
            addStagedAttachment(item)
            if stagedAttachments.count > countBefore {
                if let url = result.ownedURLsByID[item.id] {
                    ownedStagedFileURLsByID[item.id] = url
                }
            } else if let url = result.ownedURLsByID[item.id] {
                rejectedURLs.append(url)
            }
        }
        if !rejectedURLs.isEmpty {
            enqueueBackgroundUnlink(rejectedURLs)
        }
    }

    nonisolated static func copyScopedAttachmentsToStaging(
        inputs: [ScopedAttachmentURL],
        stagingDirectory: URL?,
        existingCount: Int = 0,
        existingImageBytes: Int64 = 0,
        isKorean: Bool = false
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
                lastError: GoatL10n.sourceText("Could not prepare attachment staging folder: \(error.localizedDescription)")
            )
        }

        var stagedItems: [ComposerAttachmentItem] = []
        var ownedURLs: [String: URL] = [:]
        var lastError: String?
        var runningImageBytes = max(0, existingImageBytes)

        for input in inputs {
            if existingCount + stagedItems.count >= maxAttachmentsPerMessage {
                lastError = attachmentCountLimitErrorMessage(isKorean: isKorean)
                break
            }
            let url = input.url
            guard url.isFileURL else {
                lastError = GoatL10n.sourceText("Only local files can be attached.")
                continue
            }
            guard fileManager.fileExists(atPath: url.path),
                  fileManager.isReadableFile(atPath: url.path) else {
                lastError = GoatL10n.sourceText("Selected file '\(url.lastPathComponent)' could not be read.")
                continue
            }
            let values: URLResourceValues
            do {
                values = try url.resourceValues(forKeys: [.isRegularFileKey, .contentTypeKey, .fileSizeKey])
            } catch {
                lastError = GoatL10n.sourceText("Could not inspect '\(url.lastPathComponent)': \(error.localizedDescription)")
                continue
            }
            guard values.isRegularFile == true else {
                lastError = GoatL10n.sourceText("Folders cannot be attached directly.")
                continue
            }

            var sanitizedName = url.lastPathComponent.replacingOccurrences(of: "/", with: "_")
            var mimeType = values.contentType?.preferredMIMEType ?? "application/octet-stream"
            // An image over the limit goes as a smaller copy; one that cannot be resized meets the limit below.
            let resized = try? ComposerImageFit.resizedIfTooLarge(url, name: sanitizedName, mimeType: mimeType)
            if let resized { (sanitizedName, mimeType) = (resized.name, resized.mimeType) }
            let byteCount: Int64
            if let resized {
                byteCount = Int64(resized.data.count)
            } else if let size = values.fileSize {
                byteCount = Int64(max(0, size))
            } else if let attrs = try? fileManager.attributesOfItem(atPath: url.path),
                      let num = attrs[.size] as? NSNumber {
                byteCount = max(0, num.int64Value)
            } else {
                byteCount = 0
            }

            let isImage = isImageAttachment(fileName: sanitizedName, mimeType: mimeType)
            if isImage {
                guard byteCount <= maxImageAttachmentBytes else {
                    lastError = imageSizeLimitErrorMessage(fileName: sanitizedName, isKorean: isKorean)
                    continue
                }
                let (nextTotal, overflow) = runningImageBytes.addingReportingOverflow(byteCount)
                guard !overflow, nextTotal <= maxTotalImageAttachmentBytes else {
                    lastError = totalImageLimitErrorMessage(isKorean: isKorean)
                    continue
                }
            } else {
                guard byteCount <= maxFileAttachmentBytes else {
                    lastError = fileSizeLimitErrorMessage(fileName: sanitizedName, isKorean: isKorean)
                    continue
                }
            }

            let stagedURL = targetDir.appendingPathComponent("\(UUID().uuidString.prefix(8))-\(sanitizedName)")
            do {
                if let resized { try resized.data.write(to: stagedURL, options: .atomic) } else { try fileManager.copyItem(at: url, to: stagedURL) }
                let finalByteCount: Int64
                if byteCount > 0 {
                    finalByteCount = byteCount
                } else if let attrs = try? fileManager.attributesOfItem(atPath: stagedURL.path),
                          let num = attrs[.size] as? NSNumber {
                    finalByteCount = max(0, num.int64Value)
                } else {
                    finalByteCount = 0
                }
                if isImage {
                    let (nextTotal, overflow) = runningImageBytes.addingReportingOverflow(finalByteCount)
                    if finalByteCount > maxImageAttachmentBytes || overflow || nextTotal > maxTotalImageAttachmentBytes {
                        try? fileManager.removeItem(at: stagedURL)
                        lastError = finalByteCount > maxImageAttachmentBytes
                            ? imageSizeLimitErrorMessage(fileName: sanitizedName, isKorean: isKorean)
                            : totalImageLimitErrorMessage(isKorean: isKorean)
                        continue
                    }
                    runningImageBytes = nextTotal
                } else if finalByteCount > maxFileAttachmentBytes {
                    try? fileManager.removeItem(at: stagedURL)
                    lastError = fileSizeLimitErrorMessage(fileName: sanitizedName, isKorean: isKorean)
                    continue
                }
                let itemID = "att-\(stagedURL.lastPathComponent)"
                let item = ComposerAttachmentItem(
                    id: itemID,
                    fileName: sanitizedName,
                    mimeType: mimeType,
                    sizeLabel: StorageCacheBreakdown.formatBytes(finalByteCount),
                    localURI: stagedURL.absoluteString
                )
                stagedItems.append(item)
                ownedURLs[itemID] = stagedURL
            } catch {
                lastError = GoatL10n.sourceText("Could not copy '\(sanitizedName)' into staging: \(error.localizedDescription)")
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
        enqueueBackgroundUnlink(takeOwnedStagedFiles(for: attachments))
    }

    /// Names the app-owned copies of these attachments and stops tracking them.
    func takeOwnedStagedFiles(for attachments: [ComposerAttachmentItem]) -> [URL] {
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
        return urlsToDelete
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
            // The app's own server can have moved to another port while the app was suspended.
            guard let url = LiveLoopbackAssetServer.shared.currentURL(for: entry.url, now: now) else {
                entriesByKey.removeValue(forKey: key)
                return nil
            }
            entriesByKey[key] = Entry(url: url, expiresAt: entry.expiresAt)
            lruKeys.append(key)
            return GoatMcpAppAssetURL(url: url, expiresAt: entry.expiresAt)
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
