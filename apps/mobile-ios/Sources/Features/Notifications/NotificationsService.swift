import Foundation

/// Typed async service boundary for the M4-C Notifications inbox surface.
public protocol NotificationsServiceProtocol: Sendable {
    func loadNotifications() async throws -> NotificationsSnapshot
    func setNotificationRead(id: String, isRead: Bool) async throws -> NotificationsSnapshot
    func markAllRead() async throws -> NotificationsSnapshot
    func setNotificationMuted(id: String, isMuted: Bool) async throws -> NotificationsSnapshot
}

/// Fail-closed default used when M1-INT UniFFI native bindings are not attached.
public struct UnconfiguredNotificationsService: NotificationsServiceProtocol {
    public init() {}

    public func loadNotifications() async throws -> NotificationsSnapshot {
        throw M4CServiceError.coreBindingNotAttached(operation: "loadNotifications")
    }

    public func setNotificationRead(id: String, isRead: Bool) async throws -> NotificationsSnapshot {
        throw M4CServiceError.coreBindingNotAttached(operation: "setNotificationRead(\(id), \(isRead))")
    }

    public func markAllRead() async throws -> NotificationsSnapshot {
        throw M4CServiceError.coreBindingNotAttached(operation: "markAllRead")
    }

    public func setNotificationMuted(id: String, isMuted: Bool) async throws -> NotificationsSnapshot {
        throw M4CServiceError.coreBindingNotAttached(operation: "setNotificationMuted(\(id), \(isMuted))")
    }
}

/// Enforces `BootstrapCutoverGate` before EVERY Notifications read or write (fail-closed).
public final class CutoverGatedNotificationsService: NotificationsServiceProtocol, Sendable {
    private let underlying: any NotificationsServiceProtocol
    public let cutoverGate: BootstrapCutoverGate

    public init(underlying: any NotificationsServiceProtocol, cutoverGate: BootstrapCutoverGate) {
        self.underlying = underlying
        self.cutoverGate = cutoverGate
    }

    public func loadNotifications() async throws -> NotificationsSnapshot {
        try await M4CCutoverGuard.ensureAllowed(gate: cutoverGate, operation: "loading notifications")
        return try await underlying.loadNotifications()
    }

    public func setNotificationRead(id: String, isRead: Bool) async throws -> NotificationsSnapshot {
        try await M4CCutoverGuard.ensureAllowed(gate: cutoverGate, operation: "updating notification read state")
        return try await underlying.setNotificationRead(id: id, isRead: isRead)
    }

    public func markAllRead() async throws -> NotificationsSnapshot {
        try await M4CCutoverGuard.ensureAllowed(gate: cutoverGate, operation: "marking all notifications read")
        return try await underlying.markAllRead()
    }

    public func setNotificationMuted(id: String, isMuted: Bool) async throws -> NotificationsSnapshot {
        try await M4CCutoverGuard.ensureAllowed(gate: cutoverGate, operation: "updating notification mute state")
        return try await underlying.setNotificationMuted(id: id, isMuted: isMuted)
    }
}

/// Deterministic stateful Notifications inbox store for previews and unit tests.
public final class PreviewNotificationsService: NotificationsServiceProtocol, @unchecked Sendable {
    private let lock = NSLock()
    private var snapshot: NotificationsSnapshot
    public var forcedError: M4CServiceError?

    public init(snapshot: NotificationsSnapshot = PreviewNotificationsService.defaultSnapshot) {
        self.snapshot = snapshot
    }

    public static var defaultSnapshot: NotificationsSnapshot {
        NotificationsSnapshot(
            items: [
                NotificationInboxItem(
                    id: "notif-approval-1",
                    category: .approval,
                    title: "Approve production release promotion",
                    body: "GOAT Coordinator requests biometric approval to promote build #6447.",
                    sourceLabel: "GOAT Coordinator",
                    machineName: "mac-studio",
                    ageLabel: "3m ago",
                    isRead: false,
                    isMuted: false,
                    deepLinkURI: "goat2://approval/dec_6447?thread=thr_release_6447",
                    requiresBiometricApproval: true
                ),
                NotificationInboxItem(
                    id: "notif-mention-1",
                    category: .mention,
                    title: "@jun mentioned in M4-C settings parity",
                    body: "Review requested on DiagnosticsRedactor secret scrubbing rules.",
                    sourceLabel: "CI Triage Bot",
                    machineName: "cc-linux-05",
                    ageLabel: "14m ago",
                    isRead: false,
                    isMuted: false,
                    deepLinkURI: "goat2://thread/thr_m4c_review"
                ),
                NotificationInboxItem(
                    id: "notif-pr-1",
                    category: .mention,
                    title: "PR #6447 checks passed",
                    body: "All SwiftPM and Simulator checks are green on latest HEAD.",
                    sourceLabel: "GitHub Forge",
                    machineName: "mac-studio",
                    ageLabel: "42m ago",
                    isRead: true,
                    isMuted: false,
                    deepLinkURI: "goat2://pr/pr-6447"
                ),
                NotificationInboxItem(
                    id: "notif-run-1",
                    category: .runAlert,
                    title: "gpu-worker-02 relay latency elevated",
                    body: "Route switched to Pen Relay (86ms). Tap to inspect machine diagnostics.",
                    sourceLabel: "Connection Supervisor",
                    machineName: "gpu-worker-02",
                    ageLabel: "1h ago",
                    isRead: true,
                    isMuted: true,
                    deepLinkURI: "goat2://machine/host-gpu-relay"
                ),
            ],
            isOffline: false
        )
    }

    private func throwIfForced() throws {
        if let err = lock.withLock({ forcedError }) {
            throw err
        }
    }

    public func loadNotifications() async throws -> NotificationsSnapshot {
        try throwIfForced()
        return lock.withLock { snapshot }
    }

    public func setNotificationRead(id: String, isRead: Bool) async throws -> NotificationsSnapshot {
        try throwIfForced()
        return try lock.withLock {
            guard snapshot.items.contains(where: { $0.id == id }) else {
                throw M4CServiceError.notFound(resource: "Notification \(id)")
            }
            let updated = snapshot.items.map { item in
                item.id == id ? item.updating(isRead: isRead) : item
            }
            snapshot = NotificationsSnapshot(items: updated, isOffline: snapshot.isOffline)
            return snapshot
        }
    }

    public func markAllRead() async throws -> NotificationsSnapshot {
        try throwIfForced()
        return lock.withLock {
            let updated = snapshot.items.map { $0.updating(isRead: true) }
            snapshot = NotificationsSnapshot(items: updated, isOffline: snapshot.isOffline)
            return snapshot
        }
    }

    public func setNotificationMuted(id: String, isMuted: Bool) async throws -> NotificationsSnapshot {
        try throwIfForced()
        return try lock.withLock {
            guard snapshot.items.contains(where: { $0.id == id }) else {
                throw M4CServiceError.notFound(resource: "Notification \(id)")
            }
            let updated = snapshot.items.map { item in
                item.id == id ? item.updating(isMuted: isMuted) : item
            }
            snapshot = NotificationsSnapshot(items: updated, isOffline: snapshot.isOffline)
            return snapshot
        }
    }
}
