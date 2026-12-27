import CryptoKit
import Foundation
import Observation
import SwiftUI
#if canImport(UIKit) && !os(macOS)
import UIKit
#endif

public protocol SentAttachmentLoading: Sendable {
    func loadSentAttachment(thread: GoatThreadRef, attachment: ThreadMessageAttachment) async throws -> Data
}

private struct SentAttachmentLoaderKey: EnvironmentKey {
    static let defaultValue: (any SentAttachmentLoading)? = nil
}

public extension EnvironmentValues {
    var sentAttachmentLoader: (any SentAttachmentLoading)? {
        get { self[SentAttachmentLoaderKey.self] }
        set { self[SentAttachmentLoaderKey.self] = newValue }
    }

    /// Names the connection that pictures are read on. A picture that did not load tries again when it changes.
    var sentAttachmentConnection: String? {
        get { self[SentAttachmentConnectionKey.self] }
        set { self[SentAttachmentConnectionKey.self] = newValue }
    }
}

private struct SentAttachmentConnectionKey: EnvironmentKey {
    static let defaultValue: String? = nil
}

/// How often new connections alone may start a picture's load again. A file that is broken or gone then stays failed.
struct SentAttachmentReloads {
    static let limit = 3
    private var connection: String?
    private var retry = 0
    private var used = 0

    /// The connection took the load down or was too slow for it, which says nothing about the file.
    static func isAboutTheConnection(_ error: any Error) -> Bool {
        switch ThreadOpenFailure(error).kind {
        case .offline, .slow, .unreachable: true
        case .signInRequired, .deleted, .outdated, .hostError: false
        }
    }

    /// False when only another connection asks for this load and the limit is reached. `retry` counts the taps on Retry.
    /// `hasFailed` is false for a load that the connection took down: that says nothing about the file, so it does not count.
    mutating func admits(connection next: String?, retry nextRetry: Int, hasFailed: Bool) -> Bool {
        let isNewConnection = next != nil && connection != nil && next != connection
        if let next { connection = next }
        if nextRetry != retry {
            retry = nextRetry
            used = 0
            return true
        }
        guard isNewConnection, hasFailed else { return true }
        guard used < Self.limit else { return false }
        used += 1
        return true
    }
}

extension EnvironmentValues {
    /// Why there is no loader: the computer is not connected now, so a file card says so when tapped.
    @Entry var sentAttachmentHostOffline = false
}

/// Bounded L1 memory + L2 disk byte cache with in-flight deduplication and 2-slot Pen HTTP concurrency throttling
/// (matching RN `MAX_PEN_HTTP_CONCURRENCY = 2` and `POOL_MAX_LIVE = 2`) for sent thread attachments.
public actor SentAttachmentByteCache {
    public static let shared = SentAttachmentByteCache()
    public static let defaultMaxMemoryBytes = 24 * 1024 * 1024
    public static let defaultMaxMemoryCount = 64
    public static let defaultMaxDiskBytes = 64 * 1024 * 1024

    /// Returns `.shared` in app runtime and `nil` under XCTest so unit tests that reuse identical
    /// synthetic `(thread, attachment)` fixtures stay isolated unless they pass an explicit cache.
    public static var defaultForCurrentProcess: SentAttachmentByteCache? {
        NSClassFromString("XCTestCase") != nil ? nil : .shared
    }

    private let maxMemoryBytes: Int
    private let maxMemoryCount: Int
    private let maxDiskBytes: Int
    private let diskDirectory: URL?
    private let concurrencyLimiter: PenHttpConcurrencyLimiter

    private var memoryDataByKey: [String: Data] = [:]
    private var memoryOrder: [String] = []
    private var memoryBytesTotal = 0
    private var inFlight: [String: Flight] = [:]

    /// One download that everybody who wants the file waits for.
    private final class Flight {
        let connection: String?
        let task: Task<Data, any Error>
        var isSuperseded = false
        init(connection: String?, task: Task<Data, any Error>) {
            self.connection = connection
            self.task = task
        }
    }
    #if canImport(UIKit) && !os(macOS)
    nonisolated(unsafe) private var memoryObserver: (any NSObjectProtocol)?
    #endif

    public init(
        maxMemoryBytes: Int = defaultMaxMemoryBytes,
        maxMemoryCount: Int = defaultMaxMemoryCount,
        diskDirectory: URL? = SentAttachmentByteCache.defaultDiskDirectory(),
        maxDiskBytes: Int = defaultMaxDiskBytes,
        maxConcurrentFetches: Int = 2
    ) {
        self.maxMemoryBytes = max(1, maxMemoryBytes)
        self.maxMemoryCount = max(1, maxMemoryCount)
        self.diskDirectory = diskDirectory
        self.maxDiskBytes = max(1, maxDiskBytes)
        self.concurrencyLimiter = PenHttpConcurrencyLimiter(maxConcurrent: maxConcurrentFetches)
        #if canImport(UIKit) && !os(macOS)
        self.memoryObserver = NotificationCenter.default.addObserver(
            forName: UIApplication.didReceiveMemoryWarningNotification,
            object: nil,
            queue: nil
        ) { [weak self] _ in
            Task { await self?.trimMemory() }
        }
        #endif
    }

    deinit {
        #if canImport(UIKit) && !os(macOS)
        if let memoryObserver { NotificationCenter.default.removeObserver(memoryObserver) }
        #endif
    }

    public static func defaultDiskDirectory() -> URL? {
        FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask).first?
            .appendingPathComponent("goat-sent-attachments", isDirectory: true)
    }

    public static func cacheKey(thread: GoatThreadRef, attachment: ThreadMessageAttachment) -> String {
        let raw = "\(thread.environmentId)|\(thread.threadId)|\(attachment.id)|\(attachment.sizeBytes)"
        let digest = SHA256.hash(data: Data(raw.utf8))
        return digest.map { String(format: "%02x", $0) }.joined()
    }

    public func trimMemory() {
        memoryDataByKey.removeAll()
        memoryOrder.removeAll()
        memoryBytesTotal = 0
    }

    /// A download that hangs on another connection than `connection` is given up, and a new one starts for everybody who waits.
    public func load(
        thread: GoatThreadRef,
        attachment: ThreadMessageAttachment,
        connection: String? = nil,
        fetcher: @escaping @Sendable () async throws -> Data
    ) async throws -> Data {
        let key = Self.cacheKey(thread: thread, attachment: attachment)
        var connection = connection
        while true {
            if let hit = memoryDataByKey[key] {
                touchMemory(key)
                return hit
            }
            let flight: Flight
            if let running = inFlight[key], connection == nil || running.connection == nil || running.connection == connection {
                flight = running
            } else {
                if let stuck = inFlight[key] {
                    stuck.isSuperseded = true
                    stuck.task.cancel()
                }
                flight = Flight(connection: connection, task: download(key: key, fetcher: fetcher))
                inFlight[key] = flight
            }
            do {
                let result = try await flight.task.value
                if inFlight[key] === flight { inFlight.removeValue(forKey: key) }
                if memoryDataByKey[key] == nil { storeMemory(result, forKey: key) }
                return result
            } catch {
                if inFlight[key] === flight { inFlight.removeValue(forKey: key) }
                guard flight.isSuperseded, !Task.isCancelled else { throw error }
                // Waits for the download that took its place, whatever connection that one is on.
                connection = nil
            }
        }
    }

    private func download(key: String, fetcher: @escaping @Sendable () async throws -> Data) -> Task<Data, any Error> {
        let diskDir = self.diskDirectory
        let diskCap = self.maxDiskBytes
        let limiter = self.concurrencyLimiter

        return Task<Data, any Error> {
            // 1. Check L2 disk cache off the main thread.
            if let diskDir, let diskBytes = await Self.readDisk(directory: diskDir, key: key), !diskBytes.isEmpty {
                return diskBytes
            }
            // 2. Fetch over Pen HTTP through bounded concurrency gate (2 slots).
            let fetched = try await limiter.withPermit {
                try await fetcher()
            }
            guard !fetched.isEmpty else {
                throw GoatCoreError.rpcFailure(message: "Empty attachment payload.")
            }
            if let diskDir {
                await Self.writeDisk(fetched, directory: diskDir, key: key, maxBytes: diskCap)
            }
            return fetched
        }
    }

    private func touchMemory(_ key: String) {
        if let idx = memoryOrder.firstIndex(of: key) {
            memoryOrder.remove(at: idx)
            memoryOrder.append(key)
        }
    }

    private func storeMemory(_ data: Data, forKey key: String) {
        guard data.count <= maxMemoryBytes else { return }
        if let old = memoryDataByKey.removeValue(forKey: key) {
            memoryBytesTotal = max(0, memoryBytesTotal - old.count)
            memoryOrder.removeAll { $0 == key }
        }
        memoryDataByKey[key] = data
        memoryOrder.append(key)
        memoryBytesTotal += data.count
        while memoryOrder.count > maxMemoryCount || memoryBytesTotal > maxMemoryBytes {
            guard let evicted = memoryOrder.first else { break }
            memoryOrder.removeFirst()
            if let removed = memoryDataByKey.removeValue(forKey: evicted) {
                memoryBytesTotal = max(0, memoryBytesTotal - removed.count)
            }
        }
    }

    private static func diskURL(directory: URL, key: String) -> URL {
        directory.appendingPathComponent("\(key).bin")
    }

    private static func readDisk(directory: URL, key: String) async -> Data? {
        await Task.detached(priority: .userInitiated) {
            let url = diskURL(directory: directory, key: key)
            return try? Data(contentsOf: url, options: .mappedIfSafe)
        }.value
    }

    private static func writeDisk(_ data: Data, directory: URL, key: String, maxBytes: Int) async {
        await Task.detached(priority: .utility) {
            let fm = FileManager.default
            try? fm.createDirectory(at: directory, withIntermediateDirectories: true)
            let url = diskURL(directory: directory, key: key)
            try? data.write(to: url, options: .atomic)
            pruneDiskIfNeeded(directory: directory, maxBytes: maxBytes)
        }.value
    }

    private static func pruneDiskIfNeeded(directory: URL, maxBytes: Int) {
        let fm = FileManager.default
        guard let urls = try? fm.contentsOfDirectory(
            at: directory,
            includingPropertiesForKeys: [.fileSizeKey, .contentModificationDateKey],
            options: [.skipsHiddenFiles]
        ) else { return }
        var entries: [(url: URL, size: Int, date: Date)] = []
        var total = 0
        for url in urls {
            let values = try? url.resourceValues(forKeys: [.fileSizeKey, .contentModificationDateKey])
            let size = values?.fileSize ?? 0
            let date = values?.contentModificationDate ?? .distantPast
            entries.append((url: url, size: size, date: date))
            total += size
        }
        guard total > maxBytes else { return }
        for entry in entries.sorted(by: { $0.date < $1.date }) {
            try? fm.removeItem(at: entry.url)
            total -= entry.size
            if total <= maxBytes { break }
        }
    }
}

@MainActor @Observable
final class SentAttachmentImageModel {
    /// RN parity (`MessageAttachmentImage.tsx:21-26`): Pen over cellular/cold dial often fails the
    /// first mint or fetch and succeeds shortly after, so retry 3 times before surfacing `Image unavailable`.
    static let defaultRetryDelaysNanoseconds: [UInt64] = [
        600_000_000,
        1_500_000_000,
        3_000_000_000,
    ]

    enum State: Equatable { case idle, loading, failed, loaded(Data) }
    private(set) var state: State = .idle
    private var generation = 0
    private var reloads = SentAttachmentReloads()
    private var lastRetry = 0
    /// The last load failed because of the connection.
    private var lostConnection = false
    private let cache: SentAttachmentByteCache?
    private let retryDelaysNanoseconds: [UInt64]

    init(
        cache: SentAttachmentByteCache? = SentAttachmentByteCache.defaultForCurrentProcess,
        retryDelaysNanoseconds: [UInt64]? = nil
    ) {
        self.cache = cache
        if let retryDelaysNanoseconds {
            self.retryDelaysNanoseconds = retryDelaysNanoseconds
        } else {
            // Keep default XCTest runs fast and deterministic unless explicitly configured;
            // production runtime uses RN's [600ms, 1500ms, 3000ms] auto-retry schedule.
            self.retryDelaysNanoseconds = NSClassFromString("XCTestCase") != nil
                ? []
                : Self.defaultRetryDelaysNanoseconds
        }
    }

    /// What a tile runs when it appears, when the person taps Retry, and when the thread gets another connection.
    func follow(
        loader: any SentAttachmentLoading, thread: GoatThreadRef, attachment: ThreadMessageAttachment, connection: String?, retry: Int
    ) async {
        let isAsked = retry != lastRetry
        lastRetry = retry
        let isAdmitted = reloads.admits(connection: connection, retry: retry, hasFailed: state == .failed && !lostConnection)
        if !isAsked, case .loaded(let data) = state, !data.isEmpty { return }
        guard isAdmitted else {
            generation += 1
            state = .failed
            return
        }
        await load(loader: loader, thread: thread, attachment: attachment, connection: connection)
    }

    func load(
        loader: any SentAttachmentLoading, thread: GoatThreadRef, attachment: ThreadMessageAttachment, connection: String? = nil
    ) async {
        generation += 1
        let current = generation
        state = .loading

        var attempt = 0
        while true {
            do {
                let data: Data
                if let cache {
                    data = try await cache.load(thread: thread, attachment: attachment, connection: connection) {
                        try await loader.loadSentAttachment(thread: thread, attachment: attachment)
                    }
                } else {
                    data = try await loader.loadSentAttachment(thread: thread, attachment: attachment)
                }
                guard current == generation else { return }
                state = Task.isCancelled ? .idle : .loaded(data)
                return
            } catch {
                guard current == generation else { return }
                if Task.isCancelled || error is CancellationError || (error as? URLError)?.code == .cancelled {
                    state = .idle
                    return
                }
                if attempt < retryDelaysNanoseconds.count {
                    let delay = retryDelaysNanoseconds[attempt]
                    attempt += 1
                    GoatCoreLog.warning("SentAttachmentImageModel transient load failure attempt=\(attempt) attachment=\(attachment.id) retrying")
                    if delay > 0 {
                        try? await Task.sleep(nanoseconds: delay)
                    }
                    guard current == generation, !Task.isCancelled else {
                        if current == generation { state = .idle }
                        return
                    }
                    continue
                }
                GoatCoreLog.warning("SentAttachmentImageModel load failed attachment=\(attachment.id) errorType=\(type(of: error))")
                lostConnection = SentAttachmentReloads.isAboutTheConnection(error)
                state = .failed
                return
            }
        }
    }
}
