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

        // Review comments map to matching hunks by line number
        let firstHunk = try! XCTUnwrap(vm.selectedFileDetail?.hunks.first)
        let hunkComments = vm.comments(for: firstHunk)
        XCTAssertEqual(hunkComments.count, 1)
        XCTAssertEqual(hunkComments.first?.author, "Reviewer")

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
}
