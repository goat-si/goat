import XCTest
@testable import GoatMobileiOSCore

final class FilesBrowserViewModelTests: XCTestCase {
    @MainActor
    func testTreeBreadcrumbsPreviewFailClosedBinaryOversizedAndSearch() async {
        let client = PreviewGoatCoreClient()
        let vm = FilesBrowserViewModel(threadID: "thr-ios-scaffold", client: client)

        await vm.load()
        XCTAssertFalse(vm.scopedEntries.isEmpty)
        XCTAssertEqual(vm.breadcrumbs.map(\.title), ["Workspace"])

        // Navigate into nested directory and verify breadcrumbs
        await vm.navigateToDirectory("apps/mobile-ios")
        XCTAssertEqual(vm.breadcrumbs.map(\.title), ["Workspace", "apps", "mobile-ios"])
        XCTAssertTrue(vm.scopedEntries.allSatisfy { $0.path.hasPrefix("apps/mobile-ios/") })

        // Text file preview loads line slice cleanly
        await vm.openFilePreview(path: "apps/mobile-ios/Package.swift")
        if case .loaded(let result) = vm.previewState {
            XCTAssertFalse(result.meta.isBinary)
            XCTAssertFalse(result.meta.exceedsSizeLimit)
            XCTAssertEqual(result.syntaxHint, "swift")
            XCTAssertEqual(result.slice?.lines.count, 6)
        } else {
            XCTFail("Expected loaded text preview")
        }

        // Binary file fails closed (no raw line slice)
        await vm.openFilePreview(path: "assets/goat-icon.png")
        if case .loaded(let binaryResult) = vm.previewState {
            XCTAssertTrue(binaryResult.meta.isBinary)
            XCTAssertNil(binaryResult.slice)
        } else {
            XCTFail("Expected fail-closed binary preview metadata")
        }

        // Oversized file fails closed (no unbounded text slice)
        await vm.openFilePreview(path: "fixtures/trace-dump.log")
        if case .loaded(let largeResult) = vm.previewState {
            XCTAssertTrue(largeResult.meta.exceedsSizeLimit)
            XCTAssertGreaterThan(largeResult.meta.totalBytes, largeResult.meta.maxPreviewBytes)
            XCTAssertNil(largeResult.slice)
        } else {
            XCTFail("Expected fail-closed oversized preview metadata")
        }

        // Workspace search + clear
        await vm.updateSearchQuery("GoatTokens")
        XCTAssertTrue(vm.isSearchActive)
        XCTAssertEqual(vm.searchResults.first?.name, "GoatTokens.swift")
        await vm.updateSearchQuery("")
        XCTAssertFalse(vm.isSearchActive)
        XCTAssertTrue(vm.searchResults.isEmpty)

        // Path traversal rejected fail-closed
        await vm.openFilePreview(path: "../etc/passwd")
        if case .failed(let msg) = vm.previewState {
            XCTAssertTrue(msg.contains("traversal"))
        } else {
            XCTFail("Expected path traversal rejection")
        }

        // Refresh invalidates cleanly
        await vm.navigateToDirectory("")
        await vm.refresh()
        XCTAssertEqual(vm.breadcrumbs.map(\.title), ["Workspace"])
    }
}
