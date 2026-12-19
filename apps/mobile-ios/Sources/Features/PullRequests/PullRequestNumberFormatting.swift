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

    public static func lineRange(start: Int, end: Int) -> String {
        "\(start)\u{2013}\(end)"
    }

    public static func lineLocation(path: String, line: Int) -> String {
        "\(PullRequestFilterRules.fileBasename(for: path)):\(line)"
    }
}
