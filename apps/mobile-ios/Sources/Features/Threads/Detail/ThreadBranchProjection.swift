import Foundation

/// Sibling runs at one branch point, for the `< 1 / 2 >` switcher (web `BranchSiblingInfo`, `branchTree.ts:7-18`).
public struct ThreadBranchSiblings: Sendable, Equatable {
    public let runID: String
    /// 1-based position of `runID` among its siblings.
    public let index: Int
    public let siblings: [String]

    public var total: Int { siblings.count }
    public var previousRunID: String? { index > 1 ? siblings[index - 2] : nil }
    public var nextRunID: String? { index < siblings.count ? siblings[index] : nil }
}

struct ThreadBranchProjection: Sendable, Equatable {
    static let empty = ThreadBranchProjection()

    var hasBranches = false
    var activeHeadRunID: String?
    var activeRunIDs: Set<String> = []
    var siblingsByRunID: [String: ThreadBranchSiblings] = [:]
    var rejoinRunID: String?
    var runIDByMessageID: [String: String] = [:]
    var editableMessageIDs: Set<String> = []
    var hiddenRunIDs: Set<String> = []
    var hiddenMessageIDs: Set<String> = []

    static func project(lines: [[String: Any]]) -> ThreadBranchProjection { .empty }

    func visible(_ detail: ThreadDetailSnapshot) -> ThreadDetailSnapshot { detail }
}
