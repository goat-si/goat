import SwiftUI

/// RN's thread pull request badge (`presentThreadLinkedPullRequests`, `thread-pr-presentation.ts:64-136`;
/// `resolveThreadPullRequestBadge` and `resolveThreadCurrentPullRequest`, `threadPullRequests.ts:145-308`). Native
/// links carry the host's stack depth, so a chain is a base layer (`depth == 0`) with the layers above it.
public struct ThreadPullRequestBadge: Equatable, Sendable {
    public enum Kind: Equatable, Sendable {
        case pullRequest(others: Int)
        case stack(layers: Int)
    }

    public let kind: Kind
    /// The current link: the one open link, the open top layer, or the newest.
    public let link: ThreadLinkedPullRequestRecord
    /// `.open`, `.closed` or `.merged`; nil while the host has no status yet.
    public let state: PrState?
    public let isDraft: Bool
    public let label: String

    public var number: Int { link.number }

    /// RN `resolveThreadPrBadgeAction`: a stack or several links open the thread's list.
    public var opensList: Bool {
        switch kind {
        case .stack: return true
        case .pullRequest(let others): return others > 0
        }
    }

    /// Read when the row is drawn, so a kept badge follows a change of language.
    public var accessibilityLabel: String {
        let locale = GoatL10n.activeLocale
        let word = LaunchedText.pullRequestState(state?.rawValue, isDraft: isDraft, locale)
        let isMergeRequest = link.url.lowercased().contains("gitlab")
        switch kind {
        case .stack(let layers):
            return isMergeRequest
                ? GoatL10n.sourceText("\(layers) merge requests in stack, \(word)", locale: locale)
                : GoatL10n.sourceText("\(layers) pull requests in stack, \(word)", locale: locale)
        case .pullRequest(let others) where others > 0:
            return isMergeRequest
                ? GoatL10n.sourceText("\(others + 1) linked merge requests, overall \(word)", locale: locale)
                : GoatL10n.sourceText("\(others + 1) linked pull requests, overall \(word)", locale: locale)
        case .pullRequest:
            return isMergeRequest
                ? GoatL10n.sourceText("#\(link.number) merge request \(word)", locale: locale)
                : LaunchedText.pullRequest(link.number, word, locale)
        }
    }

    public var actionAccessibilityLabel: String {
        opensList ? GoatL10n.sourceText("Show \(accessibilityLabel)") : GoatL10n.sourceText("Open \(accessibilityLabel)")
    }

    /// RN `useOpenThreadPullRequests`: `ThreadPullRequests` for a list, else the pull request itself.
    public func route(for thread: ThreadSummary) -> GoatRoute {
        if opensList {
            return .threadPullRequests(GoatThreadRef(environmentId: thread.machineID, threadId: thread.id))
        }
        return .pullRequest(environmentId: link.environmentId, projectId: link.projectId, repository: link.repository,
                            number: link.number, host: link.host, threadId: thread.id, navigationUrl: link.url)
    }

    /// RN `PullRequestGlyph`; SF Symbols has no draft or closed pull request symbol, so state is shown by tint.
    public var systemImage: String {
        if case .stack = kind { return "square.3.layers.3d" }
        return state == .merged ? "arrow.triangle.merge" : "arrow.triangle.pull"
    }

    func tint(_ palette: GoatColorPalette) -> Color {
        guard let state, !isDraft else { return palette.iconMuted.color }
        switch state {
        case .merged: return palette.prMerged.color
        case .closed: return palette.prClosed.color
        default: return palette.prOpen.color
        }
    }

    public static func resolve(_ links: [ThreadLinkedPullRequestRecord]) -> ThreadPullRequestBadge? {
        let visible = links.filter { $0.source != "stack-dismissed" }
        guard !visible.isEmpty else { return nil }
        let overall = overallState(visible)
        let chains = max(1, visible.filter { $0.depth == 0 }.count)
        let kind: Kind = visible.count > 1 && chains == 1 ? .stack(layers: visible.count) : .pullRequest(others: visible.count - 1)
        let link = current(visible, chains: chains)
        let multiple: Bool
        switch kind {
        case .stack: multiple = true
        case .pullRequest(let others): multiple = others > 0
        }
        let state: PrState?
        let isDraft: Bool
        if multiple {
            state = overall == .draft ? .open : overall
            isDraft = overall == .draft
        } else {
            state = normalized(link.state)
            isDraft = isDraftLink(link) && state == .open
        }
        let label = switch kind {
        case .stack(let layers): "\(layers)"
        case .pullRequest(let others) where others > 0: "+\(others + 1)"
        case .pullRequest: "\(link.number)"
        }
        return ThreadPullRequestBadge(kind: kind, link: link, state: state, isDraft: isDraft, label: label)
    }

    private static func normalized(_ state: PrState?) -> PrState? { state == .draft ? .open : state }
    private static func isDraftLink(_ link: ThreadLinkedPullRequestRecord) -> Bool { link.isDraft || link.state == .draft }
    private static func isOpen(_ link: ThreadLinkedPullRequestRecord) -> Bool { normalized(link.state) ?? .open == .open }

    private static func overallState(_ links: [ThreadLinkedPullRequestRecord]) -> PrState {
        if links.allSatisfy({ normalized($0.state) == .open && isDraftLink($0) }) { return .draft }
        let states = links.map { normalized($0.state) ?? .open }
        if states.contains(.open) { return .open }
        return states.allSatisfy { $0 == .merged } ? .merged : .closed
    }

    private static func newest(_ links: [ThreadLinkedPullRequestRecord]) -> ThreadLinkedPullRequestRecord {
        links.dropFirst().reduce(links[0]) { ($1.updatedAtMs ?? 0) > ($0.updatedAtMs ?? 0) ? $1 : $0 }
    }

    private static func top(_ links: [ThreadLinkedPullRequestRecord]) -> ThreadLinkedPullRequestRecord {
        let depth = links.map(\.depth).max() ?? 0
        return newest(links.filter { $0.depth == depth })
    }

    private static func current(_ visible: [ThreadLinkedPullRequestRecord], chains: Int) -> ThreadLinkedPullRequestRecord {
        let open = visible.filter(isOpen)
        if open.count == 1 { return open[0] }
        if open.count > 1 { return top(open) }
        return chains == 1 ? top(visible) : newest(visible)
    }
}

/// The row's pull request badge with its route, shown only when a registered screen draws that route.
struct ThreadRowPullRequest {
    let badge: ThreadPullRequestBadge
    let route: GoatRoute

    static func resolve(
        for thread: ThreadSummary, links: [ThreadLinkedPullRequestRecord], canOpen: (GoatRouteName) -> Bool
    ) -> ThreadRowPullRequest? {
        guard let badge = ThreadPullRequestBadge.resolve(links) else { return nil }
        let route = badge.route(for: thread)
        return canOpen(route.name) ? ThreadRowPullRequest(badge: badge, route: route) : nil
    }
}
