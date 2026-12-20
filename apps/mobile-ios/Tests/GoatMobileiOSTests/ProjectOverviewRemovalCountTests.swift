import Testing
@testable import GoatMobileiOSCore

/// P15C-08. The live client removes a project with force, so the host deletes its threads first. A Project overview
/// mounted without real thread counts must ask RN's unknown-count question, never claim there are no threads
/// (packages/client-runtime/src/state/projectRemoval.ts:15-31,61-63: null means unknown).
@MainActor
@Suite("Project overview removal count")
struct ProjectOverviewRemovalCountTests {
    @Test func anOverviewWithoutThreadCountsTreatsTheCountAsUnknown() {
        let model = ProjectsManagerViewModel(client: PreviewProjectsManagerClient(), now: { 0 })
        let view = ProjectOverviewView(viewModel: model, groupID: "grp-goat")
        #expect(view.unloadedThreadCount == .unknown)

        let member = ManagedProjectMember(projectId: "p", environmentId: "env", title: "goat", workspaceRoot: "/src/goat", isOnline: true)
        let plan = planProjectRemoval(members: [member], groupMemberCount: 1, hasOtherMembers: false, displayName: "goat",
                                      threads: view.threads, unloadedThreadCount: view.unloadedThreadCount)
        #expect(plan.confirmationMessage.hasPrefix("Remove project \"goat\" and delete its threads?"))
        #expect(plan.confirmationMessage.contains("Those threads and any archived threads are deleted from GOAT. Provider sessions are kept."))
    }
}
