// Lightweight, zero-FFI models shared inside the GOAT 2 Native WidgetKit + Live Activity extension.
// Wire-compatible with `GoatMobileiOSCore.AgentActivityContent` & `GoatAgentActivityAttributes`.

import Foundation
#if canImport(ActivityKit) && os(iOS)
import ActivityKit
#endif

enum WidgetExtensionConstants {
    static let appGroupID = "group.si.goat.goat2.native"
    static let urlScheme = "goat2-native"
    static let snapshotFileName = "agent-activity-widget.json"
}

enum WidgetAgentActivityPhase: String, Codable, Hashable, Sendable {
    case starting
    case running
    case waitingForApproval = "waiting_for_approval"
    case waitingForInput = "waiting_for_input"
    case completed
    case failed
    case stale

    var symbolName: String {
        switch self {
        case .waitingForApproval: return "exclamationmark.circle.fill"
        case .waitingForInput: return "questionmark.circle.fill"
        case .failed: return "xmark.octagon.fill"
        case .completed: return "checkmark.circle.fill"
        case .starting: return "circle.dotted"
        case .stale: return "clock.arrow.circlepath"
        case .running: return "circle.dashed"
        }
    }

    var needsAttention: Bool {
        self == .waitingForApproval || self == .waitingForInput
    }
}

struct WidgetAgentActivityRow: Codable, Hashable, Sendable, Identifiable {
    var environmentID: String
    var threadID: String
    var projectTitle: String
    var threadTitle: String
    var modelTitle: String
    var phase: WidgetAgentActivityPhase
    var status: String
    var updatedAt: Date
    var deepLink: String

    var id: String { "\(environmentID)::\(threadID)" }
}

struct WidgetAgentActivityContent: Codable, Hashable, Sendable {
    var title: String
    var subtitle: String
    var activeCount: Int
    var updatedAt: Date
    var activities: [WidgetAgentActivityRow]

    func staleProjection() -> WidgetAgentActivityContent {
        var copy = self
        copy.activities = activities.map { row in
            if row.phase == .completed || row.phase == .failed {
                return row
            }
            var stale = row
            stale.phase = .stale
            stale.status = "Out of date"
            return stale
        }
        return copy
    }

    func resolvedDeepLinkURL() -> URL? {
        let preferred = activities.first(where: \.phase.needsAttention) ?? activities.first
        guard let rawPath = preferred?.deepLink,
              rawPath.hasPrefix("/"),
              !rawPath.hasPrefix("//"),
              rawPath.count > 1
        else {
            return nil
        }
        let remainder = String(rawPath.dropFirst())
        guard !remainder.contains("://") else { return nil }
        return URL(string: "\(WidgetExtensionConstants.urlScheme)://\(remainder)")
    }
}

struct WidgetAppGroupSnapshot: Codable, Hashable, Sendable {
    var version: Int
    var updatedAt: Date
    var expiresAt: Date
    var activity: WidgetAgentActivityContent?

    static func loadFromAppGroup(now: Date = Date()) -> WidgetAppGroupSnapshot? {
        guard let container = FileManager.default.containerURL(
            forSecurityApplicationGroupIdentifier: WidgetExtensionConstants.appGroupID
        ) else {
            return nil
        }
        let url = container.appendingPathComponent(WidgetExtensionConstants.snapshotFileName)
        guard let data = try? Data(contentsOf: url) else {
            return nil
        }
        let decoder = JSONDecoder()
        decoder.dateDecodingStrategy = .iso8601
        guard var snapshot = try? decoder.decode(WidgetAppGroupSnapshot.self, from: data) else {
            return nil
        }
        if now >= snapshot.expiresAt, let activity = snapshot.activity {
            snapshot.activity = activity.staleProjection()
        }
        return snapshot
    }
}

#if canImport(ActivityKit) && os(iOS)
struct GoatAgentActivityAttributes: ActivityAttributes, Sendable {
    typealias ContentState = WidgetAgentActivityContent

    init() {}
}
#endif
