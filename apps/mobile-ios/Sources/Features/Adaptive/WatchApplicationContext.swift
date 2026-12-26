// Watch activity items, snapshot, application-context encoder, and UTF-8 clamp.
// Port of origin/goat2:apps/mobile/src/features/watch/watchPayload.ts.

import Foundation

// MARK: - Watch payload

public struct WatchActivityItem: Codable, Hashable, Sendable {
    public var environmentID: String
    public var threadID: String
    public var title: String
    public var project: String
    public var phase: AgentActivityPhase
    public var status: String
    public var approvalID: String?
    public var actionToken: String?
    public var approvalText: String?
    public var approvalTruncated: Bool?
    public var requiresPhoneAuth: Bool?

    public init(
        environmentID: String,
        threadID: String,
        title: String,
        project: String,
        phase: AgentActivityPhase,
        status: String,
        approvalID: String? = nil,
        actionToken: String? = nil,
        approvalText: String? = nil,
        approvalTruncated: Bool? = nil,
        requiresPhoneAuth: Bool? = nil
    ) {
        self.environmentID = environmentID
        self.threadID = threadID
        self.title = title
        self.project = project
        self.phase = phase
        self.status = status
        self.approvalID = approvalID
        self.actionToken = actionToken
        self.approvalText = approvalText
        self.approvalTruncated = approvalTruncated
        self.requiresPhoneAuth = requiresPhoneAuth
    }

    private enum CodingKeys: String, CodingKey {
        case environmentID = "environmentId"
        case threadID = "threadId"
        case title
        case project
        case phase
        case status
        case approvalID = "approvalId"
        case actionToken
        case approvalText
        case approvalTruncated
        case requiresPhoneAuth
    }

    public func encode(to encoder: any Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encode(environmentID, forKey: .environmentID)
        try container.encode(threadID, forKey: .threadID)
        try container.encode(title, forKey: .title)
        try container.encode(project, forKey: .project)
        try container.encode(phase, forKey: .phase)
        try container.encode(status, forKey: .status)
        try container.encodeIfPresent(approvalID, forKey: .approvalID)
        try container.encodeIfPresent(actionToken, forKey: .actionToken)
        try container.encodeIfPresent(approvalText, forKey: .approvalText)
        try container.encodeIfPresent(approvalTruncated, forKey: .approvalTruncated)
        try container.encodeIfPresent(requiresPhoneAuth, forKey: .requiresPhoneAuth)
    }

    public init(from decoder: any Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        environmentID = try container.decode(String.self, forKey: .environmentID)
        threadID = try container.decode(String.self, forKey: .threadID)
        title = try container.decode(String.self, forKey: .title)
        project = try container.decode(String.self, forKey: .project)
        phase = try container.decode(AgentActivityPhase.self, forKey: .phase)
        status = try container.decode(String.self, forKey: .status)
        approvalID = try container.decodeIfPresent(String.self, forKey: .approvalID)
        actionToken = try container.decodeIfPresent(String.self, forKey: .actionToken)
        approvalText = try container.decodeIfPresent(String.self, forKey: .approvalText)
        approvalTruncated = try container.decodeIfPresent(Bool.self, forKey: .approvalTruncated)
        requiresPhoneAuth = try container.decodeIfPresent(Bool.self, forKey: .requiresPhoneAuth)
    }
}

public struct WatchSnapshotInput: Codable, Hashable, Sendable {
    public var updatedAtMs: Int64
    public var activeCount: Int
    public var pendingApprovalCount: Int
    public var items: [WatchActivityItem]

    public init(updatedAtMs: Int64, activeCount: Int, pendingApprovalCount: Int, items: [WatchActivityItem]) {
        self.updatedAtMs = updatedAtMs
        self.activeCount = activeCount
        self.pendingApprovalCount = pendingApprovalCount
        self.items = items
    }
}

public struct WatchApplicationContextV1: Codable, Hashable, Sendable {
    public var v: Int
    public var updatedAtMs: Int64
    public var activeCount: Int
    public var pendingApprovalCount: Int
    public var truncated: Bool
    public var items: [WatchActivityItem]

    public init(
        v: Int,
        updatedAtMs: Int64,
        activeCount: Int,
        pendingApprovalCount: Int,
        truncated: Bool,
        items: [WatchActivityItem]
    ) {
        self.v = v
        self.updatedAtMs = updatedAtMs
        self.activeCount = activeCount
        self.pendingApprovalCount = pendingApprovalCount
        self.truncated = truncated
        self.items = items
    }
}

public struct EncodedWatchApplicationContext: Equatable, Sendable {
    public var context: WatchApplicationContextV1
    public var json: String
    public var byteLength: Int
    public var truncated: Bool

    public init(context: WatchApplicationContextV1, json: String, byteLength: Int, truncated: Bool) {
        self.context = context
        self.json = json
        self.byteLength = byteLength
        self.truncated = truncated
    }
}

public enum WatchApplicationContext {
    public static let maxBytes = 4096
    public static let maxItems = 8

    public static func clampUTF8(_ input: String, maxBytes: Int) -> (text: String, clipped: Bool) {
        if input.utf8.count <= maxBytes {
            return (input, false)
        }
        let ellipsis = "..."
        let budget = max(0, maxBytes - ellipsis.utf8.count)
        if budget == 0 {
            return ("", true)
        }
        var used = 0
        var kept = ""
        for scalar in input.unicodeScalars {
            let scalarBytes = String(scalar).utf8.count
            if used + scalarBytes > budget {
                break
            }
            kept.unicodeScalars.append(scalar)
            used += scalarBytes
        }
        return (kept + ellipsis, true)
    }

    public static func encode(_ input: WatchSnapshotInput) -> EncodedWatchApplicationContext {
        let ranked = input.items.enumerated().sorted { left, right in
            let leftRank = phaseRank(left.element.phase)
            let rightRank = phaseRank(right.element.phase)
            if leftRank != rightRank {
                return leftRank < rightRank
            }
            return left.offset < right.offset
        }.map(\.element)
        let capped = Array(ranked.prefix(maxItems))
        let cappedTruncated = ranked.count > capped.count
        let passes = [(96, 48, 40, 240), (48, 28, 24, 160), (24, 16, 16, 80)]
        for limits in passes {
            var compacted: [WatchActivityItem] = []
            var passClipped = cappedTruncated
            for raw in capped {
                let title = clampUTF8(raw.title, maxBytes: limits.0)
                let project = clampUTF8(raw.project, maxBytes: limits.1)
                let status = clampUTF8(raw.status, maxBytes: limits.2)
                let clampedApproval = raw.approvalText.map { clampUTF8($0, maxBytes: limits.3) }
                if title.clipped || project.clipped || status.clipped || (clampedApproval?.clipped == true) {
                    passClipped = true
                }
                // P0-2: Never ship an actionable Watch token if approval details are missing,
                // clipped/truncated, or require iPhone authentication.
                let isWaitingApproval = raw.phase == .waitingForApproval
                let textMissing = (clampedApproval?.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ?? true)
                let wasTruncated = (raw.approvalTruncated == true) || (clampedApproval?.clipped == true)
                let needsPhone = (raw.requiresPhoneAuth == true) || (isWaitingApproval && (textMissing || wasTruncated))
                compacted.append(
                    WatchActivityItem(
                        environmentID: raw.environmentID,
                        threadID: raw.threadID,
                        title: title.text,
                        project: project.text,
                        phase: raw.phase,
                        status: status.text,
                        approvalID: needsPhone ? nil : raw.approvalID,
                        actionToken: needsPhone ? nil : raw.actionToken,
                        approvalText: clampedApproval?.text,
                        approvalTruncated: isWaitingApproval ? wasTruncated : raw.approvalTruncated,
                        requiresPhoneAuth: isWaitingApproval ? needsPhone : raw.requiresPhoneAuth
                    )
                )
            }
            var count = compacted.count
            while count >= 0 {
                let isTruncated = passClipped || count < compacted.count
                let context = WatchApplicationContextV1(
                    v: 1,
                    updatedAtMs: input.updatedAtMs,
                    activeCount: input.activeCount,
                    pendingApprovalCount: input.pendingApprovalCount,
                    truncated: isTruncated,
                    items: Array(compacted.prefix(count))
                )
                if let json = encodeJSON(context), json.utf8.count <= maxBytes {
                    return EncodedWatchApplicationContext(
                        context: context,
                        json: json,
                        byteLength: json.utf8.count,
                        truncated: isTruncated
                    )
                }
                count -= 1
            }
        }
        let minimal = WatchApplicationContextV1(
            v: 1,
            updatedAtMs: input.updatedAtMs,
            activeCount: input.activeCount,
            pendingApprovalCount: input.pendingApprovalCount,
            truncated: true,
            items: []
        )
        let json = encodeJSON(minimal) ?? "{}"
        return EncodedWatchApplicationContext(
            context: minimal,
            json: json,
            byteLength: json.utf8.count,
            truncated: true
        )
    }

    private static func phaseRank(_ phase: AgentActivityPhase) -> Int {
        switch phase {
        case .waitingForApproval: return 0
        case .waitingForInput: return 1
        case .failed: return 2
        case .running, .starting: return 3
        case .completed, .stale: return 4
        }
    }

    private static func encodeJSON<T: Encodable>(_ value: T) -> String? {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
        guard let data = try? encoder.encode(value) else { return nil }
        return String(decoding: data, as: UTF8.self)
    }
}
