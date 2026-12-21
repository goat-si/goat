import Foundation
#if canImport(UIKit)
import UIKit
#endif

/// Summary of caches and background thread sessions trimmed during an iOS memory warning.
public struct GoatMemoryPressureReport: Sendable, Equatable {
    public let nativeTrimFreedBytes: UInt64
    public let evictedThreadIDs: [String]
    public let retainedSessionCount: UInt32
    public let freedSessionBufferedBytes: UInt64
    public let didTrimURLCache: Bool
    public let didTrimImageCache: Bool
    public let didTrimVideoPosterCache: Bool
    public let didTrimParserCaches: Bool
    public let didTrimAvatarCache: Bool
    public let didTrimAttachmentCache: Bool
    public let didTrimScrollbackCaches: Bool

    public init(
        nativeTrimFreedBytes: UInt64,
        evictedThreadIDs: [String],
        retainedSessionCount: UInt32,
        freedSessionBufferedBytes: UInt64,
        didTrimURLCache: Bool,
        didTrimImageCache: Bool,
        didTrimVideoPosterCache: Bool,
        didTrimParserCaches: Bool,
        didTrimAvatarCache: Bool,
        didTrimAttachmentCache: Bool,
        didTrimScrollbackCaches: Bool
    ) {
        self.nativeTrimFreedBytes = nativeTrimFreedBytes
        self.evictedThreadIDs = evictedThreadIDs
        self.retainedSessionCount = retainedSessionCount
        self.freedSessionBufferedBytes = freedSessionBufferedBytes
        self.didTrimURLCache = didTrimURLCache
        self.didTrimImageCache = didTrimImageCache
        self.didTrimVideoPosterCache = didTrimVideoPosterCache
        self.didTrimParserCaches = didTrimParserCaches
        self.didTrimAvatarCache = didTrimAvatarCache
        self.didTrimAttachmentCache = didTrimAttachmentCache
        self.didTrimScrollbackCaches = didTrimScrollbackCaches
    }
}

/// Injectable, off-MainActor coordinator for `UIApplication.didReceiveMemoryWarningNotification`.
///
/// On memory pressure:
/// 1. Evicts inactive `RustThreadSessionBridge` sessions while preserving the active foreground surface
///    (`evictSessionsOnMemoryWarning(keepActiveSurface: true)`).
/// 2. Trims the native Rust bridge when already initialized (never opening SQLite pre-cutover).
/// 3. Trims in-memory avatar (`BotAvatarImageCache`), attachment (`SentAttachmentByteCache`),
///    decoded image (`GoatImageCache`), video poster (`FileVideoPosterCache`), `URLCache`,
///    markdown parser, and conversation/terminal scrollback caches off `@MainActor`.
public final class GoatMemoryPressureHandler: @unchecked Sendable {
    /// Fallback handler for standalone/preview `GoatAppRootView` instances created without `GoatAppBootstrap`.
    public static let standaloneFallback = GoatMemoryPressureHandler(
        notificationCenter: nil,
        memoryWarningNotificationName: nil
    )

    public static var defaultMemoryWarningNotificationName: Notification.Name? {
        #if canImport(UIKit)
        return UIApplication.didReceiveMemoryWarningNotification
        #else
        return nil
        #endif
    }

    public static func defaultTrimScrollbackCaches() {
        RustRichMarkdownBridge.trimMemory()
        ConversationFindEngine.trimMemory()
        TerminalOutputBuffer.trimAllForMemoryWarning()
    }

    private let threadSessionBridge: RustThreadSessionBridge
    private let imageCache: GoatImageCache
    private let botAvatarCache: BotAvatarImageCache
    private let sentAttachmentCache: SentAttachmentByteCache
    private let videoPosterCache: FileVideoPosterCache
    private let urlCache: URLCache
    private let clearParserCaches: @Sendable () -> Void
    private let trimScrollbackCaches: @Sendable () -> Void
    private let liveClientTrim: @Sendable () -> NativeTrimReport
    private let processingQueue: DispatchQueue
    private let onHandled: (@Sendable (GoatMemoryPressureReport) -> Void)?

    private let stateLock = NSLock()
    private var lastHandledInstant: ContinuousClock.Instant?
    private let notificationCenter: NotificationCenter?
    private var notificationObserver: (any NSObjectProtocol)?

    public init(
        threadSessionBridge: RustThreadSessionBridge = .shared,
        imageCache: GoatImageCache = .shared,
        botAvatarCache: BotAvatarImageCache = .shared,
        sentAttachmentCache: SentAttachmentByteCache = .shared,
        videoPosterCache: FileVideoPosterCache = .shared,
        urlCache: URLCache = .shared,
        clearParserCaches: @escaping @Sendable () -> Void = GoatAppBootstrap.clearVolatileParserCaches,
        trimScrollbackCaches: @escaping @Sendable () -> Void = GoatMemoryPressureHandler.defaultTrimScrollbackCaches,
        liveClientTrim: @escaping @Sendable () -> NativeTrimReport = { NativeTrimReport(freedBytes: 0) },
        notificationCenter: NotificationCenter? = nil,
        memoryWarningNotificationName: Notification.Name? = GoatMemoryPressureHandler.defaultMemoryWarningNotificationName,
        processingQueue: DispatchQueue = DispatchQueue(
            label: "si.goat.native.memory-pressure",
            qos: .utility
        ),
        onHandled: (@Sendable (GoatMemoryPressureReport) -> Void)? = nil
    ) {
        self.threadSessionBridge = threadSessionBridge
        self.imageCache = imageCache
        self.botAvatarCache = botAvatarCache
        self.sentAttachmentCache = sentAttachmentCache
        self.videoPosterCache = videoPosterCache
        self.urlCache = urlCache
        self.clearParserCaches = clearParserCaches
        self.trimScrollbackCaches = trimScrollbackCaches
        self.liveClientTrim = liveClientTrim
        self.processingQueue = processingQueue
        self.onHandled = onHandled
        self.notificationCenter = notificationCenter

        if let notificationCenter, let memoryWarningNotificationName {
            self.notificationObserver = notificationCenter.addObserver(
                forName: memoryWarningNotificationName,
                object: nil,
                queue: nil
            ) { [weak self] _ in
                self?.scheduleNotificationTrim()
            }
        }
    }

    deinit {
        if let notificationObserver {
            notificationCenter?.removeObserver(notificationObserver)
        }
    }

    /// Synchronous entry point for `UIApplicationDelegate.applicationDidReceiveMemoryWarning` and
    /// `GoatAppBootstrap.handleMemoryWarning(urlCache:)`: trims synchronous caches + evicts inactive
    /// thread sessions immediately, and dispatches actor-isolated avatar/attachment trims off `@MainActor`.
    @discardableResult
    public func handleMemoryWarning(urlCache overrideURLCache: URLCache? = nil) -> GoatMemoryPressureReport {
        recordHandledTimestamp()
        let syncResult = performSynchronousTrim(urlCache: overrideURLCache ?? urlCache)
        let avatarCache = self.botAvatarCache
        let attachmentCache = self.sentAttachmentCache
        Task.detached(priority: .utility) {
            await avatarCache.clear()
            await attachmentCache.trimMemory()
        }
        onHandled?(syncResult)
        return syncResult
    }

    /// Fully async off-MainActor entry point awaiting actor-isolated avatar and attachment cache trims.
    @discardableResult
    public func handleMemoryWarningAsync(urlCache overrideURLCache: URLCache? = nil) async -> GoatMemoryPressureReport {
        recordHandledTimestamp()
        let resolvedURLCache = overrideURLCache ?? urlCache
        let syncResult = await withCheckedContinuation { (continuation: CheckedContinuation<GoatMemoryPressureReport, Never>) in
            processingQueue.async { [weak self] in
                guard let self else {
                    continuation.resume(returning: GoatMemoryPressureReport(
                        nativeTrimFreedBytes: 0,
                        evictedThreadIDs: [],
                        retainedSessionCount: 0,
                        freedSessionBufferedBytes: 0,
                        didTrimURLCache: false,
                        didTrimImageCache: false,
                        didTrimVideoPosterCache: false,
                        didTrimParserCaches: false,
                        didTrimAvatarCache: false,
                        didTrimAttachmentCache: false,
                        didTrimScrollbackCaches: false
                    ))
                    return
                }
                continuation.resume(returning: self.performSynchronousTrim(urlCache: resolvedURLCache))
            }
        }
        await botAvatarCache.clear()
        await sentAttachmentCache.trimMemory()
        onHandled?(syncResult)
        return syncResult
    }

    private func scheduleNotificationTrim() {
        // Deduplicate back-to-back UIKit delegate + NotificationCenter delivery for the same warning
        // within 50ms while never dropping explicit `handleMemoryWarning` calls.
        let shouldSkip: Bool = stateLock.withLock {
            let now = ContinuousClock.now
            if let last = lastHandledInstant, now - last < .milliseconds(50) {
                return true
            }
            lastHandledInstant = now
            return false
        }
        guard !shouldSkip else { return }
        processingQueue.async { [weak self] in
            guard let self else { return }
            let syncResult = self.performSynchronousTrim(urlCache: self.urlCache)
            let avatarCache = self.botAvatarCache
            let attachmentCache = self.sentAttachmentCache
            let callback = self.onHandled
            let queue = self.processingQueue
            Task.detached(priority: .utility) {
                await avatarCache.clear()
                await attachmentCache.trimMemory()
                if let callback {
                    queue.async { callback(syncResult) }
                }
            }
        }
    }

    private func recordHandledTimestamp() {
        stateLock.withLock {
            lastHandledInstant = ContinuousClock.now
        }
    }

    private func performSynchronousTrim(urlCache activeURLCache: URLCache) -> GoatMemoryPressureReport {
        let nativeReport = liveClientTrim()
        let sessionReport = (try? threadSessionBridge.evictSessionsOnMemoryWarning(keepActiveSurface: true))
            ?? ThreadSessionMemoryEvictionReport(
                evictedThreadIDs: [],
                retainedSessionCount: 0,
                freedBufferedBytes: 0
            )
        activeURLCache.removeAllCachedResponses()
        imageCache.trimMemory()
        videoPosterCache.trimMemory()
        clearParserCaches()
        trimScrollbackCaches()
        GoatCoreLog.info(
            "Memory warning handled: trimmed=\(nativeReport.freedBytes) evictedSessions=\(sessionReport.evictedThreadIDs.count) retainedSessions=\(sessionReport.retainedSessionCount) freedSessionBytes=\(sessionReport.freedBufferedBytes)"
        )
        return GoatMemoryPressureReport(
            nativeTrimFreedBytes: nativeReport.freedBytes,
            evictedThreadIDs: sessionReport.evictedThreadIDs,
            retainedSessionCount: sessionReport.retainedSessionCount,
            freedSessionBufferedBytes: sessionReport.freedBufferedBytes,
            didTrimURLCache: true,
            didTrimImageCache: true,
            didTrimVideoPosterCache: true,
            didTrimParserCaches: true,
            didTrimAvatarCache: true,
            didTrimAttachmentCache: true,
            didTrimScrollbackCaches: true
        )
    }
}
