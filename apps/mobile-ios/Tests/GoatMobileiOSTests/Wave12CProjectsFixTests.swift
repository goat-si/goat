import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class Wave12CProjectsFixTests: XCTestCase {
    func testClonePassesDestinationToClient() async {
        let env = AddProjectEnvironment(id: "env", label: "Mac", isConnected: true, canOperate: true, canWriteSourceControl: true)
        let client = RecProjects(projects: [], environments: [env])
        let vm = ProjectsManagerViewModel(client: client)
        await vm.refresh()
        await vm.cloneRepository(environmentID: "env", remoteURL: "https://example.org/a.git", destinationPath: "/src/custom", repositoryCanonicalKey: "repo")
        let destinations = await client.cloneDestinations
        XCTAssertEqual(destinations, ["/src/custom"])
    }
}
