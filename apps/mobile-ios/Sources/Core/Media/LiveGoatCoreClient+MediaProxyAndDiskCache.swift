import Foundation

/// Range 206 proxy route lifecycle (`PAR-03`) and RS-4 `PenMediaDiskCache` streaming/download helpers
/// on `LiveGoatCoreClient`.
extension LiveGoatCoreClient {
    static func validatedLoopbackMediaProxyURL(_ url: URL) -> URL? {
        guard let components = URLComponents(url: url, resolvingAgainstBaseURL: false),
              components.scheme?.lowercased() == "http",
              components.host == "127.0.0.1",
              let port = components.port, port > 0,
              components.user == nil,
              components.password == nil,
              !components.path.isEmpty,
              components.path.hasPrefix("/") else {
            return nil
        }
        return url
    }

    func registerManagedMediaProxyRoute(
        using proxyBridge: any PenMediaProxyBridgeProtocol,
        environmentID: String,
        request: PenHttpRequest
    ) async throws -> URL {
        let envGen = PenMediaProxyRouteRegistry.shared.currentEnvironmentGeneration(
            client: self,
            environmentID: environmentID
        )
        let rawURL = try await proxyBridge.penHttpRegisterMediaProxyRoute(request: request)
        guard let validURL = Self.validatedLoopbackMediaProxyURL(rawURL) else {
            proxyBridge.penHttpUnregisterMediaProxyRoute(routeURL: rawURL)
            throw GoatCoreError.rpcFailure(message: "Rejected non-loopback Pen media proxy URL.")
        }
        let recorded = PenMediaProxyRouteRegistry.shared.record(
            client: self,
            bridge: proxyBridge,
            environmentID: environmentID,
            requestPath: request.path,
            url: validURL,
            expectedEnvGeneration: envGen
        )
        guard recorded else {
            proxyBridge.penHttpUnregisterMediaProxyRoute(routeURL: validURL)
            throw CancellationError()
        }
        return validURL
    }

    /// Unregisters a previously registered Range 206 loopback proxy route via Rust `PenHttpMedia`.
    public func unregisterMediaProxyRoute(_ routeURL: URL) {
        PenMediaProxyRouteRegistry.shared.unregister(
            client: self,
            routeURL: routeURL,
            bridge: bridge as? any PenMediaProxyBridgeProtocol
        )
    }

    /// Unregisters all Range 206 proxy routes and purges Rust `PenMediaDiskCache` entries for `environmentID`.
    public func unregisterMediaProxyRoutes(environmentID: String) {
        PenMediaProxyRouteRegistry.shared.unregisterEnvironment(
            client: self,
            environmentID: environmentID,
            bridge: bridge as? any PenMediaProxyBridgeProtocol
        )
        GoatImageCache.shared.purgeEnvironment(environmentID)
    }

    /// Unregisters all Range 206 proxy routes owned by this client.
    public func unregisterAllMediaProxyRoutes() {
        PenMediaProxyRouteRegistry.shared.unregisterAll(
            client: self,
            bridge: bridge as? any PenMediaProxyBridgeProtocol
        )
    }

    /// Fetches a Pen HTTP media resource into Rust `PenMediaDiskCache` using atomic `.part` publish
    /// (streaming directly to disk when `PenMediaProxyBridgeProtocol` is available).
    func fetchPenMediaIntoDiskCache(
        environmentID: String,
        request: PenHttpRequest,
        preferredKind: GoatMediaCacheKind?,
        maxBytes: UInt64,
        fallbackContentType: String,
        imageCache: GoatImageCache
    ) async throws -> GoatMediaDiskCacheEntry {
        if let hit = Self.lookupCachedDiskEntry(
            environmentID: environmentID,
            path: request.path,
            preferredKind: preferredKind,
            imageCache: imageCache
        ) {
            return hit
        }
        let initialKind = preferredKind ?? .image
        guard let reservation = try imageCache.prepareDiskPart(
            environmentID: environmentID,
            path: request.path,
            kind: initialKind
        ) else {
            throw GoatCoreError.rpcFailure(message: "Pen media disk cache unavailable.")
        }
        var activePartPaths = [reservation.partPath]
        do {
            let contentType = try await downloadPenHttpRequestToPart(
                environmentID: environmentID,
                request: request,
                partPath: reservation.partPath,
                maxBytes: maxBytes,
                fallbackContentType: fallbackContentType
            )
            let publishKind = preferredKind ?? Self.inferredMediaCacheKind(path: request.path, mimeType: contentType) ?? .image
            let publishPartPath = try Self.relocatePartIfKindChanged(
                from: reservation.partPath,
                initialKind: initialKind,
                publishKind: publishKind,
                environmentID: environmentID,
                path: request.path,
                imageCache: imageCache,
                activePartPaths: &activePartPaths
            )
            guard let published = try imageCache.publishDiskPart(
                environmentID: environmentID,
                path: request.path,
                kind: publishKind,
                partPath: publishPartPath,
                contentType: contentType
            ) else {
                throw GoatCoreError.rpcFailure(message: "Failed to publish Pen media disk cache entry.")
            }
            return published
        } catch {
            for partPath in activePartPaths { _ = imageCache.abortDiskPart(partPath: partPath) }
            throw error
        }
    }

    /// A download may end after its machine was removed. Its files are gone by then, so nothing new may be written.
    func requirePairedMachine(_ environmentID: String) throws {
        guard lock.withLock({ pairedMachines[environmentID] != nil }) else {
            throw GoatCoreError.environmentOffline(environmentID: environmentID)
        }
    }

    private func downloadPenHttpRequestToPart(
        environmentID: String,
        request: PenHttpRequest,
        partPath: String,
        maxBytes: UInt64,
        fallbackContentType: String
    ) async throws -> String {
        if let proxyBridge = bridge as? any PenMediaProxyBridgeProtocol {
            let sinkResp = try await proxyBridge.penHttpFetchToFile(
                request: request,
                sinkPath: partPath,
                maxBytes: maxBytes
            )
            guard (200..<300).contains(sinkResp.status) else {
                throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("Could not download media file (HTTP \(sinkResp.status))."))
            }
            try requirePairedMachine(environmentID)
            return Self.nonEmptyTrimmedMedia(sinkResp.contentType) ?? fallbackContentType
        }
        let binary = try await bridge.penHttpFetchData(request: request, maxBytes: maxBytes)
        guard (200..<300).contains(binary.status) else {
            throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("Could not download media file (HTTP \(binary.status))."))
        }
        try requirePairedMachine(environmentID)
        try binary.data.write(to: URL(fileURLWithPath: partPath))
        return Self.nonEmptyTrimmedMedia(binary.contentType) ?? fallbackContentType
    }

    public func resolveMediaFileURL(environmentId: String, path: String) async throws -> URL {
        try await resolveMediaFileURL(environmentId: environmentId, path: path, imageCache: .shared)
    }

    func resolveMediaFileURL(
        environmentId: String,
        path: String,
        imageCache: GoatImageCache
    ) async throws -> URL {
        let target = try resolveMediaStudioHttpTarget(environmentId: environmentId)
        let normalizedPath = path.hasPrefix("/") ? path : "/\(path)"
        let requestPath = Self.appendingMediaMachineQuery(normalizedPath, machineNodeID: target.remoteMachineNodeID)
        let req = try makePenHttpRequest(
            environmentID: target.transportEnvironmentID,
            method: "GET",
            path: requestPath,
            timeoutMs: 60_000
        )
        // RS-4: Serve thumbnails/raster images via Rust `PenMediaDiskCache` so repeated launches hit L2 disk cache.
        if Self.isThumbnailOrRasterImagePath(normalizedPath), imageCache.diskCache != nil {
            let entry = try await fetchPenMediaIntoDiskCache(
                environmentID: target.transportEnvironmentID,
                request: req,
                preferredKind: .image,
                maxBytes: GoatMediaDiskCacheConfig.defaultMaxImageBytes,
                fallbackContentType: "application/octet-stream",
                imageCache: imageCache
            )
            return URL(fileURLWithPath: entry.filePath)
        }
        // PAR-03: Register Range 206 loopback proxy route via Rust PenHttpMedia for AVPlayer streaming.
        if let proxyBridge = bridge as? any PenMediaProxyBridgeProtocol {
            return try await registerManagedMediaProxyRoute(
                using: proxyBridge,
                environmentID: target.transportEnvironmentID,
                request: req
            )
        }
        return try await downloadMediaFile(
            environmentId: environmentId,
            path: path,
            fileName: nil,
            mimeType: nil,
            imageCache: imageCache
        ).localFileURL
    }

    public func downloadMediaFile(
        environmentId: String,
        path: String,
        fileName: String?,
        mimeType: String?
    ) async throws -> MediaDownloadedFile {
        try await downloadMediaFile(
            environmentId: environmentId,
            path: path,
            fileName: fileName,
            mimeType: mimeType,
            imageCache: .shared
        )
    }

    func downloadMediaFile(
        environmentId: String,
        path: String,
        fileName: String?,
        mimeType: String?,
        imageCache: GoatImageCache
    ) async throws -> MediaDownloadedFile {
        let target = try resolveMediaStudioHttpTarget(environmentId: environmentId)
        let normalizedPath = path.hasPrefix("/") ? path : "/\(path)"
        let requestPath = Self.appendingMediaMachineQuery(normalizedPath, machineNodeID: target.remoteMachineNodeID)
        let req = try makePenHttpRequest(
            environmentID: target.transportEnvironmentID,
            method: "GET",
            path: requestPath,
            timeoutMs: 60_000
        )

        if let diskCache = imageCache.diskCache {
            let preferredKind = Self.inferredMediaCacheKind(path: normalizedPath, mimeType: mimeType)
            if let hit = Self.lookupCachedDiskEntry(
                environmentID: target.transportEnvironmentID,
                path: requestPath,
                preferredKind: preferredKind,
                imageCache: imageCache
            ) {
                let effectiveMime = Self.nonEmptyTrimmedMedia(mimeType) ?? Self.nonEmptyTrimmedMedia(hit.contentType)
                let resolvedName = Self.resolveDownloadedMediaFileName(
                    fileName: fileName, requestPath: normalizedPath, mimeType: effectiveMime
                )
                let exportURL = try Self.materializeShareExportURL(
                    fromCachedPath: hit.filePath, environmentID: target.transportEnvironmentID, fileName: resolvedName
                )
                return MediaDownloadedFile(localFileURL: exportURL, fileName: resolvedName, mimeType: effectiveMime)
            }

            let initialKind = preferredKind ?? .image
            if let reservation = try imageCache.prepareDiskPart(
                environmentID: target.transportEnvironmentID,
                path: requestPath,
                kind: initialKind
            ) {
                var activePartPaths = [reservation.partPath]
                do {
                    let downloadedContentType = try await downloadPenHttpRequestToPart(
                        environmentID: target.transportEnvironmentID,
                        request: req,
                        partPath: reservation.partPath,
                        maxBytes: 100 * 1024 * 1024,
                        fallbackContentType: Self.nonEmptyTrimmedMedia(mimeType) ?? "application/octet-stream"
                    )
                    let effectiveMime = Self.nonEmptyTrimmedMedia(mimeType) ?? Self.nonEmptyTrimmedMedia(downloadedContentType)
                    let resolvedName = Self.resolveDownloadedMediaFileName(
                        fileName: fileName, requestPath: normalizedPath, mimeType: effectiveMime
                    )
                    let publishKind = preferredKind ?? Self.inferredMediaCacheKind(path: normalizedPath, mimeType: effectiveMime) ?? .image
                    let fileSize = UInt64(
                        max(0, (try? FileManager.default.attributesOfItem(atPath: reservation.partPath)[.size] as? NSNumber)?.int64Value ?? 0)
                    )
                    let cacheCfg = diskCache.config()
                    let bucketMaxBytes = publishKind == .video ? cacheCfg.maxVideoBytes : cacheCfg.maxImageBytes

                    if fileSize > bucketMaxBytes {
                        let exportURL = try Self.moveToShareExport(
                            partPath: reservation.partPath, environmentID: target.transportEnvironmentID, fileName: resolvedName
                        )
                        return MediaDownloadedFile(localFileURL: exportURL, fileName: resolvedName, mimeType: effectiveMime)
                    }

                    let publishPartPath = try Self.relocatePartIfKindChanged(
                        from: reservation.partPath,
                        initialKind: initialKind,
                        publishKind: publishKind,
                        environmentID: target.transportEnvironmentID,
                        path: requestPath,
                        imageCache: imageCache,
                        activePartPaths: &activePartPaths
                    )
                    if let published = try? imageCache.publishDiskPart(
                        environmentID: target.transportEnvironmentID,
                        path: requestPath,
                        kind: publishKind,
                        partPath: publishPartPath,
                        contentType: downloadedContentType
                    ) {
                        let exportURL = try Self.materializeShareExportURL(
                            fromCachedPath: published.filePath, environmentID: target.transportEnvironmentID, fileName: resolvedName
                        )
                        return MediaDownloadedFile(localFileURL: exportURL, fileName: resolvedName, mimeType: effectiveMime)
                    }
                    if FileManager.default.fileExists(atPath: publishPartPath) {
                        let exportURL = try Self.moveToShareExport(
                            partPath: publishPartPath, environmentID: target.transportEnvironmentID, fileName: resolvedName
                        )
                        return MediaDownloadedFile(localFileURL: exportURL, fileName: resolvedName, mimeType: effectiveMime)
                    }
                    throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("Failed to persist downloaded media file."))
                } catch {
                    for partPath in activePartPaths { _ = imageCache.abortDiskPart(partPath: partPath) }
                    throw error
                }
            }
        }

        let resp = try await bridge.penHttpFetchData(request: req, maxBytes: 100 * 1024 * 1024)
        guard (200..<300).contains(resp.status) else {
            throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("Could not download media file (HTTP \(resp.status))."))
        }
        try requirePairedMachine(target.transportEnvironmentID)
        let effectiveMime = Self.nonEmptyTrimmedMedia(mimeType) ?? Self.nonEmptyTrimmedMedia(resp.contentType)
        let resolvedName = Self.resolveDownloadedMediaFileName(
            fileName: fileName, requestPath: normalizedPath, mimeType: effectiveMime
        )
        let dest = try Self.makeShareExportURL(environmentID: target.transportEnvironmentID, fileName: resolvedName)
        try resp.data.write(to: dest, options: .atomic)
        return MediaDownloadedFile(localFileURL: dest, fileName: resolvedName, mimeType: effectiveMime)
    }

    // MARK: - Shared Disk-Cache & Filename Helpers

    private static func lookupCachedDiskEntry(
        environmentID: String,
        path: String,
        preferredKind: GoatMediaCacheKind?,
        imageCache: GoatImageCache
    ) -> GoatMediaDiskCacheEntry? {
        for kind in preferredKind.map({ [$0] }) ?? [.video, .image] {
            if let hit = imageCache.lookupDiskEntry(environmentID: environmentID, path: path, kind: kind) {
                return hit
            }
        }
        return nil
    }

    private static func relocatePartIfKindChanged(
        from sourcePartPath: String,
        initialKind: GoatMediaCacheKind,
        publishKind: GoatMediaCacheKind,
        environmentID: String,
        path: String,
        imageCache: GoatImageCache,
        activePartPaths: inout [String]
    ) throws -> String {
        guard publishKind != initialKind,
              let matching = try imageCache.prepareDiskPart(environmentID: environmentID, path: path, kind: publishKind) else {
            return sourcePartPath
        }
        activePartPaths.append(matching.partPath)
        try FileManager.default.moveItem(
            at: URL(fileURLWithPath: sourcePartPath),
            to: URL(fileURLWithPath: matching.partPath)
        )
        return matching.partPath
    }

    private static func isThumbnailOrRasterImagePath(_ normalizedPath: String) -> Bool {
        if let comps = URLComponents(string: normalizedPath),
           comps.queryItems?.contains(where: { $0.name == "thumb" && $0.value != "0" }) == true {
            return true
        }
        let ext = ((URLComponents(string: normalizedPath)?.path ?? normalizedPath) as NSString).pathExtension.lowercased()
        return ["avif", "bmp", "gif", "heic", "heif", "ico", "jpeg", "jpg", "png", "tif", "tiff", "webp"].contains(ext)
    }

    private static func inferredMediaCacheKind(path: String, mimeType: String?) -> GoatMediaCacheKind? {
        if let mime = nonEmptyTrimmedMedia(mimeType)?.lowercased() {
            if mime.hasPrefix("video/") || mime.hasPrefix("audio/") { return .video }
            if mime.hasPrefix("image/") { return .image }
        }
        let ext = ((URLComponents(string: path)?.path ?? path) as NSString).pathExtension.lowercased()
        if ["avi", "m4v", "mkv", "mov", "mp4", "ogv", "webm", "mp3", "wav", "ogg", "oga", "flac", "aac", "m4a", "opus", "aiff", "weba"].contains(ext) {
            return .video
        }
        return isThumbnailOrRasterImagePath(path) ? .image : nil
    }

    private static func makeShareExportURL(environmentID: String, fileName: String) throws -> URL {
        try GoatClientCacheStorage.live.makeTransientFileURL(
            in: .mediaShare, environmentID: environmentID, fileName: "\(UUID().uuidString)-\(fileName)"
        )
    }

    private static func moveToShareExport(partPath: String, environmentID: String, fileName: String) throws -> URL {
        let dest = try makeShareExportURL(environmentID: environmentID, fileName: fileName)
        try FileManager.default.moveItem(at: URL(fileURLWithPath: partPath), to: dest)
        return dest
    }

    private static func materializeShareExportURL(
        fromCachedPath cachedPath: String, environmentID: String, fileName: String
    ) throws -> URL {
        let dest = try makeShareExportURL(environmentID: environmentID, fileName: fileName)
        try FileManager.default.copyItem(at: URL(fileURLWithPath: cachedPath), to: dest)
        GoatCacheFiles.touch(dest)
        return dest
    }

    static func resolveDownloadedMediaFileName(
        fileName: String?,
        requestPath: String,
        mimeType: String?
    ) -> String {
        let canonicalExt = canonicalMediaExtension(forMimeType: mimeType)
        let cleanedExplicit: String? = nonEmptyTrimmedMedia(fileName).flatMap {
            let leaf = URL(fileURLWithPath: $0).lastPathComponent
            return (!leaf.isEmpty && leaf != "." && leaf != "..") ? leaf : nil
        }
        let pathLeaf = URL(fileURLWithPath: URLComponents(string: requestPath)?.path ?? requestPath).lastPathComponent
        let (baseName, synthesized): (String, Bool)
        if let cleanedExplicit {
            (baseName, synthesized) = (cleanedExplicit, false)
        } else if !pathLeaf.isEmpty, pathLeaf != "/", pathLeaf != ".", pathLeaf != ".." {
            (baseName, synthesized) = (pathLeaf, false)
        } else {
            (baseName, synthesized) = ("media-\(UUID().uuidString)", true)
        }
        if (baseName as NSString).pathExtension.isEmpty {
            if let canonicalExt { return "\(baseName).\(canonicalExt)" }
            if synthesized { return "\(baseName).bin" }
        }
        return baseName
    }

    static func canonicalMediaExtension(forMimeType rawMimeType: String?) -> String? {
        guard let raw = nonEmptyTrimmedMedia(rawMimeType) else { return nil }
        let normalized = raw.split(separator: ";", maxSplits: 1).first
            .map { $0.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() } ?? ""
        switch normalized {
        case "video/mp4": return "mp4"
        case "video/webm": return "webm"
        case "video/quicktime": return "mov"
        case "image/png": return "png"
        case "image/jpeg", "image/jpg": return "jpg"
        case "image/webp": return "webp"
        case "image/gif": return "gif"
        case "image/svg+xml": return "svg"
        case "image/heic": return "heic"
        case "image/heif": return "heif"
        case "audio/mpeg", "audio/mp3": return "mp3"
        case "audio/wav", "audio/x-wav": return "wav"
        case "audio/mp4", "audio/m4a": return "m4a"
        case "audio/ogg": return "ogg"
        case "audio/webm": return "weba"
        default: return nil
        }
    }

    static func nonEmptyTrimmedMedia(_ value: String?) -> String? {
        guard let trimmed = value?.trimmingCharacters(in: .whitespacesAndNewlines), !trimmed.isEmpty else {
            return nil
        }
        return trimmed
    }
}
