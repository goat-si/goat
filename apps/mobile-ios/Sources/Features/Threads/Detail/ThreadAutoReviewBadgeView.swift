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
/// Default `full-access` cards return `false` so the default surface remains silent (`PHIL-02`).
public enum ThreadAutoReviewCardDetector {
    public static func isActive(card: [String: Any]) -> Bool {
        let engine = card["engine"] as? [String: Any]
        if let explicit = card["autoReview"] ?? card["auto_review"] ?? engine?["autoReview"] ?? engine?["auto_review"] {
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
        if let mode = (engine?["runtimeMode"] ?? card["runtimeMode"] ?? card["runtime_mode"]) as? String {
            return mode.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() == "auto"
        }
        return false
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
