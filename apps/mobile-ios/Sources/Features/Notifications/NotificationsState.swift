import Foundation

public enum NotificationCategory: String, CaseIterable, Sendable, Equatable, Codable {
    case approval = "Approval"
    case mention = "Mention"
    case runAlert = "Run Alert"
    case system = "System"

    public var sfSymbol: String {
        switch self {
        case .approval: return "checkmark.shield"
        case .mention: return "at"
        case .runAlert: return "exclamationmark.triangle"
        case .system: return "bell"
        }
    }
}

/// Typed deep-link route target resolved from a notification payload.
public enum NotificationDeepLinkTarget: Sendable, Equatable, Hashable {
    case thread(threadID: String)
    case approval(decisionID: String, threadID: String)
    case pullRequest(prID: String)
    case machine(hostID: String)
    case fleetBot(botID: String)

    public var canonicalRouteDescription: String {
        switch self {
        case .thread(let threadID):
            return "thread/\(threadID)"
        case .approval(let decisionID, let threadID):
            return "approval/\(decisionID)?thread=\(threadID)"
        case .pullRequest(let prID):
            return "pr/\(prID)"
        case .machine(let hostID):
            return "machine/\(hostID)"
        case .fleetBot(let botID):
            return "fleet/\(botID)"
        }
    }
}

/// Strict fail-closed deep-link parser rejecting arbitrary schemes, percent-encoded or literal
/// traversal segments, userinfo/port/fragment smuggling, multi-segment paths, extra query params,
/// and non-ASCII identifiers.
public enum NotificationDeepLinkResolver {
    private static let allowedSchemes: Set<String> = [
        "goat2",
        "goat2-native",
        "goat2-native-dev",
    ]

    public static func resolve(_ rawURI: String) throws -> NotificationDeepLinkTarget {
        let trimmed = rawURI.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty,
              !trimmed.contains("%"),
              !trimmed.contains("\\"),
              !trimmed.contains("#"),
              trimmed.unicodeScalars.allSatisfy({ $0.value > 0x20 && $0.value < 0x7F }) else {
            throw M4CServiceError.validationFailed(
                message: "Blocked unsafe notification deep link: disallowed characters or encoding."
            )
        }

        guard let components = URLComponents(string: trimmed),
              let scheme = components.scheme?.lowercased(),
              allowedSchemes.contains(scheme) else {
            throw M4CServiceError.validationFailed(
                message: "Blocked unsafe notification deep link: unsupported URI scheme."
            )
        }

        guard components.user == nil,
              components.password == nil,
              components.port == nil,
              components.fragment == nil else {
            throw M4CServiceError.validationFailed(
                message: "Blocked unsafe notification deep link: authority credentials, port, or fragment not allowed."
            )
        }

        let host = (components.host ?? "").lowercased()
        let rawPath = components.percentEncodedPath
        guard !rawPath.contains("..") else {
            throw M4CServiceError.validationFailed(
                message: "Blocked unsafe notification deep link: path traversal segment rejected."
            )
        }
        let pathSegments = rawPath
            .split(separator: "/")
            .map(String.init)
            .filter { !$0.isEmpty }

        guard pathSegments.count == 1 else {
            throw M4CServiceError.validationFailed(
                message: "Blocked unsafe notification deep link: expected exactly one path segment."
            )
        }

        let primaryID = pathSegments[0]
        guard isValidIdentifier(primaryID) else {
            throw M4CServiceError.validationFailed(
                message: "Notification deep link is missing a valid ASCII target identifier."
            )
        }

        let queryItems = components.queryItems ?? []
        switch host {
        case "thread", "threads":
            guard queryItems.isEmpty else {
                throw M4CServiceError.validationFailed(
                    message: "Unexpected query parameters on thread notification deep link."
                )
            }
            return .thread(threadID: primaryID)
        case "approval", "approvals":
            guard queryItems.count == 1,
                  queryItems[0].name == "thread",
                  let threadID = queryItems[0].value,
                  isValidIdentifier(threadID) else {
                throw M4CServiceError.validationFailed(
                    message: "Approval notification deep link requires exactly one valid thread query parameter."
                )
            }
            return .approval(decisionID: primaryID, threadID: threadID)
        case "pr", "pull-request":
            guard queryItems.isEmpty else {
                throw M4CServiceError.validationFailed(
                    message: "Unexpected query parameters on PR notification deep link."
                )
            }
            return .pullRequest(prID: primaryID)
        case "machine", "machines":
            guard queryItems.isEmpty else {
                throw M4CServiceError.validationFailed(
                    message: "Unexpected query parameters on machine notification deep link."
                )
            }
            return .machine(hostID: primaryID)
        case "fleet", "bot":
            guard queryItems.isEmpty else {
                throw M4CServiceError.validationFailed(
                    message: "Unexpected query parameters on fleet notification deep link."
                )
            }
            return .fleetBot(botID: primaryID)
        default:
            throw M4CServiceError.validationFailed(
                message: "Unsupported notification route target '\(host)'."
            )
        }
    }

    private static func isValidIdentifier(_ value: String) -> Bool {
        guard !value.isEmpty, value.count <= 128 else { return false }
        return value.unicodeScalars.allSatisfy { scalar in
            (scalar.value >= 0x30 && scalar.value <= 0x39) // 0-9
                || (scalar.value >= 0x41 && scalar.value <= 0x5A) // A-Z
                || (scalar.value >= 0x61 && scalar.value <= 0x7A) // a-z
                || scalar == "-"
                || scalar == "_"
        }
    }
}

public struct NotificationInboxItem: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let category: NotificationCategory
    public let title: String
    public let body: String
    public let sourceLabel: String
    public let machineName: String
    public let ageLabel: String
    public let isRead: Bool
    public let isMuted: Bool
    public let deepLinkURI: String
    public let requiresBiometricApproval: Bool

    public init(
        id: String,
        category: NotificationCategory,
        title: String,
        body: String,
        sourceLabel: String,
        machineName: String,
        ageLabel: String,
        isRead: Bool,
        isMuted: Bool,
        deepLinkURI: String,
        requiresBiometricApproval: Bool = false
    ) {
        self.id = id
        self.category = category
        self.title = title
        self.body = body
        self.sourceLabel = sourceLabel
        self.machineName = machineName
        self.ageLabel = ageLabel
        self.isRead = isRead
        self.isMuted = isMuted
        self.deepLinkURI = deepLinkURI
        self.requiresBiometricApproval = requiresBiometricApproval
    }

    public func updating(isRead: Bool? = nil, isMuted: Bool? = nil) -> NotificationInboxItem {
        NotificationInboxItem(
            id: id,
            category: category,
            title: title,
            body: body,
            sourceLabel: sourceLabel,
            machineName: machineName,
            ageLabel: ageLabel,
            isRead: isRead ?? self.isRead,
            isMuted: isMuted ?? self.isMuted,
            deepLinkURI: deepLinkURI,
            requiresBiometricApproval: requiresBiometricApproval
        )
    }
}

public struct NotificationsSnapshot: Sendable, Equatable {
    public let items: [NotificationInboxItem]
    public let isOffline: Bool

    public init(items: [NotificationInboxItem], isOffline: Bool = false) {
        self.items = items
        self.isOffline = isOffline
    }

    public var unreadCount: Int {
        items.filter { !$0.isRead && !$0.isMuted }.count
    }

    public var mutedCount: Int {
        items.filter(\.isMuted).count
    }
}

public enum NotificationsFilterOption: String, CaseIterable, Identifiable, Sendable, Equatable {
    case all = "All"
    case unread = "Unread"
    case approvals = "Approvals"
    case mentions = "Mentions"
    case muted = "Muted"

    public var id: String { rawValue }
}

public enum NotificationsLoadState: Sendable, Equatable {
    case idle
    case loading
    case loaded(NotificationsSnapshot)
    case failed(String)
}
