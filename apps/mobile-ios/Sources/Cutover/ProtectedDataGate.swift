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

#if canImport(UIKit)
/// Production UIKit provider wired to `UIApplication.shared.isProtectedDataAvailable`,
/// `protectedDataDidBecomeAvailableNotification`, and `didBecomeActiveNotification`.
public final class UIKitProtectedDataAvailabilityProvider: ProtectedDataAvailabilityProvider, @unchecked Sendable {
    private final class ObservationToken: @unchecked Sendable {
        private let center: NotificationCenter
        private let lock = NSLock()
        private var observers: [any NSObjectProtocol]

        init(center: NotificationCenter, observers: [any NSObjectProtocol]) {
            self.center = center
            self.observers = observers
        }

        deinit {
            invalidate()
        }

        func invalidate() {
            let current = lock.withLock { () -> [any NSObjectProtocol] in
                let copy = observers
                observers.removeAll()
                return copy
            }
            for observer in current {
                center.removeObserver(observer)
            }
        }
    }

    public static let shared = UIKitProtectedDataAvailabilityProvider()

    public init() {}

    public var isProtectedDataAvailable: Bool {
        if Thread.isMainThread {
            return MainActor.assumeIsolated {
                UIApplication.shared.applicationState == .active
                    || UIApplication.shared.isProtectedDataAvailable
            }
        }
        return DispatchQueue.main.sync {
            MainActor.assumeIsolated {
                UIApplication.shared.applicationState == .active
                    || UIApplication.shared.isProtectedDataAvailable
            }
        }
    }

    @discardableResult
    public func observeAvailability(_ handler: @escaping @Sendable () -> Void) -> AnyObject {
        let center = NotificationCenter.default
        let protectedObs = center.addObserver(
            forName: UIApplication.protectedDataDidBecomeAvailableNotification,
            object: nil,
            queue: nil
        ) { _ in
            handler()
        }
        let activeObs = center.addObserver(
            forName: UIApplication.didBecomeActiveNotification,
            object: nil,
            queue: nil
        ) { _ in
            handler()
        }
        return ObservationToken(center: center, observers: [protectedObs, activeObs])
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
