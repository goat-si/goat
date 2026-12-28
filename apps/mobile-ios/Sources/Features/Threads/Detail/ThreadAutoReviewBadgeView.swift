import SwiftUI

/// Provider-reported auto-review decision on a turn item (`TurnItem.nativeItemRef.autoReview`).
/// Display-only: never grants tool permission. Unknown values parse as `nil` (PHIL-02 silent default).
public enum ThreadAutoReviewDecision: String, Sendable, Equatable, Hashable, Codable {
    case approved
    case escalated
    case denied

    /// Parses `item["nativeItemRef"]["autoReview"]` accepting only `"approved"`, `"escalated"`, `"denied"`.
    public static func parse(fromItem item: [String: Any]) -> ThreadAutoReviewDecision? {
        guard let nativeRef = item["nativeItemRef"] as? [String: Any],
              let raw = (nativeRef["autoReview"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) else {
            return nil
        }
        return ThreadAutoReviewDecision(rawValue: raw)
    }

    public func localizedLabel(locale: Locale = GoatL10n.activeLocale) -> String {
        switch self {
        case .approved:
            GoatL10n.sourceText("Auto-approved", locale: locale)
        case .denied:
            GoatL10n.sourceText("Auto-denied", locale: locale)
        case .escalated:
            GoatL10n.sourceText("Sent for review", locale: locale)
        }
    }
}

/// Detects whether a wire `ThreadCard` reports auto-review active (1:1 with `goat2-client-core::ingest::parser_cards`).
///
/// Strict priority:
/// 1. Explicit host signal (`autoReview` / `auto_review` / `approvalsReviewer == "auto_review"`).
/// 2. At `runtimeMode == "auto"`, resolved engine driver in order: `resolvedDriver` (from machine provider list)
///    > `engineRef.driver`. Only `"codex"` enables an auto-review subagent at `runtimeMode == "auto"`.
///    Unknown drivers always return `false` (never substring-matched against `providerInstanceId`, never default `true`).
public enum ThreadAutoReviewCardDetector {
    private static func nonNull(_ value: Any?) -> Any? {
        guard let value, !(value is NSNull) else { return nil }
        return value
    }

    public static func explicitSignal(card: [String: Any]) -> Bool? {
        let engine = card["engine"] as? [String: Any]
        if let explicit = nonNull(card["autoReview"]) ?? nonNull(card["auto_review"])
            ?? nonNull(engine?["autoReview"]) ?? nonNull(engine?["auto_review"]) {
            if let flag = explicit as? Bool { return flag }
            if let text = explicit as? String {
                let norm = text.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
                return ["true", "active", "enabled", "on", "auto_review", "autoreview"].contains(norm)
            }
            if let obj = explicit as? [String: Any] {
                if let active = obj["active"] as? Bool { return active }
                if let enabled = obj["enabled"] as? Bool { return enabled }
            }
            return false
        }
        if let reviewer = (card["approvalsReviewer"] ?? card["approvals_reviewer"]
            ?? engine?["approvalsReviewer"] ?? engine?["approvals_reviewer"]) as? String {
            let norm = reviewer.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            return norm == "auto_review" || norm == "autoreview"
        }
        return nil
    }

    public static func runtimeMode(card: [String: Any]) -> String? {
        let engine = card["engine"] as? [String: Any]
        guard let raw = (engine?["runtimeMode"] ?? card["runtimeMode"] ?? card["runtime_mode"]) as? String else { return nil }
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? nil : trimmed
    }

    /// Reads canonical `card.engineRef.driver` (`card.rs:157-159`). Never inspects `providerInstanceId`.
    public static func engineRefDriver(card: [String: Any]) -> String? {
        guard let ref = card["engineRef"] as? [String: Any] else { return nil }
        if let direct = (ref["driver"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !direct.isEmpty {
            return direct
        }
        if let acp = (ref["driver"] as? [String: Any])?["acpRegistry"] as? [String: Any],
           let agentID = (acp["agentId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
           !agentID.isEmpty {
            return agentID
        }
        return nil
    }

    public static func isActive(card: [String: Any], resolvedDriver: String? = nil) -> Bool {
        if let explicit = explicitSignal(card: card) {
            return explicit
        }
        guard runtimeMode(card: card)?.lowercased() == "auto" else {
            return false
        }
        let cleanResolved = resolvedDriver?.trimmingCharacters(in: .whitespacesAndNewlines)
        let effective = (cleanResolved?.isEmpty == false ? cleanResolved : nil) ?? engineRefDriver(card: card)
        return effective?.lowercased() == "codex"
    }
}

/// Thread-safe bridge holding the latest Rust `metadata.todoList` projection emitted by `wireProjectThreadPageJson`
/// so iOS hydrates `todo_list` checklists directly from shared `goat2-client-core` output when FFI is active.
final class ThreadProjectedTodoListCache: @unchecked Sendable {
    static let shared = ThreadProjectedTodoListCache()
    private let lock = NSLock()
    private var byItemID: [String: (seq: UInt64?, list: ThreadFeedTaskList)] = [:]
    private var order: [String] = []
    private static let maxEntries = 256

    func record(projectedTodoJSON raw: [String: Any]) {
        guard let itemID = (raw["itemId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
              !itemID.isEmpty,
              let list = ThreadFeedTaskList(item: raw) else { return }
        let seq: UInt64? = (raw["seq"] as? UInt64)
            ?? (raw["seq"] as? Int).flatMap { $0 >= 0 ? UInt64($0) : nil }
            ?? (raw["seq"] as? NSNumber).flatMap { $0.int64Value >= 0 ? UInt64($0.int64Value) : nil }
        lock.withLock {
            if let existing = byItemID[itemID], let existingSeq = existing.seq, let incomingSeq = seq, incomingSeq < existingSeq {
                return
            }
            byItemID[itemID] = (seq, list)
            order.removeAll { $0 == itemID }
            order.append(itemID)
            while order.count > Self.maxEntries {
                let evicted = order.removeFirst()
                byItemID.removeValue(forKey: evicted)
            }
        }
    }

    func taskList(forItemID itemID: String) -> ThreadFeedTaskList? {
        lock.withLock { byItemID[itemID]?.list }
    }

    func clearForTests() {
        lock.withLock {
            byItemID.removeAll()
            order.removeAll()
        }
    }
}

/// Subtle tactile monochrome auto-review badge (`PHIL-01..07`, `INV-01`, `INV-07`).
/// Uses 6pt radius, 0.5pt hairline border, neutral monochrome ink, and 12pt semibold floor (>= 600 for Korean).
public struct ThreadAutoReviewBadgeView: View {
    public enum Mode: Sendable, Equatable {
        case active
        case decision(ThreadAutoReviewDecision)
    }

    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var environmentLocale
    private var locale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: environmentLocale) }

    public let mode: Mode

    public init(mode: Mode) {
        self.mode = mode
    }

    public init(decision: ThreadAutoReviewDecision) {
        self.mode = .decision(decision)
    }

    public init(active: Bool = true) {
        self.mode = .active
    }

    private var label: String {
        switch mode {
        case .active:
            GoatL10n.sourceText("Auto review", locale: locale)
        case .decision(let decision):
            decision.localizedLabel(locale: locale)
        }
    }

    public var body: some View {
        Text(label)
            .font(.system(size: 12, weight: .semibold))
            .foregroundStyle(palette.foregroundMuted.color)
            .lineLimit(1)
            .padding(.horizontal, 6)
            .padding(.vertical, 2)
            .background(
                RoundedRectangle(cornerRadius: 6, style: .continuous)
                    .fill(palette.groupedCard.color)
            )
            .overlay(
                RoundedRectangle(cornerRadius: 6, style: .continuous)
                    .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth)
            )
            .fixedSize()
            .accessibilityLabel(label)
    }
}
