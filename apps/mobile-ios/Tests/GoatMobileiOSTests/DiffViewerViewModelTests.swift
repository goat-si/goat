import XCTest
@testable import GoatMobileiOSCore

final class DiffViewerViewModelTests: XCTestCase {
    @MainActor
    func testLoadsScopeFiltersFilesTogglesReviewedCopiesUnifiedDiffAndShowsReviewComments() async {
        let client = PreviewGoatCoreClient()
        let vm = DiffViewerViewModel(threadID: "thr-ios-scaffold", client: client)

        await vm.load()
        XCTAssertEqual(vm.snapshot?.scope, .workingTree)
        XCTAssertEqual(vm.snapshot?.totalFiles, 4)
        XCTAssertEqual(vm.snapshot?.reviewedFiles, 1)
        XCTAssertEqual(vm.selectedFilePath, "apps/mobile-ios/Sources/DesignSystem/GoatTokens.swift")
        XCTAssertEqual(vm.selectedFileDetail?.hunks.count, 2)
        XCTAssertEqual(vm.reviewComments.count, 2)

        // Review comments map to matching hunks by exact inclusive line bounds (no off-by-one)
        let firstHunk = try! XCTUnwrap(vm.selectedFileDetail?.hunks.first)
        let hunkComments = vm.comments(for: firstHunk)
        XCTAssertEqual(hunkComments.count, 1)
        XCTAssertEqual(hunkComments.first?.author, "Reviewer")

        let boundaryHunk = DiffHunkItem(
            id: "hunk-boundary",
            header: "@@ -80,4 +80,4 @@",
            oldStart: 80,
            oldCount: 4,
            newStart: 80,
            newCount: 4,
            lines: []
        )
        // Line 84 is strictly outside 80..83 (4 lines starting at 80)
        XCTAssertTrue(vm.comments(for: boundaryHunk).isEmpty)

        // Expand/collapse hunks + copy unified diff
        vm.toggleHunkExpanded(firstHunk.id)
        XCTAssertTrue(vm.collapsedHunkIDs.contains(firstHunk.id))
        vm.setAllHunksExpanded(false)
        XCTAssertTrue(vm.areAllHunksCollapsed)
        vm.setAllHunksExpanded(true)
        XCTAssertFalse(vm.areAllHunksCollapsed)

        let copiedFile = vm.copySelectedFileDiff()
        XCTAssertNotNil(copiedFile)
        XCTAssertTrue(copiedFile!.contains("+++ b/apps/mobile-ios/Sources/DesignSystem/GoatTokens.swift"))
        XCTAssertTrue(copiedFile!.contains("+    public let diffAddForeground: GoatHexColor"))

        let copiedHunk = vm.copyHunk(firstHunk)
        XCTAssertTrue(copiedHunk.hasPrefix("@@ -80,6 +80,11 @@"))

        // Filter by search & review state
        vm.searchQuery = "Terminal"
        XCTAssertEqual(vm.filteredFiles.map(\.path), ["apps/mobile-ios/Sources/Features/Terminal/TerminalViewModel.swift"])
        vm.resetFilters()
        vm.reviewFilter = .reviewed
        XCTAssertEqual(vm.filteredFiles.count, 1)
        vm.reviewFilter = .unreviewed
        XCTAssertEqual(vm.filteredFiles.count, 3)

        // Toggle reviewed state (and reverse)
        await vm.toggleReviewed(path: "apps/mobile-ios/Sources/DesignSystem/GoatTokens.swift")
        XCTAssertEqual(vm.snapshot?.reviewedFiles, 2)
        await vm.toggleReviewed(path: "apps/mobile-ios/Sources/DesignSystem/GoatTokens.swift")
        XCTAssertEqual(vm.snapshot?.reviewedFiles, 1)

        // Binary & truncated files surface honestly
        await vm.loadFile(path: "apps/mobile-ios/SupportingFiles/goat-mark.png")
        XCTAssertEqual(vm.selectedFileDetail?.summary.isBinary, true)
        XCTAssertEqual(vm.selectedFileDetail?.hunks.isEmpty, true)

        await vm.loadFile(path: "apps/mobile-ios/Generated/uniffi_bindings_dump.swift")
        XCTAssertEqual(vm.selectedFileDetail?.summary.isTruncated, true)
        XCTAssertNotNil(vm.selectedFileDetail?.truncationReason)

        // Switch scope
        await vm.selectScope(.staged)
        XCTAssertEqual(vm.snapshot?.scope, .staged)
        XCTAssertEqual(vm.snapshot?.totalFiles, 1)
    }

    @MainActor
    func testDiffViewerSurfacesErrorsAndUnconfiguredClientFailsClosed() async {
        let client = PreviewGoatCoreClient()
        client.forcedError = .environmentOffline(environmentID: "mac-studio")
        let vm = DiffViewerViewModel(client: client)
        await vm.load()
        if case .failed(let message) = vm.snapshotState {
            XCTAssertTrue(message.contains("mac-studio"))
        } else {
            XCTFail("Expected failed state on offline host")
        }

        let unconfigured = DiffViewerViewModel(client: UnconfiguredGoatCoreClient())
        await unconfigured.load()
        if case .failed(let message) = unconfigured.snapshotState {
            XCTAssertTrue(message.contains("not attached"))
        } else {
            XCTFail("Expected UnconfiguredGoatCoreClient to fail closed")
        }

        // Verify CutoverGatedGoatCoreClient blocks M4-A calls while Keychain cutover is locked
        let lockedProvider = FakeProtectedDataProvider(available: false)
        let lockedGate = ProtectedDataGate(provider: lockedProvider)
        let reader = LegacyExpoSecureStoreReader(
            accessGroup: GoatAppIdentity.productionCutover.keychainAccessGroup,
            backend: InMemoryKeychainBackend(),
            protectedDataGate: lockedGate
        )
        let gate = BootstrapCutoverGate(
            migrator: LegacyExpoSecureStoreMigrator(reader: reader, protectedDataGate: lockedGate)
        )
        let gatedClient = CutoverGatedGoatCoreClient(underlying: PreviewGoatCoreClient(), cutoverGate: gate)
        let gatedDiff = DiffViewerViewModel(client: gatedClient)
        await gatedDiff.load()
        if case .failed(let msg) = gatedDiff.snapshotState {
            XCTAssertTrue(msg.contains("Unlock your iPhone"))
        } else {
            XCTFail("Expected CutoverGatedGoatCoreClient to block M4-A before unlock")
        }
    }

    @MainActor
    func testAllM4AOperationsFailClosedOnUnconfiguredAndLockedCutoverClients() async {
        let clients: [(String, any GoatCoreClientProtocol)] = {
            let lockedProvider = FakeProtectedDataProvider(available: false)
            let lockedGate = ProtectedDataGate(provider: lockedProvider)
            let reader = LegacyExpoSecureStoreReader(
                accessGroup: GoatAppIdentity.productionCutover.keychainAccessGroup,
                backend: InMemoryKeychainBackend(),
                protectedDataGate: lockedGate
            )
            let gate = BootstrapCutoverGate(
                migrator: LegacyExpoSecureStoreMigrator(reader: reader, protectedDataGate: lockedGate)
            )
            return [
                ("Unconfigured", UnconfiguredGoatCoreClient()),
                ("CutoverLocked", CutoverGatedGoatCoreClient(underlying: PreviewGoatCoreClient(), cutoverGate: gate)),
            ]
        }()

        for (label, client) in clients {
            let ops: [@Sendable () async throws -> Void] = [
                { _ = try await client.loadDiffSnapshot(threadID: nil, scope: .workingTree) },
                { _ = try await client.loadDiffFile(threadID: nil, scope: .workingTree, path: "a") },
                { _ = try await client.toggleDiffFileReviewed(threadID: nil, scope: .workingTree, path: "a") },
                { _ = try await client.loadDiffReviewComments(threadID: nil, path: "a") },
                { _ = try await client.loadFilesSnapshot(threadID: nil, dirPath: "") },
                { _ = try await client.setDirectoryExpanded(threadID: nil, dirPath: "apps", expanded: true) },
                { _ = try await client.loadFilePreview(threadID: nil, path: "README.md", startLine: 1, endLine: 10) },
                { _ = try await client.searchFiles(threadID: nil, query: "a", limit: 10) },
                { _ = try await client.invalidateFilePath(threadID: nil, path: "") },
                { _ = try await client.loadTerminalSnapshot(threadID: nil) },
                { _ = try await client.selectTerminalSession(sessionID: "term-1") },
                { _ = try await client.createTerminalSession(threadID: nil, cwd: nil, title: nil) },
                { _ = try await client.sendTerminalInput(sessionID: "term-1", input: "pwd") },
                { _ = try await client.clearTerminalScrollback(sessionID: "term-1") },
                { _ = try await client.reconnectTerminalSession(sessionID: "term-1") },
                { _ = try await client.closeTerminalSession(sessionID: "term-1") },
                { _ = try await client.loadPullRequests(filter: PrFilter()) },
                { _ = try await client.loadPullRequestDetail(prID: "pr-1") },
                { _ = try await client.setPullRequestWatched(prID: "pr-1", watched: true) },
                { _ = try await client.performPullRequestAction(prID: "pr-1", action: .approve(expectedHeadSHA: "abc")) },
            ]
            for (index, op) in ops.enumerated() {
                do {
                    try await op()
                    XCTFail("\(label) op #\(index) unexpectedly succeeded")
                } catch {
                    // Expected fail-closed rejection
                }
            }
        }
    }
}
