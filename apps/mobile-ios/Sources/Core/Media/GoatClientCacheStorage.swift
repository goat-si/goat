import CryptoKit
import Foundation

/// The files Settings > Storage may measure and delete: an explicit allowlist of copies the app can download again.
///
/// Nothing else under Caches or tmp belongs here. `Caches/t3-composer-attachments` holds attachments of unsent
/// drafts, and pairings, keys, drafts and the notes outbox live in the Keychain and in Application Support.
struct GoatClientCacheStorage: Sendable {
    enum Location: CaseIterable, Sendable {
        case penMedia, sentAttachments, workspaceMedia, mediaShare, workspaceAssets, videoPosters

        var directoryName: String {
            switch self {
            case .penMedia: "goat-pen-media-cache"
            case .sentAttachments: "goat-sent-attachments"
            case .workspaceMedia: "goat-workspace-media"
            case .mediaShare: "goat-media-share"
            case .workspaceAssets: "goat-workspace-assets"
            case .videoPosters: "goat-video-posters"
            }
        }
    }

    struct Usage: Sendable, Equatable {
        /// Web responses and downloaded HTML, PDF and SVG previews.
        var renderBytes: Int64 = 0
        /// Downloaded images, videos, video posters and shared copies.
        var mediaBytes: Int64 = 0
    }

    static let live = GoatClientCacheStorage(
        cachesDirectory: FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask).first,
        temporaryDirectory: FileManager.default.temporaryDirectory,
        imageCache: .shared,
        sentAttachmentCache: .shared,
        urlCaches: { [.shared] + (mediaStudioURLCache().map { [$0] } ?? []) }
    )

    let cachesDirectory: URL?
    let temporaryDirectory: URL
    let imageCache: GoatImageCache
    let sentAttachmentCache: SentAttachmentByteCache
    let urlCaches: @Sendable () -> [URLCache]
    var videoPosterCache: FileVideoPosterCache = .shared

    func directory(for location: Location) -> URL? {
        let root: URL? = switch location {
        case .penMedia, .sentAttachments, .videoPosters: cachesDirectory
        case .workspaceMedia, .mediaShare, .workspaceAssets: temporaryDirectory
        }
        return root?.appendingPathComponent(location.directoryName, isDirectory: true)
    }

    // MARK: - Measure and clear

    /// Bytes on disk right now. Shared copies and previews past their age limit are removed first.
    func measure() -> Usage {
        var usage = Usage()
        for location in Location.allCases {
            guard let directory = directory(for: location) else { continue }
            switch location {
            case .workspaceAssets:
                GoatCacheFiles.pruneTransient(directory)
                usage.renderBytes += GoatCacheFiles.byteCount(of: directory)
            case .mediaShare:
                GoatCacheFiles.pruneTransient(directory)
                usage.mediaBytes += GoatCacheFiles.byteCount(of: directory)
            case .penMedia, .sentAttachments, .workspaceMedia, .videoPosters:
                usage.mediaBytes += GoatCacheFiles.byteCount(of: directory)
            }
        }
        usage.renderBytes += urlCaches().reduce(0) { $0 + Int64($1.currentDiskUsage) }
        return usage
    }

    /// Deletes everything `measure()` counts. A file that cannot be deleted stays and is counted again afterwards.
    func clear() async {
        for location in Location.allCases {
            switch location {
            case .penMedia:
                // The Rust cache owns this folder and its index, so it deletes the files itself.
                imageCache.clearDiskCache()
                if imageCache.diskCache == nil { removeFiles(in: location) }
            case .sentAttachments:
                await sentAttachmentCache.trimMemory()
                removeFiles(in: location)
            case .videoPosters:
                videoPosterCache.trimMemory()
                removeFiles(in: location)
            case .workspaceMedia, .mediaShare, .workspaceAssets:
                removeFiles(in: location)
            }
        }
        for cache in urlCaches() {
            let before = cache.currentDiskUsage
            cache.removeAllCachedResponses()
            await Self.waitForDeletion(in: cache, before: before)
        }
    }

    func removeFiles(in location: Location) {
        guard let directory = directory(for: location) else { return }
        GoatCacheFiles.removeContents(of: directory)
    }

    /// `URLCache` deletes in the background, so this waits until its disk use has dropped. An empty cache never drops, so
    /// a small one gets one second, and only one worth reporting gets up to five.
    private static func waitForDeletion(in cache: URLCache, before: Int) async {
        guard before > 0 else { return }
        let deadline = ContinuousClock.now + .seconds(before > 1_000_000 ? 5 : 1)
        while cache.currentDiskUsage >= before, ContinuousClock.now < deadline, !Task.isCancelled {
            try? await Task.sleep(for: .milliseconds(50))
        }
    }

    /// Media Studio keeps its thumbnails in its own `URLCache` folder (`MediaStudioViewer`).
    private static func mediaStudioURLCache() -> URLCache? {
        guard let directory = FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask).first?
            .appendingPathComponent("goat-media-studio-urlcache", isDirectory: true),
            FileManager.default.fileExists(atPath: directory.path) else { return nil }
        return URLCache(memoryCapacity: 0, diskCapacity: 64 * 1024 * 1024, directory: directory)
    }

    // MARK: - One machine

    /// The subfolder that holds one machine's files, so that removing the machine can delete them.
    static func machineFolderName(environmentID: String) -> String {
        SHA256.hash(data: Data(environmentID.utf8)).prefix(8).map { String(format: "%02x", $0) }.joined()
    }

    func machineDirectory(for location: Location, environmentID: String) -> URL? {
        directory(for: location)?
            .appendingPathComponent(Self.machineFolderName(environmentID: environmentID), isDirectory: true)
    }

    /// A place for a new shared copy or preview. Files past their limits are removed first.
    func makeTransientFileURL(in location: Location, environmentID: String, fileName: String) throws -> URL {
        guard let directory = directory(for: location),
              let machineDirectory = machineDirectory(for: location, environmentID: environmentID) else {
            throw CocoaError(.fileNoSuchFile)
        }
        GoatCacheFiles.pruneTransient(directory)
        try FileManager.default.createDirectory(at: machineDirectory, withIntermediateDirectories: true)
        return machineDirectory.appendingPathComponent(fileName)
    }

    /// Deletes the media downloaded from a removed machine. Sent attachments and video posters are stored under a one-way
    /// hash that does not say which machine they came from, so all of them go; the other machines' copies are made again
    /// when shown.
    func removeMachineFiles(environmentID: String) async {
        imageCache.purgeEnvironment(environmentID)
        for location in [Location.workspaceMedia, .mediaShare, .workspaceAssets] {
            if let directory = machineDirectory(for: location, environmentID: environmentID) {
                try? FileManager.default.removeItem(at: directory)
            }
            // Files directly in the folder name no machine: note attachments, Media Studio shares and files of older
            // versions. They are copies too, so they go as well.
            if let directory = directory(for: location) { GoatCacheFiles.removeLooseFiles(in: directory) }
        }
        await sentAttachmentCache.trimMemory()
        removeFiles(in: .sentAttachments)
        videoPosterCache.trimMemory()
        removeFiles(in: .videoPosters)
        // Web responses and Media Studio thumbnails are stored by address, which does not name the machine either.
        for cache in urlCaches() {
            let before = cache.currentDiskUsage
            cache.removeAllCachedResponses()
            // Removing a machine does not wait for the disk; the task keeps the cache alive until it is done.
            Task.detached(priority: .utility) { await Self.waitForDeletion(in: cache, before: before) }
        }
    }
}

/// File operations of the cache folders. They never follow a symbolic link out of the folder.
enum GoatCacheFiles {
    static let transientMaxAge: TimeInterval = 24 * 60 * 60
    static let transientMaxFiles = 64
    static let transientMaxBytes: Int64 = 200 * 1024 * 1024
    /// A share sheet or preview may still be reading a file this new, so the count and size limits leave it alone.
    static let transientProtectedAge: TimeInterval = 10 * 60

    struct Entry {
        let url: URL
        let size: Int64
        let modifiedAt: Date
    }

    static func entries(in directory: URL) -> [Entry] {
        let keys: [URLResourceKey] = [.isRegularFileKey, .fileSizeKey, .contentModificationDateKey]
        guard isRealDirectory(directory),
              let walker = FileManager.default.enumerator(at: directory, includingPropertiesForKeys: keys) else { return [] }
        return walker.compactMap { item in
            guard let url = item as? URL, let values = try? url.resourceValues(forKeys: Set(keys)),
                  values.isRegularFile == true else { return nil }
            return Entry(url: url, size: Int64(values.fileSize ?? 0), modifiedAt: values.contentModificationDate ?? .distantPast)
        }
    }

    static func byteCount(of directory: URL) -> Int64 {
        entries(in: directory).reduce(0) { $0 + $1.size }
    }

    static func removeContents(of directory: URL) {
        guard isRealDirectory(directory) else { return }
        for url in children(of: directory) { remove(url) }
    }

    static func removeLooseFiles(in directory: URL) {
        guard isRealDirectory(directory) else { return }
        for url in children(of: directory) where !isRealDirectory(url) { remove(url) }
    }

    /// Removes shared copies and previews older than a day, then the oldest ones over the count and size limits.
    static func pruneTransient(_ directory: URL, now: Date = Date()) {
        prune(
            directory, now: now, maxAge: transientMaxAge, maxFiles: transientMaxFiles, maxBytes: transientMaxBytes,
            protectedAge: transientProtectedAge
        )
    }

    static func prune(
        _ directory: URL, now: Date = Date(), maxAge: TimeInterval? = nil, maxFiles: Int, maxBytes: Int64,
        protectedAge: TimeInterval = 0, keeping kept: URL? = nil
    ) {
        var remaining = entries(in: directory)
        if let maxAge {
            let expired = remaining.filter { now.timeIntervalSince($0.modifiedAt) > maxAge }
            for entry in expired { remove(entry.url) }
            remaining.removeAll { now.timeIntervalSince($0.modifiedAt) > maxAge }
        }
        var count = remaining.count
        var bytes = remaining.reduce(0) { $0 + $1.size }
        for entry in remaining.sorted(by: { $0.modifiedAt < $1.modifiedAt }) {
            guard count > maxFiles || bytes > maxBytes else { return }
            if entry.url.lastPathComponent == kept?.lastPathComponent { continue }
            if now.timeIntervalSince(entry.modifiedAt) < protectedAge { return }
            remove(entry.url)
            count -= 1
            bytes -= entry.size
        }
    }

    /// Marks a file as used now. A copied file keeps the date of its source, which would make a new export look old.
    static func touch(_ url: URL) {
        try? FileManager.default.setAttributes([.modificationDate: Date()], ofItemAtPath: url.path)
    }

    private static func children(of directory: URL) -> [URL] {
        (try? FileManager.default.contentsOfDirectory(at: directory, includingPropertiesForKeys: [.isDirectoryKey])) ?? []
    }

    /// False for a symbolic link to a folder.
    private static func isRealDirectory(_ url: URL) -> Bool {
        let path = url.path
        return (try? FileManager.default.attributesOfItem(atPath: path)[.type] as? FileAttributeType) == .typeDirectory
    }

    private static func remove(_ url: URL) {
        do {
            try FileManager.default.removeItem(at: url)
        } catch CocoaError.fileNoSuchFile {
            return
        } catch {
            GoatCoreLog.warning("Could not delete a cache file: \((error as NSError).domain) \((error as NSError).code)")
        }
    }
}
