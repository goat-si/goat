import SwiftUI

/// A web link to a pull request, a merge request or an issue.
enum ThreadForgeLink: Equatable, Sendable {
    case changeRequest(host: String, repository: String, url: String)
    case issue(ForgeIssueRef)

    init?(_ url: URL) {
        guard ThreadGitPullRequestRouting.allowedExternalWebURL(url.absoluteString) != nil, let host = url.host?.lowercased() else { return nil }
        if let parsed = ThreadGitPullRequestRouting.parseChangeRequestURL(url.absoluteString) {
            self = .changeRequest(host: host, repository: parsed.repository, url: url.absoluteString)
        } else if let issue = Self.issue(url, host: host) {
            self = .issue(issue)
        } else {
            return nil
        }
    }

    var host: String {
        switch self {
        case .changeRequest(let host, _, _): host
        case .issue(let issue): issue.host
        }
    }

    var repository: String {
        switch self {
        case .changeRequest(_, let repository, _): repository
        case .issue(let issue): issue.repository
        }
    }

    /// `/owner/repo/issues/12` on GitHub or GitHub Enterprise, the only issues a host reads
    /// (`resolveIssuePreviewTarget`, apps/web/src/components/issue/IssueLinkPreview.tsx).
    private static func issue(_ url: URL, host: String) -> ForgeIssueRef? {
        let parts = url.pathComponents.filter { $0 != "/" }
        guard url.scheme?.lowercased() == "https", isGitHub(host), parts.count == 4, parts[2] == "issues",
              parts[3].allSatisfy({ $0.isASCII && $0.isNumber }), let number = UInt32(parts[3]), number > 0,
              parts.prefix(2).allSatisfy({ $0 != "." && $0 != ".." && $0.range(of: "^[A-Za-z0-9_.-]+$", options: .regularExpression) != nil })
        else { return nil }
        return ForgeIssueRef(host: host, repository: "\(parts[0])/\(parts[1])", number: Int(number))
    }

    /// The phone knows a project's host and not its provider, so an Enterprise host is told by its name.
    private static func isGitHub(_ host: String) -> Bool {
        host == "github.com" || host.split(separator: ".").dropLast().contains { $0.hasPrefix("github") || $0 == "ghe" }
    }
}

/// An issue to show over the thread.
struct ThreadForgeIssueTarget: Identifiable, Equatable, Sendable {
    let environmentID: String
    let threadID: String
    let workspaceRoot: String
    let issue: ForgeIssueRef
    let url: URL
    var id: String { url.absoluteString }
}

enum ThreadForgeDestination: Equatable, Sendable {
    case changeRequest(projectID: String, url: String)
    case issue(ThreadForgeIssueTarget)
}

/// Where the links of one thread open. Nil sends the link to the browser.
struct ThreadForgeLinkRouting: Sendable {
    var environmentID: String
    var threadID: String
    var threadProjectID: String?
    var workspaceRoot: String?
    var projects: [ForgeIssueProjectOption]

    /// The project of the link's own repository, else one on the link's host, which lends its sign-in. The thread's project
    /// goes first (`resolveChangeRequestLinkTarget`, packages/goat2-client/runtime/changeRequestLinks.ts).
    func destination(for url: URL) -> ThreadForgeDestination? {
        guard let link = ThreadForgeLink(url) else { return nil }
        let here = projects.filter { $0.environmentId == environmentID }
        let ordered = here.filter { $0.projectId == threadProjectID } + here.filter { $0.projectId != threadProjectID }
        let onHost = ordered.filter { $0.repository != nil && Self.hostName($0.host) == link.host }
        let own = onHost.first { $0.repository?.lowercased() == link.repository.lowercased() }
        // A project whose repository the phone does not know can still be the right one. The thread's own is worth a try, as
        // View PR in the header does.
        let unknown = ordered.first { $0.projectId == threadProjectID && $0.repository == nil }
        if let project = own ?? onHost.first ?? unknown {
            return destination(link, url: url, projectID: project.projectId, workspaceRoot: project.workspaceRoot)
        }
        // A machine behind a hub lists no projects here.
        guard here.isEmpty, let threadProjectID, !threadProjectID.isEmpty else { return nil }
        return destination(link, url: url, projectID: threadProjectID, workspaceRoot: workspaceRoot)
    }

    private func destination(_ link: ThreadForgeLink, url: URL, projectID: String, workspaceRoot: String?) -> ThreadForgeDestination? {
        switch link {
        case .changeRequest(_, _, let raw):
            return .changeRequest(projectID: projectID, url: raw)
        case .issue(let issue):
            guard let workspaceRoot, !workspaceRoot.isEmpty else { return nil }
            return .issue(ThreadForgeIssueTarget(
                environmentID: environmentID, threadID: threadID, workspaceRoot: workspaceRoot, issue: issue, url: url
            ))
        }
    }

    private static func hostName(_ value: String) -> String {
        String(value.lowercased().split(separator: ":").first ?? "")
    }
}

/// `pullRequestLinksOpenInApp` (packages/contracts/src/settings.ts), on unless it was turned off.
enum ThreadForgeLinkPreference {
    static let key = "pullRequestLinksOpenInApp"

    static func opensInApp(_ storage: any SettingsPreferenceStorage = UserDefaultsPreferenceStorage()) -> Bool {
        guard let data = storage.loadData(),
              let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else { return true }
        return object[key] as? Bool ?? true
    }
}

/// Opens the thread's pull request and issue links in the app, and its `localhost` links on the thread's computer: in messages,
/// pull request updates, work rows and cards. All of them open links through `openURL`.
struct ThreadForgeLinksModifier: ViewModifier {
    let viewModel: ThreadDetailViewModel
    let destinations: ThreadChromeDestinations
    let projectID: String?
    @Environment(\.openURL) private var openURL
    @Environment(\.goatOpenWebLink) private var openWebLink
    @Environment(\.goatPalette) private var palette
    @Environment(GoatNavigator.self) private var navigator: GoatNavigator?
    @State private var issue: ThreadForgeIssueTarget?

    func body(content: Content) -> some View {
        let open: @MainActor @Sendable (URL) -> Bool = { url in
            if ThreadLoopbackLink.isLoopback(url) { return openLoopback(url) }
            return Self.open(
                url, viewModel: viewModel, destinations: destinations, projectID: projectID,
                openExternal: { openURL($0) }, showIssue: { if !openIssuePage($0) { issue = $0 } }
            )
        }
        content
            .environment(\.threadMachineName, viewModel.openMachineName)
            .environment(\.openURL, OpenURLAction { url in
                // What the thread has no answer for goes to the shared opener: links into the app, other forges, localhost.
                if open(url) || openWebLink?(url, webLinkContext) == true { return .handled }
                return .systemAction
            })
            // Outside the handler above: "Open in browser" on the issue leaves the app.
            .sheet(item: $issue) { target in
                if let client = viewModel.client as? any ForgeIssuesClientProtocol {
                    ThreadForgeIssueSheet(target: target, client: client).environment(\.goatPalette, palette)
                }
            }
    }

    private var webLinkContext: InAppWebLinkContext {
        InAppWebLinkContext(environmentID: viewModel.resolvedComposerEnvironmentID, projectID: projectID, threadID: viewModel.threadID)
    }

    /// The issue as its own page. A computer behind another one has no project here, and its issue opens in the sheet.
    private func openIssuePage(_ target: ThreadForgeIssueTarget) -> Bool {
        let projects = (viewModel.client as? any ForgeIssuesClientProtocol)?.availableIssueProjects() ?? []
        return navigator?.openIssue(
            target.issue, environmentID: target.environmentID, workspaceRoot: target.workspaceRoot, threadID: target.threadID, url: target.url,
            projects: projects
        ) ?? false
    }

    /// A server on the thread's computer. Without a direct address the page can open in the computer's own browser.
    private func openLoopback(_ url: URL) -> Bool {
        let live = ThreadDetailViewModel.readyLiveClient(viewModel.client)
        let endpoints = live?.directEndpoints(threadID: viewModel.threadID, machineID: viewModel.machineID) ?? []
        if let moved = ThreadLoopbackLink.url(url, onDirect: endpoints) {
            openURL(moved)
            return true
        }
        guard destinations.available.contains(.openBrowser) else { return false }
        return destinations.perform(.openBrowser)
    }

    static func open(
        _ url: URL, viewModel: ThreadDetailViewModel, destinations: ThreadChromeDestinations, projectID: String?,
        opensInApp: Bool = ThreadForgeLinkPreference.opensInApp(),
        openExternal: @escaping (URL) -> Void, showIssue: (ThreadForgeIssueTarget) -> Void
    ) -> Bool {
        guard opensInApp, ThreadForgeLink(url) != nil else { return false }
        let issues = viewModel.client as? any ForgeIssuesClientProtocol
        let routing = ThreadForgeLinkRouting(
            environmentID: viewModel.resolvedComposerEnvironmentID, threadID: viewModel.threadID, threadProjectID: projectID,
            workspaceRoot: viewModel.resolvedWorkspaceRoot, projects: issues?.availableIssueProjects() ?? []
        )
        switch routing.destination(for: url) {
        case .changeRequest(let projectID, let raw)?:
            viewModel.requestKeyboardDismissal()
            return destinations.openChangeRequestWithFallback?(raw, projectID, openExternal) ?? false
        case .issue(let target)?:
            guard issues != nil else { return false }
            viewModel.requestKeyboardDismissal()
            showIssue(target)
            return true
        case nil:
            return false
        }
    }
}

private struct ThreadForgeIssueSheet: View {
    let target: ThreadForgeIssueTarget
    let client: any ForgeIssuesClientProtocol
    @Environment(\.dismiss) private var dismiss
    @Environment(\.openURL) private var openURL
    @Environment(\.locale) private var locale

    var body: some View {
        let locale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        NavigationStack {
            ForgeIssueDetailView(
                environmentID: target.environmentID, cwd: target.workspaceRoot, issueRef: target.issue,
                threadID: target.threadID, client: client
            )
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(GoatL10n.string(.actionClose, locale: locale)) { dismiss() }
                }
                // The issue's own menu has this only after the issue loaded.
                ToolbarItem(placement: .confirmationAction) {
                    Button { openURL(target.url) } label: { Image(systemName: "safari") }
                        .accessibilityLabel(ForgeIssuesL10n.openExternal(locale: locale))
                }
            }
        }
    }
}
