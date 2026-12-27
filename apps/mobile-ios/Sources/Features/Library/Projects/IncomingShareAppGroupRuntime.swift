import Foundation

public extension Notification.Name {
    /// Posted when `goat2*://share-handoff` is opened so `GoatAppRootView` refreshes its
    /// `IncomingShareInboxViewModel` from the App Group handoff inbox.
    static let goatIncomingShareHandoffDidReceive = Notification.Name("si.goat.native.incomingShareHandoffDidReceive")
}

/// Process-wide cold-start buffer for incoming `share-handoff?id=<id>` deep links so handoffs
/// opened before `GoatAppRootView` mounts are consumed cleanly once the root view appears.
public final class PendingIncomingShareHandoffStore: @unchecked Sendable {
    public static let shared = PendingIncomingShareHandoffStore()

    private let lock = NSLock()
    private var hasPendingHandoff = false
    private var pendingHandoffID: String?

    public init() {}

    public func record(handoffID: String?) {
        let validated = IncomingShareDraftRouter.validateShareHandoffID(handoffID)
        lock.withLock {
            hasPendingHandoff = true
            if let validated {
                pendingHandoffID = validated
            }
        }
        var userInfo: [AnyHashable: Any] = [:]
        if let validated {
            userInfo["handoffID"] = validated
        }
        NotificationCenter.default.post(
            name: .goatIncomingShareHandoffDidReceive,
            object: nil,
            userInfo: userInfo
        )
    }

    /// Consumes and returns `(hasPending, handoffID)`.
    public func takePending() -> (hasPending: Bool, handoffID: String?) {
        lock.withLock {
            defer {
                hasPendingHandoff = false
                pendingHandoffID = nil
            }
            return (hasPendingHandoff, pendingHandoffID)
        }
    }

    public func reset() {
        lock.withLock {
            hasPendingHandoff = false
            pendingHandoffID = nil
        }
    }
}

/// Validates `share-handoff` identifiers and maps persisted `IncomingShareDraft` records into
/// `GoatThreadDraft` routes matching RN `Stack.tsx:549-562` and `NewTaskDestinations.model(for:)`.
public enum IncomingShareDraftRouter {
    public static func validateShareHandoffID(_ raw: String?) -> String? {
        guard let raw else { return nil }
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty,
              trimmed.utf8.count <= 128,
              trimmed.allSatisfy({ $0.isASCII && ($0.isLetter || $0.isNumber || $0 == "-" || $0 == "_") })
        else {
            return nil
        }
        return trimmed
    }

    /// Resolves dynamic Share Extension App Group ID & URL scheme using the same rules as
    /// `GoatShareViewController` so host/extension expectations stay verified in unit tests.
    public static func resolveExtensionIdentity(
        infoDictionary: [String: Any]?,
        bundleIdentifier: String?
    ) -> (bundleIdentifier: String, appGroupID: String, urlScheme: String) {
        func clean(_ raw: Any?) -> String? {
            guard let str = raw as? String else { return nil }
            let trimmed = str.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !trimmed.isEmpty, !trimmed.contains("$(") else { return nil }
            return trimmed
        }
        let extBundleID = clean(bundleIdentifier)
            ?? clean(infoDictionary?["CFBundleIdentifier"])
            ?? "si.goat.goat2.native.share"
        let lowered = extBundleID.lowercased()
        let hostBundleID: String = {
            for suffix in [".share", ".sharing", ".shareextension", ".widgets", ".widget", ".watchkitapp"]
            where lowered.hasSuffix(suffix) {
                let prefix = String(extBundleID.dropLast(suffix.count))
                if !prefix.isEmpty { return prefix }
            }
            return extBundleID
        }()
        let appGroupID: String = {
            if let configured = clean(infoDictionary?["GOATAppGroupIdentifier"]),
               hostBundleID.lowercased() == "si.goat.goat2.native" || configured != "group.si.goat.goat2.native"
            {
                return configured
            }
            return "group.\(hostBundleID)"
        }()
        let fallbackScheme: String = switch hostBundleID.lowercased() {
        case "si.goat.goat2.mobile": "goat2"
        case "si.goat.goat2.mobile.dev": "goat2-dev"
        case "si.goat.goat2.native.dev": "goat2-native-dev"
        default: "goat2-native"
        }
        let urlScheme: String = {
            if let configured = (clean(infoDictionary?["GOATURLScheme"])
                ?? clean(infoDictionary?["GOATAppURLScheme"]))?.lowercased(),
               hostBundleID.lowercased() == "si.goat.goat2.native" || configured != "goat2-native"
            {
                return configured
            }
            return fallbackScheme
        }()
        return (extBundleID, appGroupID, urlScheme)
    }

    /// Routes carry only strings, so shared files wait in `handoff` until the New Task draft has copied them.
    public static func makeThreadDraft(
        from draft: IncomingShareDraft,
        handoff: IncomingShareAttachmentHandoff = .shared
    ) -> GoatThreadDraft {
        var extras: [String: String] = ["incomingShareId": draft.id]
        let trimmedText = draft.text.trimmingCharacters(in: .whitespacesAndNewlines)
        if !trimmedText.isEmpty {
            extras["prompt"] = trimmedText
        }
        if !draft.attachments.isEmpty { extras["incomingShareAttachmentCount"] = String(draft.attachments.count) }
        // The draft also says what was left out of the share.
        if !draft.attachments.isEmpty || !draft.warnings.isEmpty { handoff.keep(draft) }
        return GoatThreadDraft(
            requestId: draft.id,
            environmentId: draft.destination?.environmentId,
            projectId: draft.destination?.projectId,
            defaultMachine: true,
            extras: extras
        )
    }

    @MainActor
    public static func isDraftThreadOpen(in navigator: GoatNavigator) -> Bool {
        let topRoute: GoatRoute? = {
            if let topLayer = navigator.presentations.last {
                return topLayer.path.last ?? topLayer.root
            }
            return navigator.path.last
        }()
        if case .thread(.draft) = topRoute {
            return true
        }
        return false
    }

    @MainActor
    public static func makeDefaultInboxViewModel(
        client: any GoatCoreClientProtocol,
        identity: GoatAppIdentity
    ) -> IncomingShareInboxViewModel {
        if client is PreviewGoatCoreClient {
            return IncomingShareInboxViewModel(
                store: PreviewIncomingShareStore(drafts: []),
                nativeSource: PreviewIncomingShareNativeSource(payloads: []),
                fileReader: PreviewIncomingShareFileReader()
            )
        }
        return IncomingShareInboxViewModel(
            store: FileIncomingShareStore.liveDefault(bundleIdentifier: identity.bundleIdentifier),
            nativeSource: AppGroupIncomingShareNativeSource(appGroupIdentifier: identity.appGroupIdentifier),
            fileReader: LocalIncomingShareFileReader.liveDefault(identity: identity)
        )
    }
}

/// Holds a share between the inbox, which drops it when its draft opens, and the draft that copies its files. It is
/// written to disk first, so stopping the app in between loses nothing.
public final class IncomingShareAttachmentHandoff: @unchecked Sendable {
    /// Under XCTest nothing is written, so one test's share never reaches another test's drafts.
    public static let shared = IncomingShareAttachmentHandoff(
        directory: NSClassFromString("XCTestCase") != nil ? nil : ownedRoot.appendingPathComponent("handoff", isDirectory: true)
    )
    static var ownedRoot: URL {
        (FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first ?? FileManager.default.temporaryDirectory)
            .appendingPathComponent("goat-incoming-share", isDirectory: true)
    }

    private let directory: URL?
    private let lock = NSLock()
    private var memory: [String: IncomingShareDraft] = [:]
    /// Shared images are megabytes of base64, so files are read and written here, in order, off the main actor.
    private let disk = DispatchQueue(label: "goat.share-handoff", qos: .userInitiated)

    public init(directory: URL?) { self.directory = directory }

    private func fileURL(_ id: String) -> URL? {
        IncomingShareDraftRouter.validateShareHandoffID(id).flatMap { directory?.appendingPathComponent("\($0).json") }
    }

    public func keep(_ share: IncomingShareDraft) {
        lock.withLock { memory[share.id] = share }
        guard let directory, let url = fileURL(share.id) else { return }
        disk.async {
            do {
                var folder = directory
                try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
                var values = URLResourceValues()
                values.isExcludedFromBackup = true
                try folder.setResourceValues(values)
                try JSONEncoder().encode(share).write(to: url, options: .atomic)
            } catch {
                // Still held in memory for the draft that is about to open.
                NSLog("Could not write the share handoff file")
            }
        }
    }

    /// Returns once every earlier write and removal is on disk. The inbox waits here before it drops a share.
    public func settle() async {
        await withCheckedContinuation { done in disk.async { done.resume() } }
    }

    /// A share kept by this run of the app.
    func held(_ id: String) -> IncomingShareDraft? { lock.withLock { memory[id] } }

    /// Every unfinished share, also those an earlier run left on disk.
    func unfinished() async -> [IncomingShareDraft] {
        let saved: [IncomingShareDraft] = await withCheckedContinuation { done in
            disk.async { [self] in
                done.resume(returning: storedIDsOnDisk().compactMap { id in
                    guard let url = fileURL(id), let data = try? Data(contentsOf: url) else { return nil }
                    return try? JSONDecoder().decode(IncomingShareDraft.self, from: data)
                })
            }
        }
        let held = lock.withLock { memory }
        return (saved.filter { held[$0.id] == nil } + held.values).sorted { $0.id < $1.id }
    }

    private func storedIDsOnDisk() -> [String] {
        guard let directory, let names = try? FileManager.default.contentsOfDirectory(atPath: directory.path) else { return [] }
        return names.filter { $0.hasSuffix(".json") }.map { String($0.dropLast(5)) }.sorted()
    }

    func storedIDs() -> [String] { disk.sync { storedIDsOnDisk() } }

    public func finish(_ id: String) {
        lock.withLock { _ = memory.removeValue(forKey: id) }
        guard let url = fileURL(id) else { return }
        disk.async { try? FileManager.default.removeItem(at: url) }
    }

    struct Staged: Sendable {
        var items: [ComposerAttachmentItem] = []
        var unreadable: [String] = []
        /// Written here for images, which a share keeps as bytes.
        var folder: URL?
    }

    /// Turns shared attachments into composer attachments off the main actor.
    static func stage(_ attachments: [IncomingShareAttachment]) async -> Staged {
        await Task.detached(priority: .userInitiated) {
            var staged = Staged()
            let folder = FileManager.default.temporaryDirectory
                .appendingPathComponent("goat-share-draft", isDirectory: true)
                .appendingPathComponent(UUID().uuidString, isDirectory: true)
            for (index, attachment) in attachments.enumerated() {
                guard let url = localFile(attachment, index: index, folder: folder, staged: &staged) else {
                    staged.unreadable.append(attachment.name)
                    continue
                }
                staged.items.append(ComposerAttachmentItem(
                    id: attachment.id,
                    fileName: attachment.name,
                    mimeType: DraftAttachmentMediaMIME.resolvedMimeType(rawMimeType: attachment.mimeType, fileName: attachment.name),
                    sizeLabel: StorageCacheBreakdown.formatBytes(Int64(attachment.sizeBytes)),
                    localURI: url.absoluteString
                ))
            }
            return staged
        }.value
    }

    private static func localFile(_ attachment: IncomingShareAttachment, index: Int, folder: URL, staged: inout Staged) -> URL? {
        if let raw = attachment.dataURL {
            guard let comma = raw.firstIndex(of: ","), raw[..<comma].hasSuffix(";base64"),
                  let data = Data(base64Encoded: String(raw[raw.index(after: comma)...])), !data.isEmpty else { return nil }
            let leaf = (attachment.name as NSString).lastPathComponent.replacingOccurrences(of: "/", with: "_")
            let url = folder.appendingPathComponent("\(index)-\(leaf)")
            do {
                try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
                try data.write(to: url, options: .atomic)
            } catch { return nil }
            staged.folder = folder
            return url
        }
        guard let raw = attachment.fileURI, let url = raw.hasPrefix("/") ? URL(fileURLWithPath: raw) : URL(string: raw), url.isFileURL,
              FileManager.default.isReadableFile(atPath: url.path) else { return nil }
        return url
    }

    /// Deletes what the share left behind once the draft has its own copies: staged images and app-owned share files.
    static func release(_ staged: Staged) async {
        await Task.detached(priority: .utility) {
            if let folder = staged.folder { try? FileManager.default.removeItem(at: folder) }
            let owned = ownedRoot.resolvingSymlinksInPath().standardizedFileURL.path + "/"
            for url in staged.items.compactMap({ URL(string: $0.localURI) })
            where url.resolvingSymlinksInPath().standardizedFileURL.path.hasPrefix(owned) {
                try? FileManager.default.removeItem(at: url)
            }
        }.value
    }
}

/// Atomic JSON persistence for `IncomingShareDraft` records inside Application Support.
public actor FileIncomingShareStore: IncomingShareStore {
    private let directoryURL: URL
    private let fileName: String

    public init(directoryURL: URL, fileName: String = "drafts.json") {
        self.directoryURL = directoryURL
        self.fileName = fileName
    }

    public static func liveDefault(bundleIdentifier: String) -> FileIncomingShareStore {
        let base = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first
            ?? FileManager.default.temporaryDirectory
        let safeBundle = bundleIdentifier
            .replacingOccurrences(of: "/", with: "_")
            .replacingOccurrences(of: "..", with: "_")
        let dir = base
            .appendingPathComponent("goat-incoming-share", isDirectory: true)
            .appendingPathComponent(safeBundle.isEmpty ? "default" : safeBundle, isDirectory: true)
        return FileIncomingShareStore(directoryURL: dir)
    }

    private var storeFileURL: URL {
        directoryURL.appendingPathComponent(fileName)
    }

    public func load() async throws -> [IncomingShareDraft] {
        let url = storeFileURL
        guard FileManager.default.fileExists(atPath: url.path) else { return [] }
        let data = try Data(contentsOf: url)
        guard !data.isEmpty else { return [] }
        return try JSONDecoder().decode([IncomingShareDraft].self, from: data)
    }

    public func write(_ draft: IncomingShareDraft) async throws {
        var existing = (try? await load()) ?? []
        existing.removeAll { $0.id == draft.id }
        existing.append(draft)
        try persist(existing)
    }

    public func remove(id: String) async throws {
        await IncomingShareAttachmentHandoff.shared.settle()
        var existing = (try? await load()) ?? []
        let beforeCount = existing.count
        existing.removeAll { $0.id == id }
        guard existing.count != beforeCount else { return }
        try persist(existing)
    }

    private func persist(_ drafts: [IncomingShareDraft]) throws {
        let fm = FileManager.default
        if !fm.fileExists(atPath: directoryURL.path) {
            try fm.createDirectory(at: directoryURL, withIntermediateDirectories: true)
            var values = URLResourceValues()
            values.isExcludedFromBackup = true
            var mutableDir = directoryURL
            try? mutableDir.setResourceValues(values)
        }
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
        let data = try encoder.encode(drafts)
        try data.write(to: storeFileURL, options: [.atomic])
    }
}

/// Reads staged `ShareExtensionHandoffPayload` manifests written by `GoatShareViewController`
/// into `<AppGroupContainer>/ShareHandoffInbox` and acknowledges only consumed manifest JSON files
/// on `clear()` (never deleting staged attachment files that a written draft still references).
public actor AppGroupIncomingShareNativeSource: IncomingShareNativeSource, IncomingShareOmissionReporting {
    private let inboxDirectoryProvider: @Sendable () -> URL?
    private var lastReadManifestURLs: [URL] = []
    private var lastOmitted: ShareExtensionOmittedFiles?
    private var preferredHandoffID: String?

    public init(appGroupIdentifier: String) {
        let trimmedGroup = appGroupIdentifier.trimmingCharacters(in: .whitespacesAndNewlines)
        self.inboxDirectoryProvider = {
            guard !trimmedGroup.isEmpty,
                  let container = FileManager.default.containerURL(forSecurityApplicationGroupIdentifier: trimmedGroup)
            else {
                return nil
            }
            return container.appendingPathComponent(GoatNativeExtensionIdentity.shareInboxDirectoryName, isDirectory: true)
        }
    }

    public init(inboxDirectoryURL: URL) {
        self.inboxDirectoryProvider = { inboxDirectoryURL }
    }

    public func setPreferredHandoffID(_ handoffID: String?) {
        preferredHandoffID = IncomingShareDraftRouter.validateShareHandoffID(handoffID)
    }

    public func pendingPayloads() async throws -> [IncomingSharePayload] {
        lastOmitted = nil
        guard let inboxURL = inboxDirectoryProvider() else { return [] }
        let fm = FileManager.default
        guard fm.fileExists(atPath: inboxURL.path) else { return [] }
        let entries = try fm.contentsOfDirectory(
            at: inboxURL,
            includingPropertiesForKeys: [.isRegularFileKey, .isSymbolicLinkKey, .fileSizeKey],
            options: [.skipsHiddenFiles]
        )
        let manifestURLs = entries
            .filter { $0.pathExtension.lowercased() == "json" }
            .sorted { $0.lastPathComponent < $1.lastPathComponent }
        guard !manifestURLs.isEmpty else { return [] }

        let canonicalInbox = inboxURL.resolvingSymlinksInPath().standardizedFileURL.path
        let inboxPrefix = canonicalInbox.hasSuffix("/") ? canonicalInbox : canonicalInbox + "/"

        var decodedEnvelopes: [(url: URL, envelope: ShareExtensionHandoffPayload)] = []
        var invalidManifestURLs: [URL] = []
        for url in manifestURLs {
            guard let values = try? url.resourceValues(forKeys: [.isRegularFileKey, .isSymbolicLinkKey, .fileSizeKey]),
                  values.isRegularFile == true,
                  values.isSymbolicLink != true,
                  let size = values.fileSize,
                  size > 0,
                  size <= ShareExtensionHandoffPayload.maxBytes,
                  let data = try? Data(contentsOf: url),
                  let envelope = try? ShareExtensionHandoffPayload.decodeJSONData(data)
            else {
                invalidManifestURLs.append(url)
                continue
            }
            decodedEnvelopes.append((url, envelope))
        }
        // Clean up unreadable/corrupt manifest files so they cannot poison future launches.
        for bad in invalidManifestURLs {
            try? fm.removeItem(at: bad)
        }
        guard !decodedEnvelopes.isEmpty else { return [] }

        decodedEnvelopes.sort { lhs, rhs in
            if lhs.envelope.createdAtMs != rhs.envelope.createdAtMs {
                return lhs.envelope.createdAtMs > rhs.envelope.createdAtMs
            }
            return lhs.envelope.id < rhs.envelope.id
        }
        let requestedID = preferredHandoffID
        preferredHandoffID = nil
        let selected: (url: URL, envelope: ShareExtensionHandoffPayload)
        if let requestedID,
           let matched = decodedEnvelopes.first(where: { $0.envelope.id == requestedID })
        {
            selected = matched
        } else if let newest = decodedEnvelopes.first {
            selected = newest
        } else {
            return []
        }
        lastReadManifestURLs = [selected.url]
        lastOmitted = selected.envelope.omitted

        var payloads: [IncomingSharePayload] = []
        if let text = selected.envelope.text?.trimmingCharacters(in: .whitespacesAndNewlines), !text.isEmpty {
            payloads.append(IncomingSharePayload(shareType: .text, value: text))
        }
        if let urlString = selected.envelope.urlString?.trimmingCharacters(in: .whitespacesAndNewlines), !urlString.isEmpty {
            payloads.append(IncomingSharePayload(shareType: .url, value: urlString))
        }
        for att in selected.envelope.attachments {
            let fileURL = inboxURL.appendingPathComponent(att.relativeFileName)
            // Check symlink on the unresolved path BEFORE resolvingSymlinksInPath() (C-Gate R1 #11).
            guard let rawVals = try? fileURL.resourceValues(forKeys: [.isRegularFileKey, .isSymbolicLinkKey, .fileSizeKey]),
                  rawVals.isSymbolicLink != true,
                  rawVals.isRegularFile == true
            else {
                continue
            }
            let canonicalFile = fileURL.resolvingSymlinksInPath().standardizedFileURL
            guard canonicalFile.path.hasPrefix(inboxPrefix),
                  let vals = try? canonicalFile.resourceValues(forKeys: [.isRegularFileKey, .isSymbolicLinkKey, .fileSizeKey]),
                  vals.isRegularFile == true,
                  vals.isSymbolicLink != true
            else {
                continue
            }
            let mime = att.mimeType.lowercased()
            let kind: IncomingSharePayloadKind
            if mime.hasPrefix("image/") {
                kind = .image
            } else if mime.hasPrefix("audio/") {
                kind = .audio
            } else if mime.hasPrefix("video/") {
                kind = .video
            } else {
                kind = .file
            }
            let actualSize = vals.fileSize ?? Int(clamping: att.byteCount)
            payloads.append(
                IncomingSharePayload(
                    shareType: kind,
                    value: canonicalFile.absoluteString,
                    mimeType: mime,
                    originalName: att.relativeFileName,
                    sizeBytes: actualSize
                )
            )
        }
        return payloads
    }

    public func omittedFiles() async -> ShareExtensionOmittedFiles? { lastOmitted }

    public func clear() async {
        let fm = FileManager.default
        let urls = lastReadManifestURLs
        lastReadManifestURLs = []
        for url in urls {
            try? fm.removeItem(at: url)
        }
    }
}

/// Local `IncomingShareFileReader` copying shared files into app-owned Application Support storage
/// and strictly scoping `removeOwnedFile(_:)` to app-owned inbox / attachment directories.
public actor LocalIncomingShareFileReader: IncomingShareFileReader {
    private let ownedDirectories: [URL]
    private let attachmentsDirectoryURL: URL

    public init(ownedDirectories: [URL], attachmentsDirectoryURL: URL) {
        self.ownedDirectories = ownedDirectories
        self.attachmentsDirectoryURL = attachmentsDirectoryURL
    }

    public static func liveDefault(identity: GoatAppIdentity) -> LocalIncomingShareFileReader {
        let fm = FileManager.default
        let appSupport = fm.urls(for: .applicationSupportDirectory, in: .userDomainMask).first
            ?? fm.temporaryDirectory
        let safeBundle = identity.bundleIdentifier
            .replacingOccurrences(of: "/", with: "_")
            .replacingOccurrences(of: "..", with: "_")
        let attachmentsDir = appSupport
            .appendingPathComponent("goat-incoming-share", isDirectory: true)
            .appendingPathComponent(safeBundle.isEmpty ? "default" : safeBundle, isDirectory: true)
            .appendingPathComponent("attachments", isDirectory: true)
        var dirs = [attachmentsDir]
        if let groupContainer = fm.containerURL(forSecurityApplicationGroupIdentifier: identity.appGroupIdentifier) {
            dirs.append(
                groupContainer.appendingPathComponent(
                    GoatNativeExtensionIdentity.shareInboxDirectoryName,
                    isDirectory: true
                )
            )
        }
        return LocalIncomingShareFileReader(ownedDirectories: dirs, attachmentsDirectoryURL: attachmentsDir)
    }

    public func readBase64(_ uri: String) async throws -> String {
        let fileURL = try resolveRegularFileURL(uri)
        let values = try fileURL.resourceValues(forKeys: [.fileSizeKey])
        let size = values.fileSize ?? 0
        guard size > 0, size <= IncomingShareCopy.imageByteLimit else {
            throw IncomingShareError.unsupported(GoatL10n.sourceText("Image exceeds attachment size limit."))
        }
        let data = try Data(contentsOf: fileURL)
        return data.base64EncodedString()
    }

    public func readSize(_ uri: String) async -> Int? {
        guard let fileURL = try? resolveRegularFileURL(uri),
              let values = try? fileURL.resourceValues(forKeys: [.fileSizeKey]),
              let size = values.fileSize
        else {
            return nil
        }
        return size
    }

    public func persistFile(_ uri: String, name: String) async throws -> String? {
        let sourceURL = try resolveRegularFileURL(uri)
        let values = try sourceURL.resourceValues(forKeys: [.fileSizeKey])
        let size = values.fileSize ?? 0
        guard size > 0, size <= IncomingShareCopy.fileByteLimit else {
            throw IncomingShareError.unsupported(GoatL10n.sourceText("File exceeds attachment size limit."))
        }
        let fm = FileManager.default
        if !fm.fileExists(atPath: attachmentsDirectoryURL.path) {
            try fm.createDirectory(at: attachmentsDirectoryURL, withIntermediateDirectories: true)
            var dirVals = URLResourceValues()
            dirVals.isExcludedFromBackup = true
            var mutableDir = attachmentsDirectoryURL
            try? mutableDir.setResourceValues(dirVals)
        }
        let safeFileName = ShareExtensionHandoffPayload.makeSafeRelativeFileName(
            handoffID: UUID().uuidString.lowercased(),
            index: 0,
            rawName: name,
            fallback: "shared.bin"
        )
        let destURL = attachmentsDirectoryURL.appendingPathComponent(safeFileName)
        try fm.copyItem(at: sourceURL, to: destURL)
        return destURL.absoluteString
    }

    public func removeOwnedFile(_ uri: String) async {
        guard let url = Self.fileURL(from: uri) else { return }
        // Reject symlinks and verify BOTH unresolved and canonicalized paths reside inside ownedDirectories (C-Gate R1 #11).
        guard let rawVals = try? url.resourceValues(forKeys: [.isSymbolicLinkKey]),
              rawVals.isSymbolicLink != true
        else {
            return
        }
        let unresolvedPath = url.standardizedFileURL.path
        let canonicalPath = url.resolvingSymlinksInPath().standardizedFileURL.path
        let dirs = ownedDirectories
        let isWithinOwned: (String) -> Bool = { path in
            dirs.contains { dir in
                let rawDir = dir.standardizedFileURL.path
                let rawPrefix = rawDir.hasSuffix("/") ? rawDir : rawDir + "/"
                let canonDir = dir.resolvingSymlinksInPath().standardizedFileURL.path
                let canonPrefix = canonDir.hasSuffix("/") ? canonDir : canonDir + "/"
                return path.hasPrefix(rawPrefix) || path.hasPrefix(canonPrefix)
            }
        }
        guard isWithinOwned(unresolvedPath), isWithinOwned(canonicalPath) else { return }
        try? FileManager.default.removeItem(at: url)
    }

    private func resolveRegularFileURL(_ uri: String) throws -> URL {
        guard let url = Self.fileURL(from: uri) else {
            throw IncomingShareError.unavailable(GoatL10n.sourceText("Shared file path is invalid."))
        }
        let values = try url.resourceValues(forKeys: [.isRegularFileKey, .isSymbolicLinkKey])
        guard values.isRegularFile == true, values.isSymbolicLink != true else {
            throw IncomingShareError.unavailable(GoatL10n.sourceText("Shared file is unavailable."))
        }
        return url
    }

    private static func fileURL(from uri: String) -> URL? {
        let trimmed = uri.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }
        if let url = URL(string: trimmed), url.isFileURL {
            return url
        }
        if trimmed.hasPrefix("/") {
            return URL(fileURLWithPath: trimmed)
        }
        return nil
    }
}
