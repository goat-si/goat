import SwiftUI

/// Links to a place in the app (`goat2://threads/<machine>/<thread>`). A message can come from an agent or another person, so only
/// what the shared classifier calls a place in the app opens. Pairing, sign-in, approvals and prepared actions do not.
enum GoatAppLink {
    private static let schemes: Set<String> = ["goat2", "goat"]

    static func isAppLink(_ url: URL) -> Bool { url.scheme.map { schemes.contains($0.lowercased()) } ?? false }

    /// Nil for a link that names no place in the app or one a message must not lead to.
    static func destination(of url: URL) -> GoatDeepLink? {
        guard isAppLink(url), case .context = RustRichMarkdownBridge.classifyMarkdownLink(url.absoluteString),
              let link = GoatDeepLink.parse(url) else { return nil }
        // The classifier already refuses the links that end in a pairing. This holds if the two ever disagree.
        if case .route(.pair) = link { return nil }
        return link
    }
}

extension WorkspaceViewModel {
    /// Opens a link from a message or a page: a place in the app, a pull request, an issue, or the browser. False leaves the link
    /// to the system. An app link never goes there, since the system would open it without the check.
    func openLink(_ url: URL, context: InAppWebLinkContext?, openExternal: (URL) -> Void) -> Bool {
        guard GoatAppLink.isAppLink(url) else { return openWebLink(url, context: context, openExternal: openExternal) }
        openAppLink(url)
        return true
    }

    /// Opens a link to a place in the app inside this app. A development build registers another scheme, and the system would
    /// hand the link to whichever GOAT app owns it.
    @discardableResult
    func openAppLink(_ url: URL) -> Bool {
        guard let link = GoatAppLink.destination(of: url) else { return false }
        guard GoatDeepLink.namesMachine(url) else { return show(link) }
        // A copied thread link names its computer by another id than the app does.
        Task { @MainActor [weak self] in
            guard let self else { return }
            _ = self.show(await link.resolvingPushMachine(with: self.client))
        }
        return true
    }

    private func show(_ link: GoatDeepLink) -> Bool {
        // Back returns to the page with the link.
        if case .detail(.thread(.existing(let ref))) = link { return navigator.openLinkedThread(ref) }
        return navigator.aboveLocalSheets { $0.open(link) }
    }
}

extension GoatNavigator {
    /// The page of an issue a link names, when the computer has the project whose folder it is read through.
    func issueRoute(
        _ issue: ForgeIssueRef, environmentID: String, projectID: String? = nil, workspaceRoot: String, threadID: String? = nil,
        url: URL? = nil, projects: [ForgeIssueProjectOption]
    ) -> GoatRoute? {
        let here = projects.filter { $0.environmentId == environmentID }
        // A thread in a worktree has another folder than its project.
        guard let project = here.first(where: { $0.projectId == projectID }) ?? here.first(where: { $0.workspaceRoot == workspaceRoot }) else { return nil }
        let route = GoatRoute.issueDetail(
            environmentID: environmentID, projectID: project.projectId, host: issue.host, repository: issue.repository,
            number: issue.number, navigationURL: url?.absoluteString, threadID: threadID
        )
        return registry.canDraw(route) ? route : nil
    }

    /// False when the issue has no page here. The screen then shows it in a sheet of its own.
    func openIssue(
        _ issue: ForgeIssueRef, environmentID: String, projectID: String? = nil, workspaceRoot: String, threadID: String? = nil,
        url: URL? = nil, projects: [ForgeIssueProjectOption]
    ) -> Bool {
        guard let route = issueRoute(
            issue, environmentID: environmentID, projectID: projectID, workspaceRoot: workspaceRoot, threadID: threadID, url: url, projects: projects
        ) else { return false }
        return aboveLocalSheets { $0.navigate(route) }
    }
}

/// Lets a screen open the links in its text first, then the app's shared opener, and the system last.
struct GoatLinkInterceptor: ViewModifier {
    @Environment(\.goatOpenWebLink) private var openWebLink
    let context: InAppWebLinkContext?
    let open: @MainActor (URL) -> Bool

    func body(content: Content) -> some View {
        content.environment(\.openURL, OpenURLAction { url in
            MainActor.assumeIsolated { open(url) || openWebLink?(url, context) == true } ? .handled : .systemAction
        })
    }
}

extension View {
    /// Pull request, issue, localhost and app links in this content open where they belong.
    func opensLinksInApp(from context: InAppWebLinkContext? = nil) -> some View {
        modifier(GoatLinkInterceptor(context: context, open: { _ in false }))
    }
}
