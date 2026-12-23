import SwiftUI

extension GoatAppDestinations {
    /// One issue as its own page. The computer reads it through the project's folder, so a project it no longer has draws
    /// nothing and its link opens in the browser.
    static func registerIssueDetail(into registry: GoatDestinationRegistry, workspace: WorkspaceViewModel) {
        registry.registerPartial(.issueDetail) { [weak workspace] route in
            guard case .issueDetail(let environmentID, let projectID, let host, let repository, let number, let link, let threadID) = route,
                  let client = workspace?.client as? any ForgeIssuesClientProtocol,
                  let project = client.availableIssueProjects().first(where: { $0.environmentId == environmentID && $0.projectId == projectID })
            else { return nil }
            return AnyView(ForgeIssueDetailView(
                environmentID: environmentID, cwd: project.workspaceRoot,
                issueRef: ForgeIssueRef(host: host, repository: repository, number: number), threadID: threadID, client: client,
                onOpenPullRequest: { [weak workspace] in _ = workspace?.navigator.navigate($0) },
                onOpenIssue: { [weak workspace] issue, folder in
                    workspace?.navigator.openIssue(
                        issue, environmentID: environmentID, workspaceRoot: folder, threadID: threadID, projects: client.availableIssueProjects()
                    ) ?? false
                },
                webURL: link.flatMap(ThreadGitPullRequestRouting.allowedExternalWebURL)
            ))
        }
    }
}
