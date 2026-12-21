import Foundation
#if canImport(Darwin)
import Darwin
import Darwin.malloc
#endif
#if canImport(UIKit)
import UIKit
#endif

/// Summary of caches and background thread sessions trimmed during an iOS memory warning.
public struct GoatMemoryPressureReport: Sendable, Equatable {
    public let nativeTrimFreedBytes: UInt64
    public let trimmedCacheEntries: UInt64
    public let reclaimedVolatileBytes: UInt64
    public let footprintDropBytes: UInt64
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
        trimmedCacheEntries: UInt64 = 0,
        reclaimedVolatileBytes: UInt64 = 0,
        footprintDropBytes: UInt64 = 0,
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
        self.trimmedCacheEntries = trimmedCacheEntries
        self.reclaimedVolatileBytes = reclaimedVolatileBytes
        self.footprintDropBytes = footprintDropBytes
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

    /// Proactive resident physical-footprint threshold (256 MB) so caches trim well below 350 MB
    /// before iOS Jetsam kills the app or memory climbs toward 1 GB+.
    public static let defaultProactiveFootprintThresholdBytes: UInt64 = 256 * 1024 * 1024
    /// Minimum interval between proactive footprint trims so steady-state baseline memory never spin-trims.
    public static let defaultProactiveTrimCooldown: Duration = .seconds(30)
    /// Periodic check cadence on iOS when observing system memory warnings.
    public static let defaultProactiveCheckIntervalSeconds: TimeInterval = 15

    /// Reads current process `phys_footprint` in bytes via Mach `TASK_VM_INFO`.
    public static func currentPhysicalFootprintBytes() -> UInt64? {
        #if canImport(Darwin)
        var info = task_vm_info_data_t()
        var count = mach_msg_type_number_t(MemoryLayout<task_vm_info_data_t>.stride / MemoryLayout<integer_t>.stride)
        let kr: kern_return_t = withUnsafeMutablePointer(to: &info) { infoPtr in
            infoPtr.withMemoryRebound(to: integer_t.self, capacity: Int(count)) { intPtr in
                task_info(mach_task_self_, task_flavor_t(TASK_VM_INFO), intPtr, &count)
            }
        }
        guard kr == KERN_SUCCESS else { return nil }
        return info.phys_footprint
        #else
        return nil
        #endif
    }

    public static func defaultTrimScrollbackCaches() {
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
    private let proactiveFootprintThresholdBytes: UInt64
    private let proactiveTrimCooldown: Duration
    private let footprintProvider: @Sendable () -> UInt64?
    private let onHandled: (@Sendable (GoatMemoryPressureReport) -> Void)?

    private let stateLock = NSLock()
    private var lastHandledInstant: ContinuousClock.Instant?
    private var lastProactiveTrimInstant: ContinuousClock.Instant?
    private let notificationCenter: NotificationCenter?
    private var notificationObserver: (any NSObjectProtocol)?
    private var proactiveTimer: (any DispatchSourceTimer)?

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
        proactiveFootprintThresholdBytes: UInt64 = GoatMemoryPressureHandler.defaultProactiveFootprintThresholdBytes,
        proactiveTrimCooldown: Duration = GoatMemoryPressureHandler.defaultProactiveTrimCooldown,
        proactiveCheckInterval: TimeInterval? = nil,
        footprintProvider: @escaping @Sendable () -> UInt64? = GoatMemoryPressureHandler.currentPhysicalFootprintBytes,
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
        self.proactiveFootprintThresholdBytes = proactiveFootprintThresholdBytes
        self.proactiveTrimCooldown = proactiveTrimCooldown
        self.footprintProvider = footprintProvider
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

        let resolvedInterval: TimeInterval?
        if let proactiveCheckInterval {
            resolvedInterval = proactiveCheckInterval > 0 ? proactiveCheckInterval : nil
        } else {
            #if os(iOS)
            resolvedInterval = (notificationCenter != nil && memoryWarningNotificationName != nil)
                ? Self.defaultProactiveCheckIntervalSeconds
                : nil
            #else
            resolvedInterval = nil
            #endif
        }
        if let interval = resolvedInterval {
            let timer = DispatchSource.makeTimerSource(queue: processingQueue)
            timer.schedule(deadline: .now() + interval, repeating: interval, leeway: .seconds(5))
            timer.setEventHandler { [weak self] in
                _ = self?.trimIfFootprintExceedsThreshold()
            }
            timer.resume()
            self.proactiveTimer = timer
        }
    }

    deinit {
        proactiveTimer?.cancel()
        if let notificationObserver {
            notificationCenter?.removeObserver(notificationObserver)
        }
    }

    /// Lightweight proactive `phys_footprint` guard: schedules an off-MainActor trim whenever resident
    /// physical memory exceeds `proactiveFootprintThresholdBytes` (respecting `proactiveTrimCooldown`).
    @discardableResult
    public func trimIfFootprintExceedsThreshold(force: Bool = false) -> Bool {
        guard proactiveFootprintThresholdBytes > 0,
              let footprint = footprintProvider(),
              footprint >= proactiveFootprintThresholdBytes else {
            return false
        }
        let shouldTrim: Bool = stateLock.withLock {
            let now = ContinuousClock.now
            if !force, let last = lastProactiveTrimInstant, now - last < proactiveTrimCooldown {
                return false
            }
            lastProactiveTrimInstant = now
            return true
        }
        guard shouldTrim else { return false }
        let footprintMB = footprint / (1024 * 1024)
        let thresholdMB = proactiveFootprintThresholdBytes / (1024 * 1024)
        GoatCoreLog.info("Proactive phys_footprint trim triggered: footprintMB=\(footprintMB) thresholdMB=\(thresholdMB)")
        scheduleMemoryWarningTrim()
        return true
    }

    /// Synchronous entry point for direct callers and unit tests: trims synchronous caches + evicts
    /// inactive thread sessions immediately, and dispatches actor-isolated avatar/attachment trims
    /// off `@MainActor`.
    @discardableResult
    public func handleMemoryWarning(urlCache overrideURLCache: URLCache? = nil) -> GoatMemoryPressureReport {
        recordHandledTimestamp()
        let syncResult = performSynchronousTrim(
            urlCache: overrideURLCache ?? urlCache,
            asyncActorTrimsCompleted: false
        )
        let avatarCache = self.botAvatarCache
        let attachmentCache = self.sentAttachmentCache
        Task.detached(priority: .utility) {
            await avatarCache.clear()
            await attachmentCache.trimMemory()
            #if canImport(Darwin)
            _ = malloc_zone_pressure_relief(nil, 0)
            #endif
        }
        onHandled?(syncResult)
        return syncResult
    }

    /// Non-blocking entry point for `UIApplicationDelegate.applicationDidReceiveMemoryWarning` and
    /// `UIApplication.didReceiveMemoryWarningNotification`: deduplicates back-to-back delegate +
    /// notification delivery within 50ms and executes all Rust/SQLite/URLCache/avatar/attachment/
    /// scrollback trims off `@MainActor` on `processingQueue`.
    public func scheduleMemoryWarningTrim(urlCache overrideURLCache: URLCache? = nil) {
        let shouldSkip: Bool = stateLock.withLock {
            let now = ContinuousClock.now
            if let last = lastHandledInstant, now - last < .milliseconds(50) {
                return true
            }
            lastHandledInstant = now
            return false
        }
        guard !shouldSkip else { return }
        let targetURLCache = overrideURLCache ?? urlCache
        processingQueue.async { [weak self] in
            guard let self else { return }
            let baseReport = self.performSynchronousTrim(
                urlCache: targetURLCache,
                asyncActorTrimsCompleted: false
            )
            let avatarCache = self.botAvatarCache
            let attachmentCache = self.sentAttachmentCache
            let callback = self.onHandled
            let queue = self.processingQueue
            Task.detached(priority: .utility) {
                await avatarCache.clear()
                await attachmentCache.trimMemory()
                #if canImport(Darwin)
                _ = malloc_zone_pressure_relief(nil, 0)
                #endif
                let completedReport = baseReport.withAsyncActorTrimsCompleted()
                if let callback {
                    queue.async { callback(completedReport) }
                }
            }
        }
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
                continuation.resume(
                    returning: self.performSynchronousTrim(
                        urlCache: resolvedURLCache,
                        asyncActorTrimsCompleted: false
                    )
                )
            }
        }
        await botAvatarCache.clear()
        await sentAttachmentCache.trimMemory()
        #if canImport(Darwin)
        _ = malloc_zone_pressure_relief(nil, 0)
        #endif
        let completedReport = syncResult.withAsyncActorTrimsCompleted()
        onHandled?(completedReport)
        return completedReport
    }

    private func scheduleNotificationTrim() {
        scheduleMemoryWarningTrim()
    }

    private func recordHandledTimestamp() {
        stateLock.withLock {
            lastHandledInstant = ContinuousClock.now
        }
    }

    private func performSynchronousTrim(
        urlCache activeURLCache: URLCache,
        asyncActorTrimsCompleted: Bool
    ) -> GoatMemoryPressureReport {
        let beforeFootprint = footprintProvider()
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
        (notificationCenter ?? .default).post(name: .goatVolatileCachesShouldTrim, object: nil)
        #if canImport(Darwin)
        // Return freed dirty libmalloc magazines immediately to iOS so `phys_footprint` drops
        // instead of staying pinned across repeated soak bursts.
        _ = malloc_zone_pressure_relief(nil, 0)
        #endif
        let afterFootprint = footprintProvider()
        let footprintDropBytes: UInt64 = {
            guard let beforeFootprint, let afterFootprint, beforeFootprint > afterFootprint else { return 0 }
            return beforeFootprint - afterFootprint
        }()
        let reportedTrimmed = max(nativeReport.totalReclaimedBytes, footprintDropBytes)
        GoatCoreLog.info(
            "Memory warning handled: trimmed=\(reportedTrimmed) volatileEntries=\(nativeReport.trimmedCacheEntries) volatileBytes=\(nativeReport.reclaimedVolatileBytes) footprintDropBytes=\(footprintDropBytes) evictedSessions=\(sessionReport.evictedThreadIDs.count) retainedSessions=\(sessionReport.retainedSessionCount) freedSessionBytes=\(sessionReport.freedBufferedBytes)"
        )
        return GoatMemoryPressureReport(
            nativeTrimFreedBytes: nativeReport.freedBytes,
            trimmedCacheEntries: nativeReport.trimmedCacheEntries,
            reclaimedVolatileBytes: nativeReport.reclaimedVolatileBytes,
            footprintDropBytes: footprintDropBytes,
            evictedThreadIDs: sessionReport.evictedThreadIDs,
            retainedSessionCount: sessionReport.retainedSessionCount,
            freedSessionBufferedBytes: sessionReport.freedBufferedBytes,
            didTrimURLCache: true,
            didTrimImageCache: true,
            didTrimVideoPosterCache: true,
            didTrimParserCaches: true,
            didTrimAvatarCache: asyncActorTrimsCompleted,
            didTrimAttachmentCache: asyncActorTrimsCompleted,
            didTrimScrollbackCaches: true
        )
    }
}

private extension GoatMemoryPressureReport {
    func withAsyncActorTrimsCompleted() -> GoatMemoryPressureReport {
        GoatMemoryPressureReport(
            nativeTrimFreedBytes: nativeTrimFreedBytes,
            trimmedCacheEntries: trimmedCacheEntries,
            reclaimedVolatileBytes: reclaimedVolatileBytes,
            footprintDropBytes: footprintDropBytes,
            evictedThreadIDs: evictedThreadIDs,
            retainedSessionCount: retainedSessionCount,
            freedSessionBufferedBytes: freedSessionBufferedBytes,
            didTrimURLCache: didTrimURLCache,
            didTrimImageCache: didTrimImageCache,
            didTrimVideoPosterCache: didTrimVideoPosterCache,
            didTrimParserCaches: didTrimParserCaches,
            didTrimAvatarCache: true,
            didTrimAttachmentCache: true,
            didTrimScrollbackCaches: didTrimScrollbackCaches
        )
    }
}
