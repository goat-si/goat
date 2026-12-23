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
        "#\(number) \u{00B7} \(stackPositionSummary(position: position, total: total))"
    }

    public static func stackPositionSummary(position: Int, total: Int) -> String {
        ForgeText.stackPosition.format(GoatL10n.activeLocale, "\(position)", "\(total)")
    }

    public static func stackLayerStatusLabel(
        state: PrState,
        isDraft: Bool,
        locale: Locale = GoatL10n.activeLocale
    ) -> String {
        switch state {
        case .merged: return ForgeText.statusMerged.string(locale)
        case .closed: return ForgeText.statusClosed.string(locale)
        case .draft: return ForgeText.statusDraft.string(locale)
        case .open: return (isDraft ? ForgeText.statusDraft : .statusOpen).string(locale)
        }
    }

    /// Combined VoiceOver label for the Stack card header button (RN `PullRequestStackCard.tsx:46-52`).
    public static func stackHeaderAccessibilityLabel(position: Int, total: Int, isFresh: Bool) -> String {
        let label = "\(ForgeText.stackTitle.string()), \(stackPositionSummary(position: position, total: total))"
        return isFresh ? label : "\(label), \(ForgeText.stackSaved.string())"
    }

    /// VoiceOver state value for the Stack card header disclosure button (P18C-04, RN `accessibilityState.expanded`).
    public static func stackHeaderAccessibilityValue(isExpanded: Bool) -> String {
        isExpanded ? ForgeText.expanded.string() : ForgeText.collapsed.string()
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
        let trailing = isCurrent ? ForgeText.current.string() : stackLayerStatusLabel(state: state, isDraft: isDraft)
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
            return .init(title: ForgeText.resolveToMerge.string(), systemImage: "exclamationmark.triangle")
        }
        if let autoMergeMethod {
            return .init(title: ForgeText.autoMergePending.format(GoatL10n.activeLocale, autoMergeMethod.rawValue), systemImage: "clock")
        }
        let label = stackCount > 1 ? ForgeText.mergeStackWith.format(GoatL10n.activeLocale, method.rawValue, "\(stackCount)") : ForgeText.mergeWith.format(GoatL10n.activeLocale, method.rawValue)
        return .init(title: label, systemImage: "arrow.triangle.merge")
    }
}
