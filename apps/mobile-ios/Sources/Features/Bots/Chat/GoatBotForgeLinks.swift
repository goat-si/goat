import Foundation

/// A pull request, merge request or issue a chat links to.
enum GoatBotForgeLink: Equatable {
    case pullRequest(host: String, repository: String)
    case issue(ForgeIssueRef)

    init?(_ url: URL) {
        guard ThreadGitPullRequestRouting.allowedExternalWebURL(url.absoluteString) != nil, let host = url.host else { return nil }
        if case .pullRequest(_, _, let repository, _, _, _, _)? = PullRequestLinkParser.route(
            fromURL: url.absoluteString, environmentId: "_", projectId: "_"
        ) {
            self = .pullRequest(host: host, repository: repository)
            return
        }
        let parts = url.pathComponents.filter { $0 != "/" }
        // GitHub and Forgejo: /owner/repo/issues/12. GitLab: /group/.../repo/-/issues/12, or work_items for the same page.
        let split: (repository: ArraySlice<String>, rest: ArraySlice<String>)
        if let dash = parts.firstIndex(of: "-") {
            split = (parts[..<dash], parts[(dash + 1)...])
        } else {
            split = (parts.prefix(2), parts.dropFirst(2))
        }
        let rest = Array(split.rest)
        guard split.repository.count >= 2, rest.count >= 2, rest[0] == "issues" || (parts.contains("-") && rest[0] == "work_items"),
              let number = Int(rest[1]), number > 0 else { return nil }
        self = .issue(ForgeIssueRef(host: host, repository: split.repository.joined(separator: "/"), number: number))
    }

    private var place: (host: String, repository: String) {
        switch self {
        case .pullRequest(let host, let repository): (host, repository)
        case .issue(let ref): (ref.host, ref.repository)
        }
    }

    /// The project whose repository the link names. The native screens read through a project's folder, so a link to any
    /// other repository belongs in the browser. The bot's own computer comes first.
    func project(in projects: [ForgeIssueProjectOption], preferring environmentID: String?) -> ForgeIssueProjectOption? {
        func same(_ left: String, _ right: String) -> Bool { left.caseInsensitiveCompare(right) == .orderedSame }
        let place = place
        let matching = projects.filter { same($0.host, place.host) && $0.repository.map { same($0, place.repository) } == true }
        return matching.first { $0.environmentId == environmentID } ?? matching.first
    }
}

/// An issue opened over the chat.
struct GoatBotIssueDestination: Identifiable, Equatable {
    let project: ForgeIssueProjectOption
    let issue: ForgeIssueRef
    var id: String { project.id + "#" + issue.storageKey }
}

/// Where a link to a pull request or an issue opens in the app.
enum GoatBotForgeDestination: Equatable {
    case route(GoatRoute)
    case issue(GoatBotIssueDestination)

    static func resolve(_ url: URL, projects: [ForgeIssueProjectOption], preferring environmentID: String?) -> GoatBotForgeDestination? {
        guard let link = GoatBotForgeLink(url), let project = link.project(in: projects, preferring: environmentID) else { return nil }
        switch link {
        case .issue(let ref):
            return .issue(GoatBotIssueDestination(project: project, issue: ref))
        case .pullRequest:
            return PullRequestLinkParser.route(
                fromURL: url.absoluteString, environmentId: project.environmentId, projectId: project.projectId
            ).map(GoatBotForgeDestination.route)
        }
    }
}

extension GoatBotFullViewModel {
    /// Opens a file a bot's message names, in the bot's own folder.
    var feedFileOpener: (@MainActor @Sendable (String, Int?) -> Void)? {
        guard let machine = bot?.machineID, !machine.isEmpty, let chatID, !chatID.isEmpty else { return nil }
        return navigation.fileOpener(GoatThreadRef(environmentId: machine, threadId: chatID))
    }

    /// Opens a link from a message: a thread, then a pull request or issue the app can show, then the browser.
    /// False for a link the app never opens.
    @discardableResult
    func openChatLink(_ url: URL) -> Bool {
        switch ThreadInlineMarkdownRenderer.resolveOpenURL(url, handler: { self.navigation.openThread($0) }) {
        case .handledInternally: return true
        case .discarded: return false
        case .fallbackToSystemURL:
            if !navigation.openForgeLink(url) { navigation.openURL(url) }
            return true
        }
    }
}
