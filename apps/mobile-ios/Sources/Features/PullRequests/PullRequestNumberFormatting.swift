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

    public static func stackLayerStatusLabel(state: PrState, isDraft: Bool) -> String {
        switch state {
        case .merged: return "Merged"
        case .closed: return "Closed"
        case .draft: return "Draft"
        case .open: return isDraft ? "Draft" : "Open"
        }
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
            return .init(title: "Resolve conflicts to merge", systemImage: "exclamationmark.triangle.fill")
        }
        if let autoMergeMethod {
            return .init(title: "Auto-merge pending (\(autoMergeMethod.rawValue))", systemImage: "clock")
        }
        let label = stackCount > 1 ? "\(method.rawValue) stack (\(stackCount))" : "Merge (\(method.rawValue))"
        return .init(title: label, systemImage: "arrow.triangle.merge")
    }
}
