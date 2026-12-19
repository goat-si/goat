import Foundation
import Observation

/// Presentation ViewModel for the M4-C Notifications inbox managing read/unread, mute/unmute
/// reverse states, category filters, and fail-closed deep-link route resolution.
@Observable
@MainActor
public final class NotificationsViewModel {
    public let service: any NotificationsServiceProtocol

    public var filter: NotificationsFilterOption = .all
    public var searchQuery: String = ""

    public private(set) var loadState: NotificationsLoadState = .idle
    public private(set) var busyNotificationID: String?
    public private(set) var lastResolvedTarget: NotificationDeepLinkTarget?
    public private(set) var statusBannerMessage: String?
    public private(set) var actionErrorMessage: String?

    private var loadGeneration: UInt64 = 0

    public init(service: any NotificationsServiceProtocol) {
        self.service = service
    }

    public var snapshot: NotificationsSnapshot? {
        if case .loaded(let snap) = loadState { return snap }
        return nil
    }

    public var filteredItems: [NotificationInboxItem] {
        guard let items = snapshot?.items else { return [] }
        let query = searchQuery.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return items.filter { item in
            let matchesFilter: Bool
            switch filter {
            case .all:
                matchesFilter = !item.isMuted
            case .unread:
                matchesFilter = !item.isRead && !item.isMuted
            case .approvals:
                matchesFilter = item.category == .approval && !item.isMuted
            case .mentions:
                matchesFilter = item.category == .mention && !item.isMuted
            case .muted:
                matchesFilter = item.isMuted
            }
            guard matchesFilter else { return false }
            guard !query.isEmpty else { return true }
            return item.title.lowercased().contains(query)
                || item.body.lowercased().contains(query)
                || item.sourceLabel.lowercased().contains(query)
                || item.machineName.lowercased().contains(query)
        }
    }

    public func load(preserveBanner: Bool = false) async {
        loadGeneration &+= 1
        let gen = loadGeneration
        loadState = .loading
        actionErrorMessage = nil
        if !preserveBanner {
            statusBannerMessage = nil
        }
        do {
            let loaded = try await service.loadNotifications()
            guard gen == loadGeneration else { return }
            loadState = .loaded(loaded)
        } catch {
            guard gen == loadGeneration else { return }
            loadState = .failed(error.localizedDescription)
        }
    }

    public func resetFilters() {
        filter = .all
        searchQuery = ""
    }

    public func toggleRead(id: String) async {
        guard busyNotificationID == nil,
              let item = snapshot?.items.first(where: { $0.id == id }) else { return }
        busyNotificationID = id
        actionErrorMessage = nil
        loadGeneration &+= 1
        defer { busyNotificationID = nil }
        let nextRead = !item.isRead
        do {
            let updated = try await service.setNotificationRead(id: id, isRead: nextRead)
            loadGeneration &+= 1
            loadState = .loaded(updated)
            statusBannerMessage = nextRead ? "Marked as read." : "Marked as unread."
        } catch {
            actionErrorMessage = error.localizedDescription
        }
    }

    public func markAllRead() async {
        guard busyNotificationID == nil else { return }
        busyNotificationID = "__all__"
        actionErrorMessage = nil
        loadGeneration &+= 1
        defer { busyNotificationID = nil }
        do {
            let updated = try await service.markAllRead()
            loadGeneration &+= 1
            loadState = .loaded(updated)
            statusBannerMessage = "All notifications marked read."
        } catch {
            actionErrorMessage = error.localizedDescription
        }
    }

    public func toggleMuted(id: String) async {
        guard busyNotificationID == nil,
              let item = snapshot?.items.first(where: { $0.id == id }) else { return }
        busyNotificationID = id
        actionErrorMessage = nil
        loadGeneration &+= 1
        defer { busyNotificationID = nil }
        let nextMuted = !item.isMuted
        do {
            let updated = try await service.setNotificationMuted(id: id, isMuted: nextMuted)
            loadGeneration &+= 1
            loadState = .loaded(updated)
            statusBannerMessage = nextMuted
                ? "Muted alerts from \(item.sourceLabel). Unmute anytime under Muted."
                : "Unmuted alerts from \(item.sourceLabel)."
        } catch {
            actionErrorMessage = error.localizedDescription
        }
    }

    /// Validates and resolves the notification deep-link target fail-closed, then marks read.
    @discardableResult
    public func openNotification(id: String) async -> NotificationDeepLinkTarget? {
        guard busyNotificationID == nil,
              let item = snapshot?.items.first(where: { $0.id == id }) else { return nil }
        busyNotificationID = id
        actionErrorMessage = nil
        defer { busyNotificationID = nil }
        do {
            let target = try NotificationDeepLinkResolver.resolve(item.deepLinkURI)
            if !item.isRead {
                loadGeneration &+= 1
                let updated = try await service.setNotificationRead(id: id, isRead: true)
                loadGeneration &+= 1
                loadState = .loaded(updated)
            }
            lastResolvedTarget = target
            statusBannerMessage = "Opening \(target.canonicalRouteDescription)"
            return target
        } catch {
            lastResolvedTarget = nil
            actionErrorMessage = error.localizedDescription
            return nil
        }
    }
}
