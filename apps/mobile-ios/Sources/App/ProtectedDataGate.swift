import Foundation
#if canImport(UIKit)
import UIKit
#endif

/// Abstraction over iOS protected-data readiness (`UIApplication.shared.isProtectedDataAvailable`
/// and `protectedDataDidBecomeAvailableNotification`) so startup Keychain gates are deterministically testable.
public protocol ProtectedDataAvailabilityProvider: AnyObject, Sendable {
    /// Returns whether Keychain items protected with `kSecAttrAccessibleWhenUnlocked` are currently readable.
    var isProtectedDataAvailable: Bool { get }

    /// Registers an observer invoked when protected data becomes available (or when the application becomes active).
    /// Returns an opaque token that removes the observer when deallocated.
    @discardableResult
    func observeAvailability(_ handler: @escaping @Sendable () -> Void) -> AnyObject
}

/// Notification-driven cache of iOS protected-data readiness that tracks both unlock and relock
/// without ever blocking background threads on `DispatchQueue.main.sync`.
///
/// Cross-platform so SwiftPM tests on macOS can deterministically verify notification transitions
/// (unlock, relock, active) and off-main reads alongside UIKit's `UIApplication` notifications.
public final class NotificationCachedProtectedDataProvider: ProtectedDataAvailabilityProvider, @unchecked Sendable {
    private final class ObservationToken: @unchecked Sendable {
        private let onInvalidate: @Sendable () -> Void
        private let lock = NSLock()
        private var invalidated = false

        init(onInvalidate: @escaping @Sendable () -> Void) {
            self.onInvalidate = onInvalidate
        }

        deinit {
            invalidate()
        }

        func invalidate() {
            let shouldRun = lock.withLock { () -> Bool in
                guard !invalidated else { return false }
                invalidated = true
                return true
            }
            if shouldRun {
                onInvalidate()
            }
        }
    }

    private let center: NotificationCenter
    private let lock = NSLock()
    private var cachedAvailable: Bool
    private var hasPrimed: Bool
    private var primeScheduled: Bool = false
    private let mainThreadLiveReader: (@Sendable () -> Bool)?
    private var lifecycleObservers: [any NSObjectProtocol] = []
    private var handlers: [UUID: @Sendable () -> Void] = [:]

    public init(
        initialAvailable: Bool? = nil,
        notificationCenter: NotificationCenter = .default,
        didBecomeAvailableNotification: Notification.Name,
        willBecomeUnavailableNotification: Notification.Name,
        didBecomeActiveNotification: Notification.Name,
        willEnterForegroundNotification: Notification.Name? = nil,
        mainThreadLiveReader: (@Sendable () -> Bool)? = nil
    ) {
        self.center = notificationCenter
        self.mainThreadLiveReader = mainThreadLiveReader
        if let initialAvailable {
            self.cachedAvailable = initialAvailable
            self.hasPrimed = true
        } else if Thread.isMainThread, let reader = mainThreadLiveReader {
            self.cachedAvailable = reader()
            self.hasPrimed = true
        } else {
            // Fail closed until the main thread primes the live value or an unlock notification fires.
            self.cachedAvailable = false
            self.hasPrimed = false
        }

        var installed: [any NSObjectProtocol] = [
            notificationCenter.addObserver(
                forName: didBecomeAvailableNotification,
                object: nil,
                queue: nil
            ) { [weak self] _ in
                self?.updateCachedAvailability(true)
            },
            notificationCenter.addObserver(
                forName: willBecomeUnavailableNotification,
                object: nil,
                queue: nil
            ) { [weak self] _ in
                self?.updateCachedAvailability(false)
            },
            notificationCenter.addObserver(
                forName: didBecomeActiveNotification,
                object: nil,
                queue: nil
            ) { [weak self] _ in
                self?.updateCachedAvailability(true)
            },
        ]
        if let willEnterForegroundNotification {
            installed.append(
                notificationCenter.addObserver(
                    forName: willEnterForegroundNotification,
                    object: nil,
                    queue: nil
                ) { [weak self] _ in
                    self?.refreshFromLiveReaderIfPossible()
                }
            )
        }
        self.lifecycleObservers = installed

        if mainThreadLiveReader != nil {
            scheduleAsyncMainPrimeIfNeeded()
        }
    }

    deinit {
        let current = lock.withLock { () -> [any NSObjectProtocol] in
            let copy = lifecycleObservers
            lifecycleObservers.removeAll()
            handlers.removeAll()
            return copy
        }
        for observer in current {
            center.removeObserver(observer)
        }
    }

    public var isProtectedDataAvailable: Bool {
        if Thread.isMainThread, let reader = mainThreadLiveReader {
            let live = reader()
            updateCachedAvailability(live, onlyNotifyOnTransition: true)
            return live
        }
        let (value, needsPrime) = lock.withLock { (cachedAvailable, !hasPrimed && mainThreadLiveReader != nil) }
        if needsPrime {
            scheduleAsyncMainPrimeIfNeeded()
        }
        return value
    }

    @discardableResult
    public func observeAvailability(_ handler: @escaping @Sendable () -> Void) -> AnyObject {
        let id = UUID()
        lock.withLock {
            handlers[id] = handler
        }
        return ObservationToken { [weak self] in
            self?.lock.withLock {
                _ = self?.handlers.removeValue(forKey: id)
            }
        }
    }

    private func updateCachedAvailability(_ available: Bool, onlyNotifyOnTransition: Bool = false) {
        let toNotify: [@Sendable () -> Void] = lock.withLock {
            let wasAvailable = cachedAvailable
            let wasPrimed = hasPrimed
            cachedAvailable = available
            hasPrimed = true
            primeScheduled = false
            let shouldNotify = available && (!onlyNotifyOnTransition || !wasAvailable || !wasPrimed)
            return shouldNotify ? Array(handlers.values) : []
        }
        for handler in toNotify {
            handler()
        }
    }

    private func refreshFromLiveReaderIfPossible() {
        guard let reader = mainThreadLiveReader else { return }
        if Thread.isMainThread {
            updateCachedAvailability(reader(), onlyNotifyOnTransition: true)
        } else {
            DispatchQueue.main.async { [weak self] in
                guard let self, let reader = self.mainThreadLiveReader else { return }
                self.updateCachedAvailability(reader(), onlyNotifyOnTransition: true)
            }
        }
    }

    private func scheduleAsyncMainPrimeIfNeeded() {
        let shouldDispatch = lock.withLock { () -> Bool in
            guard !hasPrimed && !primeScheduled else { return false }
            primeScheduled = true
            return true
        }
        guard shouldDispatch else { return }
        DispatchQueue.main.async { [weak self] in
            guard let self, let reader = self.mainThreadLiveReader else { return }
            self.updateCachedAvailability(reader())
        }
    }
}

#if canImport(UIKit)
/// Production UIKit provider wired to `UIApplication.shared.isProtectedDataAvailable`,
/// `protectedDataDidBecomeAvailableNotification`, `protectedDataWillBecomeUnavailableNotification`,
/// `didBecomeActiveNotification`, and `willEnterForegroundNotification`.
///
/// Zero `DispatchQueue.main.sync`: background callers read the notification-backed lock-guarded cache,
/// eliminating cold-start main-thread priority inversion during Keychain cutover.
public final class UIKitProtectedDataAvailabilityProvider: ProtectedDataAvailabilityProvider, @unchecked Sendable {
    public static let shared = UIKitProtectedDataAvailabilityProvider()

    private let cachedProvider: NotificationCachedProtectedDataProvider

    public init(notificationCenter: NotificationCenter = .default) {
        self.cachedProvider = NotificationCachedProtectedDataProvider(
            notificationCenter: notificationCenter,
            didBecomeAvailableNotification: UIApplication.protectedDataDidBecomeAvailableNotification,
            willBecomeUnavailableNotification: UIApplication.protectedDataWillBecomeUnavailableNotification,
            didBecomeActiveNotification: UIApplication.didBecomeActiveNotification,
            willEnterForegroundNotification: UIApplication.willEnterForegroundNotification,
            mainThreadLiveReader: {
                MainActor.assumeIsolated {
                    UIApplication.shared.applicationState == .active
                        || UIApplication.shared.isProtectedDataAvailable
                }
            }
        )
    }

    public var isProtectedDataAvailable: Bool {
        cachedProvider.isProtectedDataAvailable
    }

    @discardableResult
    public func observeAvailability(_ handler: @escaping @Sendable () -> Void) -> AnyObject {
        cachedProvider.observeAvailability(handler)
    }
}
#endif

/// Launch-cached gate ensuring startup Keychain reads wait for iOS protected data to become available.
///
/// Mirrors `apps/mobile/src/lib/protectedData.ts:10-36`:
/// - During iOS 15+ app prewarming or locked background launches, `kSecAttrAccessibleWhenUnlocked`
///   items return `errSecInteractionNotAllowed`.
/// - Readiness is cached for the lifetime of this process once observed available; later screen locks
///   do not stall an already-initialized runtime.
public final class ProtectedDataGate: @unchecked Sendable {
    private let provider: any ProtectedDataAvailabilityProvider
    private let lock = NSLock()
    private var hasBecomeAvailable: Bool = false
    private var observationToken: AnyObject?
    private var waiters: [UUID: CheckedContinuation<Void, any Error>] = [:]
    private var cancelledBeforeRegistration: Set<UUID> = []

    public init(provider: any ProtectedDataAvailabilityProvider) {
        self.provider = provider
        if provider.isProtectedDataAvailable {
            self.hasBecomeAvailable = true
        }
    }

    #if canImport(UIKit)
    public convenience init() {
        self.init(provider: UIKitProtectedDataAvailabilityProvider.shared)
    }
    #endif

    /// Synchronously reports whether protected data is known to be available for this launch.
    public var isAvailableNow: Bool {
        let cached = lock.withLock { hasBecomeAvailable }
        if cached { return true }
        if provider.isProtectedDataAvailable {
            markAvailable()
            return true
        }
        return false
    }

    /// Live, uncached query to the underlying protected-data availability provider.
    ///
    /// Required by Keychain cutover migration so a device relock after first unlock cannot
    /// be mistaken for an unlocked clean install.
    public var isCurrentlyUnlockedNow: Bool {
        provider.isProtectedDataAvailable
    }

    /// Suspends until protected data is available (or returns immediately if already available).
    /// Race-safe under pre-cancellation and concurrent task cancellation.
    public func waitUntilAvailable() async throws {
        if isAvailableNow {
            return
        }
        try Task.checkCancellation()

        let waiterID = UUID()
        try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, any Error>) in
                enum RegistrationAction {
                    case resumeImmediately
                    case failCancelled
                    case wait(installObserver: Bool)
                }

                let action: RegistrationAction = lock.withLock {
                    if hasBecomeAvailable {
                        cancelledBeforeRegistration.remove(waiterID)
                        return .resumeImmediately
                    }
                    if cancelledBeforeRegistration.remove(waiterID) != nil || Task.isCancelled {
                        return .failCancelled
                    }
                    waiters[waiterID] = continuation
                    let needsObserver = (observationToken == nil)
                    return .wait(installObserver: needsObserver)
                }

                switch action {
                case .resumeImmediately:
                    continuation.resume()
                    return
                case .failCancelled:
                    continuation.resume(throwing: CancellationError())
                    return
                case .wait(let installObserver):
                    if installObserver {
                        let token = provider.observeAvailability { [weak self] in
                            self?.markAvailable()
                        }
                        lock.withLock {
                            if !hasBecomeAvailable && !waiters.isEmpty && observationToken == nil {
                                observationToken = token
                            }
                        }
                    }

                    // Re-check after registering observer to close check-then-observe race.
                    if provider.isProtectedDataAvailable {
                        markAvailable()
                    }
                }
            }
        } onCancel: { [weak self] in
            self?.cancelWaiter(id: waiterID)
        }
    }

    /// Explicit hook for providers/tests to notify readiness.
    public func markAvailable() {
        let toResume = lock.withLock { () -> [CheckedContinuation<Void, any Error>] in
            guard !hasBecomeAvailable else { return [] }
            hasBecomeAvailable = true
            observationToken = nil
            cancelledBeforeRegistration.removeAll()
            let pending = Array(waiters.values)
            waiters.removeAll()
            return pending
        }
        for continuation in toResume {
            continuation.resume()
        }
    }

    private func cancelWaiter(id: UUID) {
        let continuation = lock.withLock { () -> CheckedContinuation<Void, any Error>? in
            if let removed = waiters.removeValue(forKey: id) {
                if waiters.isEmpty {
                    observationToken = nil
                }
                return removed
            }
            if !hasBecomeAvailable {
                cancelledBeforeRegistration.insert(id)
            }
            return nil
        }
        continuation?.resume(throwing: CancellationError())
    }
}
