import CryptoKit
import Foundation

/// Live inline Markdown & workspace media loader (`workspace_asset_url` + Pen HTTP binary download)
/// matching RN `createGoat2AssetUrl` (`packages/client-runtime/src/goat2/mediaMethods.ts:320-368`)
/// and `crates/goat2-host-ws/src/files/ws.rs:264-315`.
extension LiveGoatCoreClient {
    private static let workspaceMediaCacheDirectoryName = "goat-workspace-media"
    private static let workspaceMediaCacheMaxFiles = 64
    private static let workspaceMediaCacheMaxTotalBytes: UInt64 = 100 * 1024 * 1024

    public var canLoadWorkspaceMedia: Bool { true }

    public func loadWorkspaceMedia(threadID: String, path: String) async throws -> URL {
        try Task.checkCancellation()
        let trimmedPath = path.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedPath.isEmpty,
              !trimmedPath.unicodeScalars.contains(where: { $0.value == 0 || CharacterSet.controlCharacters.contains($0) }) else {
            throw GoatCoreError.rpcFailure(message: "Invalid workspace media path.")
        }

        let target = try resolveSentMediaTarget(scopedOrRawThreadID: threadID)
        let env = target.transportEnvironmentID
        let rawThreadID = target.rawThreadID
        let (machine, socket) = try lock.withLock { () throws -> (PersistedPairedMachineRecord, String) in
            guard let machine = pairedMachines[env], let socket = socketIDByEnv[env], !revokedEnvIDs.contains(env) else {
                throw GoatCoreError.environmentOffline(environmentID: env)
            }
            return (machine, socket)
        }
        guard canReadWorkspaceMedia(environmentID: env) else {
            throw GoatCoreError.rpcFailure(message: "Workspace media access is not permitted.")
        }

        let resolvedRoot = resolveThreadWorkspaceRoot(
            transportEnvironmentID: env,
            threadEnvironmentID: target.threadEnvironmentID,
            rawThreadID: rawThreadID
        )
        let (cwd, relativePath) = try Self.resolveWorkspaceMediaRequest(
            path: trimmedPath,
            workspaceRoot: resolvedRoot
        )
        var params: [String: Any] = [
            "cwd": cwd,
            "relativePath": relativePath,
        ]
        if !rawThreadID.isEmpty {
            params["threadId"] = rawThreadID
        }
        if let remoteMachine = target.remoteMachineWire {
            params["machine"] = remoteMachine
        }

        let raw = try await performCanonicalRPC(
            environmentID: env,
            method: "workspace_asset_url",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
            clientRequestID: UUID().uuidString
        )
        try Task.checkCancellation()
        guard let raw,
              let root = LiveGoatCoreClientProjections.parseJSONObject(raw),
              let asset = root["assetUrl"] as? [String: Any],
              let assetPath = asset["relativeUrl"] as? String,
              Self.isSentAttachmentAssetPath(assetPath) else {
            throw GoatCoreError.rpcFailure(message: "Host returned an invalid workspace media target.")
        }

        let data = try await fetchPinnedPenHttpBytes(
            environmentID: env,
            machine: machine,
            socket: socket,
            requestIDPrefix: "pen-ws-media-",
            path: assetPath,
            errorLabel: "workspace media",
            canAccess: { canReadWorkspaceMedia(environmentID: env) }
        )

        return try Self.writeCachedWorkspaceMedia(
            data: data,
            cacheKey: "\(env)\u{0000}\(target.threadEnvironmentID)\u{0000}\(rawThreadID)\u{0000}\(trimmedPath)",
            originalPath: trimmedPath,
            assetPath: assetPath
        )
    }

    private func canReadWorkspaceMedia(environmentID: String) -> Bool {
        let snap = frames.botSettings.snapshot(for: environmentID)
        guard snap.phoneHelloReceived else { return false }
        guard let scopes = snap.scopes else { return true }
        return scopes.contains("filesystem:read")
    }

    private func resolveThreadWorkspaceRoot(
        transportEnvironmentID: String,
        threadEnvironmentID: String,
        rawThreadID: String
    ) -> String? {
        let envIDs = [threadEnvironmentID, transportEnvironmentID]
        func resolveRoot(workspaceRoot: String?, projectID: String?) -> String? {
            if let root = Self.nonEmptyTrimmedMedia(workspaceRoot) { return root }
            if let projectID = Self.nonEmptyTrimmedMedia(projectID) {
                return projectWorkspaceRoot(projectID: projectID, environmentIDs: envIDs)
            }
            return nil
        }

        if threadEnvironmentID == transportEnvironmentID,
           let meta = frames.threadCardMetadata(environmentID: transportEnvironmentID, rawThreadID: rawThreadID),
           let root = resolveRoot(workspaceRoot: meta.workspaceRoot, projectID: meta.projectID) {
            return root
        }

        let scoped = HostScopedThreadID.format(environmentID: threadEnvironmentID, threadID: rawThreadID)
        let summary = frames.liveThreads(environmentID: transportEnvironmentID).first(where: { $0.id == scoped })
        if summary != nil,
           let meta = frames.liveCardMetadataByRawID(environmentID: transportEnvironmentID)[rawThreadID],
           let root = resolveRoot(workspaceRoot: meta.workspaceRoot, projectID: meta.projectID) {
            return root
        }
        return resolveRoot(workspaceRoot: summary?.projectWorkspaceRoot, projectID: summary?.projectID)
    }

    private func projectWorkspaceRoot(projectID: String, environmentIDs: [String]) -> String? {
        for envID in environmentIDs {
            if let project = frames.catalog.liveProjects(environmentID: envID).first(where: { $0.id == projectID }) {
                let root = project.workspaceRoot.trimmingCharacters(in: .whitespacesAndNewlines)
                if !root.isEmpty { return root }
            }
        }
        return nil
    }

    static func resolveWorkspaceMediaRequest(
        path: String,
        workspaceRoot: String?
    ) throws -> (cwd: String, relativePath: String) {
        let normalizedRoot: String? = workspaceRoot.flatMap { raw in
            let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !trimmed.isEmpty else { return nil }
            if trimmed == "/" { return "/" }
            return trimmed.hasSuffix("/") ? String(trimmed.dropLast()) : trimmed
        }

        if let root = normalizedRoot {
            let prefix = root == "/" ? "/" : root + "/"
            if path.hasPrefix(prefix) {
                let rel = String(path.dropFirst(prefix.count))
                if !rel.isEmpty {
                    return (cwd: root, relativePath: rel)
                }
            }
            return (cwd: root, relativePath: path)
        }

        if path.hasPrefix("/") {
            let parent = (path as NSString).deletingLastPathComponent
            return (cwd: parent.isEmpty ? "/" : parent, relativePath: path)
        }
        if path.hasPrefix("~/") {
            return (cwd: "~", relativePath: path)
        }
        // Fail closed for relative paths when the thread's workspace root is unknown (matches RN mediaMethods.ts:320-325).
        throw GoatCoreError.rpcFailure(message: "Workspace context is unavailable for '\(path)'.")
    }

    static func writeCachedWorkspaceMedia(
        data: Data,
        cacheKey: String,
        originalPath: String,
        assetPath: String
    ) throws -> URL {
        let dir = FileManager.default.temporaryDirectory
            .appendingPathComponent(workspaceMediaCacheDirectoryName, isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)

        let digest = SHA256.hash(data: Data(cacheKey.utf8))
            .map { String(format: "%02x", $0) }
            .joined()
        let ext = sanitizedMediaExtension(primary: originalPath, fallback: assetPath)
        let fileURL = dir.appendingPathComponent("\(digest).\(ext)")
        try data.write(to: fileURL, options: .atomic)
        pruneWorkspaceMediaCache(in: dir, keeping: fileURL.lastPathComponent)
        return fileURL
    }

    private static func pruneWorkspaceMediaCache(in directory: URL, keeping keptFileName: String) {
        let fm = FileManager.default
        guard let urls = try? fm.contentsOfDirectory(
            at: directory,
            includingPropertiesForKeys: [.contentModificationDateKey, .fileSizeKey, .isRegularFileKey],
            options: [.skipsHiddenFiles]
        ) else {
            return
        }
        struct Entry {
            let url: URL
            let modifiedAt: Date
            let size: UInt64
        }
        var entries: [Entry] = []
        var totalBytes: UInt64 = 0
        for url in urls {
            guard let values = try? url.resourceValues(forKeys: [.contentModificationDateKey, .fileSizeKey, .isRegularFileKey]),
                  values.isRegularFile == true else {
                continue
            }
            let size = UInt64(max(0, values.fileSize ?? 0))
            totalBytes += size
            entries.append(Entry(url: url, modifiedAt: values.contentModificationDate ?? .distantPast, size: size))
        }
        guard entries.count > workspaceMediaCacheMaxFiles || totalBytes > workspaceMediaCacheMaxTotalBytes else {
            return
        }
        let sortedOldestFirst = entries.sorted { $0.modifiedAt < $1.modifiedAt }
        var remainingCount = entries.count
        var remainingBytes = totalBytes
        for entry in sortedOldestFirst {
            guard remainingCount > workspaceMediaCacheMaxFiles || remainingBytes > workspaceMediaCacheMaxTotalBytes else {
                break
            }
            if entry.url.lastPathComponent == keptFileName { continue }
            try? fm.removeItem(at: entry.url)
            remainingCount -= 1
            remainingBytes = remainingBytes >= entry.size ? (remainingBytes - entry.size) : 0
        }
    }

    private static func sanitizedMediaExtension(primary: String, fallback: String) -> String {
        for candidate in [primary, fallback] {
            let stripped = candidate
                .split(whereSeparator: { $0 == "?" || $0 == "#" })
                .first
                .map(String.init) ?? candidate
            let rawExt = URL(fileURLWithPath: stripped).pathExtension.lowercased()
            if (1...8).contains(rawExt.count),
               rawExt.unicodeScalars.allSatisfy({ CharacterSet.alphanumerics.contains($0) }) {
                return rawExt
            }
        }
        return "bin"
    }
}
