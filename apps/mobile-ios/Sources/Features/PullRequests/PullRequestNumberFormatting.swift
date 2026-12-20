import Foundation

/// Plain-string formatters for pull-request, stack-layer, and diff-line identifiers.
/// Always produce a Swift `String` rather than interpolating an `Int` directly into a SwiftUI
/// `LocalizedStringKey`, so identifiers >= 1,000 never acquire locale grouping separators
/// (e.g. `#6599`, never `#6,599`).
public enum PullRequestNumberFormatting {
    public static func numberTag(_ number: Int) -> String {
        "#\(number)"
    }

    public static func targetSubtitle(number: Int, repository: String) -> String {
        "#\(number) \u{00B7} \(repository)"
    }

    public static func stackLayerTitle(number: Int, title: String?, headBranch: String) -> String {
        "#\(number) \(title ?? headBranch)"
    }

    public static func stackLayerPrimaryTitle(title: String?, headBranch: String) -> String {
        title ?? headBranch
    }

    public static func stackLayerDetail(number: Int, position: Int, total: Int) -> String {
        "#\(number) \u{00B7} \(position) of \(total)"
    }

    public static func stackPositionSummary(position: Int, total: Int) -> String {
        "\(position) of \(total)"
    }

    public static func stackLayerStatusLabel(state: PrState, isDraft: Bool) -> String {
        switch state {
        case .merged: return "Merged"
        case .closed: return "Closed"
        case .draft: return "Draft"
        case .open: return isDraft ? "Draft" : "Open"
        }
    }

    /// Combined VoiceOver label for the Stack card header button (RN `PullRequestStackCard.tsx:46-52`).
    public static func stackHeaderAccessibilityLabel(position: Int, total: Int, isFresh: Bool) -> String {
        isFresh
            ? "Stack, \(position) of \(total)"
            : "Stack, \(position) of \(total), showing saved stack"
    }

    /// VoiceOver state value for the Stack card header disclosure button (P18C-04, RN `accessibilityState.expanded`).
    public static func stackHeaderAccessibilityValue(isExpanded: Bool) -> String {
        isExpanded ? "Expanded" : "Collapsed"
    }

    /// Combined VoiceOver label for each expanded Stack card layer row (RN `PullRequestStackCard.tsx:61-72`),
    /// preventing SwiftUI from announcing decorative SF Symbol names such as "Triangular Arrow With A Pull Gesture".
    public static func stackLayerAccessibilityLabel(
        title: String?,
        headBranch: String,
        number: Int,
        position: Int,
        total: Int,
        state: PrState,
        isDraft: Bool,
        isCurrent: Bool
    ) -> String {
        let primary = stackLayerPrimaryTitle(title: title, headBranch: headBranch)
        let detail = stackLayerDetail(number: number, position: position, total: total)
        let trailing = isCurrent ? "Current" : stackLayerStatusLabel(state: state, isDraft: isDraft)
        return "\(primary), \(detail), \(trailing)"
    }

    public static func lineRange(start: Int, end: Int) -> String {
        "\(start)\u{2013}\(end)"
    }

    public static func lineLocation(path: String, line: Int) -> String {
        "\(PullRequestFilterRules.fileBasename(for: path)):\(line)"
    }
}

/// Primary merge split-button label & icon matching RN `mergeControlStatus` (`pullRequestActions.ts:146-157`).
public struct PullRequestMergeButtonPresentation: Sendable, Equatable {
    public let title: String
    public let systemImage: String

    public init(title: String, systemImage: String) {
        self.title = title
        self.systemImage = systemImage
    }

    public static func resolve(
        mergeability: PrMergeableState,
        autoMergeMethod: PrMergeMethod?,
        method: PrMergeMethod,
        stackCount: Int
    ) -> PullRequestMergeButtonPresentation {
        if mergeability == .conflicting {
            return .init(title: "Resolve conflicts to merge", systemImage: "exclamationmark.triangle")
        }
        if let autoMergeMethod {
            return .init(title: "Auto-merge pending (\(autoMergeMethod.rawValue))", systemImage: "clock")
        }
        let label = stackCount > 1 ? "\(method.rawValue) stack (\(stackCount))" : "Merge (\(method.rawValue))"
        return .init(title: label, systemImage: "arrow.triangle.merge")
    }
}
