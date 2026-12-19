import XCTest
@testable import GoatMobileiOSCore

/// Files by scope: RN ThreadFiles and ProjectFiles share one screen (`Stack.tsx:942-956`).
@MainActor
final class FilesScopeTests: XCTestCase {
    func testProjectScopeNeedsABoundClient() async {
        let client = UnconfiguredGoatCoreClient()
        do {
            _ = try await client.loadFilesSnapshot(scope: FilesScope(environmentId: "mac", projectId: "p1", cwd: "/repo"), dirPath: "")
            XCTFail("a project scope must not fall back to a thread call")
        } catch {
            XCTAssertEqual(error as? GoatCoreError, .coreBindingNotAttached(operation: "loadFilesSnapshot(scope:)"))
        }
    }

    func testThreadScopeUsesTheThreadCalls() async throws {
        let client = PreviewGoatCoreClient()
        let viaScope = try await client.loadFilesSnapshot(scope: .thread("t1"), dirPath: "")
        let viaThread = try await client.loadFilesSnapshot(threadID: "t1", dirPath: "")
        XCTAssertEqual(viaScope.visibleEntries.map(\.path), viaThread.visibleEntries.map(\.path))
    }

    func testProjectRouteCarriesFolderAndName() {
        let model = FilesBrowserViewModel(
            context: GoatFilesContext(environmentId: "mac", projectId: "p1", cwd: "/repo", projectName: "goat"),
            client: PreviewGoatCoreClient()
        )
        XCTAssertEqual(model.scope, FilesScope(environmentId: "mac", projectId: "p1", cwd: "/repo"))
        XCTAssertNil(model.threadID)
        XCTAssertEqual(model.context?.projectName, "goat")
    }

    func testProjectFilesLinkKeepsRNQueryParams() {
        guard case .route(let route) = GoatDeepLink.parse(URL(string: "goat2://projects/mac/p1/files?cwd=%2Frepo&projectName=goat")!) else {
            return XCTFail("link did not match")
        }
        XCTAssertEqual(route, .projectFiles(environmentId: "mac", projectId: "p1", cwd: "/repo", projectName: "goat"))
        guard case .route(let pathWins) = GoatDeepLink.parse(URL(string: "goat2://projects/mac/p1/files?projectId=p2")!) else {
            return XCTFail("link did not match")
        }
        XCTAssertEqual(pathWins, .projectFiles(environmentId: "mac", projectId: "p1"))
    }

    func testEnvironmentOnlyScopeIsNotAThread() async {
        let scope = FilesScope(environmentId: "mac")
        XCTAssertFalse(scope.isThreadOnly)
        do {
            _ = try await UnconfiguredGoatCoreClient().searchFiles(scope: scope, query: "a", limit: 5)
            XCTFail("an environment-only scope must not reach a thread call")
        } catch {
            XCTAssertEqual(error as? GoatCoreError, .coreBindingNotAttached(operation: "searchFiles(scope:)"))
        }
    }

    func testProjectFolderExpansionUsesTheScopedCall() async {
        let model = FilesBrowserViewModel(
            context: GoatFilesContext(environmentId: "mac", projectId: "p1", cwd: "/repo"),
            client: UnconfiguredGoatCoreClient()
        )
        let entry = FileTreeEntryItem(path: "src", name: "src", kind: .directory, depth: 0)
        await model.toggleDirectory(entry)
        XCTAssertEqual(
            model.actionErrorMessage,
            GoatCoreError.coreBindingNotAttached(operation: "setDirectoryExpanded(scope:)").localizedDescription
        )
    }

    /// RN reads `environmentId ?? machineId`, and a blank param counts as absent (`ThreadFilesRouteScreen.tsx:87-90,285`).
    func testMachineIdStandsInForAMissingMachine() {
        XCTAssertEqual(
            GoatFilesContext.fromRouteParams(environmentId: nil, machineId: "mac", projectId: "p1"),
            GoatFilesContext(environmentId: "mac", projectId: "p1")
        )
        XCTAssertEqual(GoatFilesContext.fromRouteParams(environmentId: "  ", machineId: "mac")?.environmentId, "mac")
        XCTAssertEqual(GoatFilesContext.fromRouteParams(environmentId: "studio", machineId: "mac")?.environmentId, "studio")
        XCTAssertNil(GoatFilesContext.fromRouteParams(environmentId: nil, machineId: " "))
    }

    func testBlankRouteParamsAreAbsent() {
        XCTAssertEqual(
            GoatFilesContext.fromRouteParams(environmentId: "mac", threadId: "", projectId: " ", cwd: "", projectName: ""),
            GoatFilesContext(environmentId: "mac")
        )
    }

    /// A machine with no thread, project or folder shows that machine's files and never a thread's.
    func testMachineOnlyContextIsThreadless() {
        let model = FilesBrowserViewModel(
            context: GoatFilesContext.fromRouteParams(environmentId: nil, machineId: "mac")!,
            client: PreviewGoatCoreClient()
        )
        XCTAssertEqual(model.scope, FilesScope(environmentId: "mac"))
        XCTAssertNil(model.threadID)
        XCTAssertFalse(model.scope.isThreadOnly)
    }

    func testThreadFilesLinkFallsBackToMachineIdOnlyWhenTheMachineIsMissing() {
        guard case .route(let route) = GoatDeepLink.parse(URL(string: "goat2://threads/studio/t1/files?machineId=mac&projectId=p1")!) else {
            return XCTFail("link did not match")
        }
        XCTAssertEqual(route, .threadFiles(GoatFilesContext(environmentId: "studio", threadId: "t1", projectId: "p1")))
    }
}
