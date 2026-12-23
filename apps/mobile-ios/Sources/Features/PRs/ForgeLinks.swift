import CryptoKit
import Foundation
import SwiftUI

/// A pull request or issue a web link names. Follows parse_pull_request_url and parse_issue_url (prs/links.rs).
struct ForgeLink: Equatable {
    enum Kind { case pullRequest, issue }

    let kind: Kind
    /// Lower case, with a port when the link has one.
    let host: String
    let repository: String
    let number: Int
    /// What follows the number, such as files or commits.
    let trailing: [String]

    init?(_ raw: String) {
        guard let parts = URLComponents(string: raw.trimmingCharacters(in: .whitespacesAndNewlines)),
              ["http", "https"].contains(parts.scheme?.lowercased() ?? ""), parts.user == nil, parts.password == nil,
              let name = parts.host?.lowercased(), !name.isEmpty else { return nil }
        let segments = parts.path.split(separator: "/").map(String.init)
        guard segments.count >= 4 else { return nil }

        func page(scoped: Set<String>, plain: Set<String>) -> (repositoryEnd: Int, number: Int)? {
            if let dash = segments.indices.first(where: {
                $0 >= 2 && $0 + 2 < segments.count && segments[$0] == "-" && scoped.contains(segments[$0 + 1])
            }) { return (dash, dash + 2) }
            guard let at = segments.indices.first(where: { $0 >= 2 && $0 + 1 < segments.count && plain.contains(segments[$0]) }) else { return nil }
            return (at, at + 1)
        }
        let pullRequest = page(scoped: ["merge_requests"], plain: ["pull", "pulls", "merge_requests", "pull-requests"])
        guard let found = pullRequest ?? page(scoped: ["issues", "work_items"], plain: ["issues"]) else { return nil }
        let owner = segments[..<found.repositoryEnd]
        // Only GitLab nests groups. Elsewhere a longer path is a file inside the repository.
        if ["github.com", "bitbucket.org"].contains(name), owner.count != 2 { return nil }
        guard !owner.contains("."), !owner.contains(".."),
              let number = UInt32(segments[found.number]), number > 0 else { return nil }
        kind = pullRequest == nil ? .issue : .pullRequest
        host = parts.port.map { "\(name):\($0)" } ?? name
        repository = owner.joined(separator: "/")
        self.number = Int(number)
        trailing = Array(segments[(found.number + 1)...])
    }
}

/// The part of a pull request a link names (packages/shared/src/pullRequestAnchor.ts).
enum PullRequestLinkAnchor: Equatable {
    case files
    case diff(digest: String)
    case checks
    case commits
    case activity
    case timeline(String)

    init?(_ raw: String?) {
        guard let raw, let link = ForgeLink(raw), link.kind == .pullRequest else { return nil }
        let fragment = Self.fragment(of: raw)
        if let digest = Self.firstMatch(#"^diff-([a-f0-9]+)(?:[LR]\d+(?:-[LR]\d+)?)?$"#, in: fragment)
            ?? Self.firstMatch(#"^([a-f0-9]{40})(?:_\d+_\d+)?$"#, in: fragment) {
            self = .diff(digest: digest.lowercased())
        } else if Self.isTimeline(fragment) {
            self = .timeline(Self.normalized(fragment))
        } else if fragment.lowercased() == "timeline" {
            self = .activity
        } else if fragment.lowercased() == "commits" {
            self = .commits
        } else {
            let rest = Array(link.trailing.dropFirst())
            switch link.trailing.first?.lowercased() {
            case "files", "changes", "diffs", "diff": self = .files
            case "commits" where rest.isEmpty: self = .commits
            case "commits": self = .files
            case "checks" where rest.isEmpty, "pipelines" where rest.isEmpty: self = .checks
            default: return nil
            }
        }
    }

    var tab: PullRequestDetailTab {
        switch self {
        case .files, .diff, .checks: .overview
        case .commits, .activity, .timeline: .activity
        }
    }

    private static func fragment(of url: String) -> String { URLComponents(string: url)?.fragment ?? "" }

    private static func firstMatch(_ pattern: String, in text: String) -> String? {
        guard let regex = try? NSRegularExpression(pattern: pattern, options: .caseInsensitive),
              let match = regex.firstMatch(in: text, range: NSRange(text.startIndex..., in: text)),
              let range = Range(match.range(at: 1), in: text) else { return nil }
        return String(text[range])
    }

    private static func isTimeline(_ fragment: String) -> Bool {
        fragment.range(
            of: #"^(?:(?:issuecomment-|pullrequestreview-|discussion_r|r|commitcomment-|event-|note_|comment-)\d+|discussion-diff-\d+(?:[LR]\d+(?:-[LR]\d+)?)?)$"#,
            options: [.regularExpression, .caseInsensitive]
        ) != nil
    }

    /// The short spellings of a line comment all mean the same comment.
    private static func normalized(_ fragment: String) -> String {
        firstMatch(#"^(?:r|discussion-diff-)(\d+)(?:[LR]\d+(?:-[LR]\d+)?)?$"#, in: fragment).map { "discussion_r\($0)" } ?? fragment
    }

    static func names(_ anchor: String, _ url: String?) -> Bool { url.map { normalized(fragment(of: $0)) == anchor } ?? false }

    /// GitHub names a file by a hash of its path, which was MD5 before SHA-256. GitLab uses SHA-1.
    static func digest(_ digest: String, names path: String) -> Bool {
        let data = Data(path.utf8)
        let bytes: [UInt8] = switch digest.count {
        case 32: Array(Insecure.MD5.hash(data: data))
        case 40: Array(Insecure.SHA1.hash(data: data))
        default: Array(SHA256.hash(data: data))
        }
        return bytes.map { String(format: "%02x", $0) }.joined() == digest
    }
}

/// Where a link was tapped, so another pull request or issue can open for the right project.
struct ForgeLinkContext {
    let environmentID: String
    let projectID: String?
    let host: String?
    /// The thread the screen came from. A peer computer loads pull requests through it.
    var threadID: String?
    let projects: [ForgeIssueProjectOption]

    enum Destination: Equatable {
        case pullRequest(GoatRoute)
        case issue(ForgeIssueLink)
    }

    /// Nil for links the app cannot show. Those open in the browser.
    func destination(for url: URL) -> Destination? {
        guard let link = ForgeLink(url.absoluteString) else { return nil }
        let local = projects.filter { $0.environmentId == environmentID }
        let own = local.first { $0.host.lowercased() == link.host && $0.repository?.lowercased() == link.repository.lowercased() }
        let current = local.first { $0.projectId == projectID }
        // A repository without a project of its own borrows this one on the same forge, as React Native does.
        let borrows = (host ?? current?.host)?.lowercased() == link.host
        switch link.kind {
        case .pullRequest:
            guard let project = own?.projectId ?? (borrows ? projectID : nil),
                  let route = PullRequestLinkParser.route(
                      fromURL: url.absoluteString, environmentId: environmentID, projectId: project,
                      threadId: project == projectID ? threadID : nil
                  )
            else { return nil }
            return .pullRequest(route)
        case .issue:
            guard let project = own ?? (borrows ? current : nil) else { return nil }
            return .issue(ForgeIssueLink(
                environmentID: environmentID, cwd: project.workspaceRoot,
                ref: ForgeIssueRef(host: link.host, repository: link.repository, number: link.number)
            ))
        }
    }
}

struct ForgeIssueLink: Identifiable, Equatable, Hashable {
    let environmentID: String
    let cwd: String
    let ref: ForgeIssueRef
    var id: String { "\(environmentID)|\(ref.storageKey)" }
}

extension View {
    /// Offers every tapped link to open first. The links it returns false for go to the app's shared opener.
    func interceptsLinks(from context: InAppWebLinkContext? = nil, _ open: @escaping @MainActor (URL) -> Bool) -> some View {
        modifier(GoatLinkInterceptor(context: context, open: open))
    }

    func opensForgeLinks(from target: GoatPullRequestTarget, coordinator: PullRequestCoordinatorStore) -> some View {
        modifier(PullRequestForgeLinks(target: target, client: coordinator.underlyingClient as? any ForgeIssuesClientProtocol))
    }
}

/// Opens links in pull request text. Pull requests and issues go to their screens. An issue without one opens in a sheet.
private struct PullRequestForgeLinks: ViewModifier {
    @Environment(\.goatPalette) private var palette
    @Environment(GoatNavigator.self) private var navigator: GoatNavigator?
    @State private var issue: ForgeIssueLink?
    let target: GoatPullRequestTarget
    let client: (any ForgeIssuesClientProtocol)?

    func body(content: Content) -> some View {
        content
            .interceptsLinks(
                from: InAppWebLinkContext(environmentID: target.environmentId, projectID: target.projectId, threadID: target.threadId), open
            )
            .sheet(item: $issue) { link in
                if let client {
                    ForgeIssueLinkSheet(link: link, client: client) { route in
                        issue = nil
                        navigator?.navigate(route)
                    }
                    .environment(\.goatPalette, palette)
                }
            }
    }

    private func open(_ url: URL) -> Bool {
        guard SettingsPreferences.app.document.resolvedPullRequestLinksOpenInApp else { return false }
        let context = ForgeLinkContext(
            environmentID: target.environmentId, projectID: target.projectId, host: target.host, threadID: target.threadId,
            projects: client?.availableIssueProjects() ?? []
        )
        switch context.destination(for: url) {
        case .pullRequest(let route):
            guard ThreadGitPullRequestRouting.canOpen(route: route, navigator: navigator) else { return false }
            navigator?.navigate(route)
            return true
        case .issue(let link):
            guard client != nil else { return false }
            let opened = navigator?.openIssue(
                link.ref, environmentID: link.environmentID, workspaceRoot: link.cwd, threadID: target.threadId, url: url, projects: context.projects
            )
            if opened != true { issue = link }
            return true
        case nil:
            return false
        }
    }
}

private struct ForgeIssueLinkSheet: View {
    @Environment(\.locale) private var locale
    @Environment(\.dismiss) private var dismiss
    let link: ForgeIssueLink
    let client: any ForgeIssuesClientProtocol
    let onOpenPullRequest: (GoatRoute) -> Void

    var body: some View {
        NavigationStack {
            ForgeIssueDetailView(
                environmentID: link.environmentID, cwd: link.cwd, issueRef: link.ref, client: client, onOpenPullRequest: onOpenPullRequest
            )
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(GoatL10n.string(.actionDone, locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))) { dismiss() }
                }
            }
        }
    }
}

// MARK: - Showing the linked part of a pull request

struct PullRequestLinkState {
    static let filesID = "pr-overview-files"
    static let checksID = "pr-overview-checks"
    static func fileID(_ path: String) -> String { "pr-overview-file:\(path)" }

    let anchor: PullRequestLinkAnchor?
    /// The row to scroll to. Set once, when the content it names has loaded.
    var scrollID: String?
    var isResolved = false
    /// A linked comment shows even when bots or resolved discussions are hidden, until the person changes the filter.
    var showsAllActivity: Bool

    init(url: String?) {
        anchor = PullRequestLinkAnchor(url)
        if case .timeline = anchor { showsAllActivity = true } else { showsAllActivity = false }
    }
}

extension PullRequestDetailViewModel {
    func resolveLink() {
        guard !link.isResolved, let anchor = link.anchor, detail != nil else { return }
        switch anchor {
        case .files:
            link.scrollID = PullRequestLinkState.filesID
        case .diff(let digest):
            let path = visibleDiffFiles.first { PullRequestLinkAnchor.digest(digest, names: $0.summary.path) }?.summary.path
            link.scrollID = path.map(PullRequestLinkState.fileID) ?? PullRequestLinkState.filesID
        case .checks:
            link.scrollID = PullRequestLinkState.checksID
        case .timeline(let name):
            guard let activity else { return }
            link.scrollID = activity.rowID(named: name)
        case .commits, .activity:
            break
        }
        link.isResolved = true
    }
}

extension PullRequestActivityRecord {
    /// A comment has its own row and a line comment sits in its discussion. A review without text shows only through the
    /// line comments it posted.
    func rowID(named anchor: String) -> String? {
        if let comment = comments.first(where: { PullRequestLinkAnchor.names(anchor, $0.url) }) {
            return PullRequestTimelineRow.comment(comment).id
        }
        if let discussion = discussions.first(where: { $0.linkURLs.contains { PullRequestLinkAnchor.names(anchor, $0) } }) {
            return PullRequestTimelineRow.discussion(discussion).id
        }
        return nil
    }
}

struct PullRequestLinkScroll: ViewModifier {
    let viewModel: PullRequestDetailViewModel
    let proxy: ScrollViewProxy

    func body(content: Content) -> some View {
        content.task(id: viewModel.link.scrollID) {
            guard let id = viewModel.link.scrollID else { return }
            // The rows of the loaded content need one layout pass first.
            await Task.yield()
            guard !Task.isCancelled else { return }
            proxy.scrollTo(id, anchor: .top)
            viewModel.link.scrollID = nil
        }
    }
}
