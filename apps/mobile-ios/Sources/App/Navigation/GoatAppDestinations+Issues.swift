import SwiftUI

extension GoatAppDestinations {
    /// One issue as its own page. The computer reads it through the project's folder, so a project it no longer has draws
    /// nothing and its link opens in the browser.
    static func registerIssueDetail(into registry: GoatDestinationRegistry, workspace: WorkspaceViewModel) {
        registry.registerPartial(.issueDetail) { [weak workspace] route in
            guard case .issueDetail(let environmentID, let projectID, let host, let repository, let number, _) = route,
                  let client = workspace?.client as? any ForgeIssuesClientProtocol,
                  let project = client.availableIssueProjects().first(where: { $0.environmentId == environmentID && $0.projectId == projectID })
            else { return nil }
            return AnyView(ForgeIssueDetailView(
                environmentID: environmentID, cwd: project.workspaceRoot,
                issueRef: ForgeIssueRef(host: host, repository: repository, number: number), client: client
            ))
        }
    }
}
