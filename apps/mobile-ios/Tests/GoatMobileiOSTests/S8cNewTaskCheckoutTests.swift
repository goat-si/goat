import XCTest
@testable import GoatMobileiOSCore

final class S8cNewTaskCheckoutTests: XCTestCase {
    func testRefreshReusesCurrentAndRemotePrefix() async throws {
        let client = PreviewGoatCoreClient()
        let project = NewTaskProjectOption(id: "p", environmentId: "e", title: "p", workspaceRoot: "/p")
        client.setNewTaskBranches([NewTaskBranchRef(name: "topic/a", upstreamRef: "refs/remotes/team/origin/topic/a", current: true, worktreePath: "/old")], cwd: "/p")
        let result = try await checkoutNewTaskBranch(branch: .init(name: "team/origin/topic/a", isRemote: true, remoteName: "team/origin"), project: project, workspaceMode: .local, canWriteSourceControl: { true }, client: client)
        XCTAssertEqual(result?.name, "topic/a")
        XCTAssertNil(result?.worktreePath)
        XCTAssertEqual(client.newTaskBranchReads, ["/p|topic/a|local|-|true"])
        XCTAssertTrue(client.switchedNewTaskBranches.isEmpty)
    }

    func testDeniedWriteDoesNotRead() async throws {
        let client = PreviewGoatCoreClient()
        let project = NewTaskProjectOption(id: "p", environmentId: "e", title: "p", workspaceRoot: "/p")
        let result = try await checkoutNewTaskBranch(branch: .init(name: "next"), project: project, workspaceMode: .local, canWriteSourceControl: { false }, client: client)
        XCTAssertNil(result)
        XCTAssertTrue(client.newTaskBranchReads.isEmpty)
    }
    func testPageTwoAndUpstreamMismatchSwitch() async throws {
        let client = PreviewGoatCoreClient()
        let project = NewTaskProjectOption(id: "p", environmentId: "e", title: "p", workspaceRoot: "/p")
        client.setNewTaskBranchPageSize(1)
        client.setNewTaskBranches([.init(name: "xmain"), .init(name: "main", upstreamRef: "refs/remotes/origin/main", current: true)], cwd: "/p")
        let reused = try await checkoutNewTaskBranch(branch: .init(name: "origin/main", isRemote: true), project: project, workspaceMode: .local, canWriteSourceControl: { true }, client: client)
        XCTAssertEqual(reused?.name, "main")
        XCTAssertEqual(client.newTaskBranchReads.count, 2)
        client.setNewTaskBranches([.init(name: "main", upstreamRef: "refs/remotes/other/main", current: true)], cwd: "/p")
        let switched = try await checkoutNewTaskBranch(branch: .init(name: "origin/main", isRemote: true), project: project, workspaceMode: .local, canWriteSourceControl: { true }, client: client)
        XCTAssertEqual(switched?.name, "main")
        XCTAssertEqual(switched?.current, true)
        XCTAssertEqual(switched?.isRemote, false)
        XCTAssertEqual(client.switchedNewTaskBranches, ["origin/main"])
    }

    func testWorktreeAndMissingProject() async throws {
        let client = PreviewGoatCoreClient()
        let branch = NewTaskBranchRef(name: "main")
        let project = NewTaskProjectOption(id: "p", environmentId: "e", title: "p", workspaceRoot: "/p")
        let selected = try await checkoutNewTaskBranch(branch: branch, project: project, workspaceMode: .worktree, canWriteSourceControl: { false }, client: client)
        XCTAssertEqual(selected, branch)
        XCTAssertTrue(client.newTaskBranchReads.isEmpty)
        do {
            _ = try await checkoutNewTaskBranch(branch: branch, project: nil, workspaceMode: .worktree, canWriteSourceControl: { true }, client: client)
            XCTFail("expected unavailable project")
        } catch {
            XCTAssertEqual(error.localizedDescription, "The selected project is unavailable. Reconnect and try again.")
        }
    }

    func testReuseWorktreeRootAndErrors() async throws {
        let project = NewTaskProjectOption(id: "p", environmentId: "e", title: "p", workspaceRoot: "/p")
        for root: Bool? in [true, false, nil] {
            let client = PreviewGoatCoreClient()
            client.setNewTaskBranches([.init(name: "topic", worktreePath: "/worktree")], cwd: "/p")
            client.newTask.lock.withLock { client.newTask.isAtRepositoryRootByCwd["/p"] = .some(root) }
            do {
                let result = try await checkoutNewTaskBranch(branch: .init(name: "topic"), project: project, workspaceMode: .local, canWriteSourceControl: { true }, client: client)
                XCTAssertEqual(root, true)
                XCTAssertEqual(result?.worktreePath, "/worktree")
            } catch {
                XCTAssertNotEqual(root, true)
                XCTAssertEqual(error.localizedDescription, root == nil ? "The server did not report whether this project is at the repository root, so this worktree cannot be reused safely. Update the server or choose another branch." : "This project is a repository subdirectory. Choose another branch or add the repository root as a project to reuse this worktree.")
            }
        }
    }

    func testRevokedScopeBeforeSwitch() async throws {
        let client = PreviewGoatCoreClient()
        let project = NewTaskProjectOption(id: "p", environmentId: "e", title: "p", workspaceRoot: "/p")
        let scope = ScopeCounter()
        let result = try await checkoutNewTaskBranch(branch: .init(name: "new"), project: project, workspaceMode: .local, canWriteSourceControl: { await scope.allowed() }, client: client)
        XCTAssertNil(result)
        XCTAssertEqual(client.newTaskBranchReads.count, 1)
        XCTAssertTrue(client.switchedNewTaskBranches.isEmpty)
    }
}

private actor ScopeCounter {
    var calls = 0
    func allowed() -> Bool { calls += 1; return calls == 1 }
}
