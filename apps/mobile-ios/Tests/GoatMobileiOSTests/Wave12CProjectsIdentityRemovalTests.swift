import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class Wave12CProjectsIdentityRemovalTests: XCTestCase {
    func testRepositoryURLIdentity() {
        XCTAssertEqual(repositoryCanonicalKey(from: "https://github.com/Acme/Other.git"), "github.com/acme/other")
        XCTAssertEqual(repositoryCanonicalKey(from: "git@github.com:Acme/Other.git"), "github.com/acme/other")
    }

    func testCheckoutRemovalUsesMemberSubset() async {
        var group = sampleGroup(id: "g", title: "App", root: "/one", environmentID: "e1")
        group.members.append(ManagedProjectMember(projectId: "p2", environmentId: "e2", environmentLabel: "Laptop", title: "App", workspaceRoot: "/two", isOnline: true))
        group.groupMemberCount = 2
        let client = RecProjects(projects: [group])
        let vm = ProjectsManagerViewModel(client: client)
        await vm.refresh()
        vm.requestCheckoutRemoval(groupID: "g", member: group.members[1], threads: [])
        XCTAssertEqual(vm.removalConfirmation?.title, "Remove checkout")
        XCTAssertTrue(vm.removalConfirmation?.message.contains("Path: /two") == true)
        XCTAssertTrue(vm.removalConfirmation?.message.contains("Other entries") == true)
        await vm.confirmRemoval()
        let calls = await client.removedMembers
        XCTAssertEqual(calls, [[group.members[1]]])
        XCTAssertEqual(vm.projects.first?.members, [group.members[0]])
    }

    func testDifferentIdentityStillClonesToRequestedDestination() async {
        let existing = sampleGroup(id: "old", title: "Old", root: "/src/app", environmentID: "env", archived: true, canonical: "github.com/acme/old")
        let environment = AddProjectEnvironment(id: "env", label: "Mac", isConnected: true, canOperate: true, canWriteSourceControl: true)
        let client = RecProjects(projects: [existing], environments: [environment])
        let vm = ProjectsManagerViewModel(client: client)
        await vm.refresh()
        let remote = "https://github.com/acme/new.git"
        await vm.cloneRepository(environmentID: "env", remoteURL: remote, destinationPath: "/src/app", repositoryCanonicalKey: repositoryCanonicalKey(from: remote))
        let destinations = await client.cloneDestinations
        let archived = await client.archived
        XCTAssertEqual(destinations, ["/src/app"])
        XCTAssertTrue(archived.isEmpty)
    }
}
