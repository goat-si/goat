// Lightweight, zero-FFI models shared inside the GOAT 2 Native WidgetKit + Live Activity extension.
// Wire-compatible with `GoatMobileiOSCore.AgentActivityContent` & `GoatAgentActivityAttributes`.

import Foundation
#if canImport(ActivityKit) && os(iOS)
import ActivityKit
#endif

enum WidgetExtensionConstants {
    static let snapshotFileName = "agent-activity-widget.json"

    static var appGroupID: String {
        let host = hostBundleIdentifier
        if let configured = cleanString(Bundle.main.infoDictionary?["GOATAppGroupIdentifier"]),
           host.lowercased() == "si.goat.goat2.native" || configured != "group.si.goat.goat2.native"
        {
            return configured
        }
        return "group.\(host)"
    }

    static var urlScheme: String {
        let host = hostBundleIdentifier
        if let configured = (cleanString(Bundle.main.infoDictionary?["GOATURLScheme"])
            ?? cleanString(Bundle.main.infoDictionary?["GOATAppURLScheme"]))?.lowercased(),
           host.lowercased() == "si.goat.goat2.native" || configured != "goat2-native"
        {
            return configured
        }
        switch host.lowercased() {
        case "si.goat.goat2.mobile": return "goat2"
        case "si.goat.goat2.mobile.dev": return "goat2-dev"
        case "si.goat.goat2.native.dev": return "goat2-native-dev"
        default: return "goat2-native"
        }
    }

    private static var hostBundleIdentifier: String {
        let raw = cleanString(Bundle.main.bundleIdentifier) ?? "si.goat.goat2.native.widgets"
        for suffix in [".widgets", ".widget"] where raw.lowercased().hasSuffix(suffix) {
            let trimmed = String(raw.dropLast(suffix.count))
            if !trimmed.isEmpty { return trimmed }
        }
        return raw
    }

    private static func cleanString(_ raw: Any?) -> String? {
        guard let str = raw as? String else { return nil }
        let trimmed = str.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, !trimmed.contains("$(") else { return nil }
        return trimmed
    }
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

struct WidgetAgentActivityApproval: Codable, Hashable, Sendable {
    var itemID: String
    var text: String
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
    var approval: WidgetAgentActivityApproval? = nil
    var runID: String? = nil

    var id: String { "\(environmentID)::\(threadID)" }
    var hasAction: Bool { approval != nil || runID != nil }

    var deepLinkURL: URL? {
        guard deepLink.hasPrefix("/"), !deepLink.hasPrefix("//"), deepLink.count > 1 else { return nil }
        let remainder = String(deepLink.dropFirst())
        guard !remainder.contains("://") else { return nil }
        return URL(string: "\(WidgetExtensionConstants.urlScheme)://\(remainder)")
    }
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
            stale.approval = nil
            stale.runID = nil
            return stale
        }
        return copy
    }

    func resolvedDeepLinkURL() -> URL? {
        (activities.first(where: \.phase.needsAttention) ?? activities.first)?.deepLinkURL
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
        // Date <= and >= can be missing from the Foundation of an iOS 27.2 beta, and < is safe.
        if !(now < snapshot.expiresAt), let activity = snapshot.activity {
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
