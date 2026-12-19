import XCTest
@testable import GoatMobileiOSCore

/// Hook 1 (feed lane): after "Use template" (or any focus request), the composer takes focus and places
/// the cursor at the end (`UITextView.becomeFirstResponder()` + `selectedRange` at end, RN `ThreadDetailScreen.tsx:1372-1381`).
final class S8P8ComposerFocusHookTests: XCTestCase {
    @MainActor
    func testRequestComposerFocusIncrementsIDAndConsumesOnlyMatchingID() {
        let vm = ThreadDetailViewModel(threadID: "thr-1", client: PreviewGoatCoreClient())
        XCTAssertNil(vm.composerFocusRequest)

        vm.requestComposerFocus()
        let first = vm.composerFocusRequest
        XCTAssertEqual(first?.selection, .end)
        XCTAssertNotNil(first)

        vm.requestComposerFocus(selection: .utf16Offset(4))
        let second = vm.composerFocusRequest
        XCTAssertEqual(second?.selection, .utf16Offset(4))
        XCTAssertGreaterThan(second?.id ?? 0, first?.id ?? 0)

        if let firstID = first?.id {
            vm.consumeComposerFocusRequest(id: firstID)
        }
        XCTAssertEqual(vm.composerFocusRequest, second, "Consuming a stale focus request must not clear a newer one")

        if let secondID = second?.id {
            vm.consumeComposerFocusRequest(id: secondID)
        }
        XCTAssertNil(vm.composerFocusRequest)
    }

    @MainActor
    func testApplyArtifactTemplateAppendsPromptAndRequestsEndFocus() throws {
        let template = try XCTUnwrap(
            ThreadArtifactTemplate.resolve([
                "artifact_kind": "document",
                "display_name": "Design Doc",
                "skill_directory": "/skills/doc",
                "skill_name": "artifact-template-doc",
            ])
        )
        let vm = ThreadDetailViewModel(threadID: "thr-1", client: PreviewGoatCoreClient())
        vm.draftText = "Hello"

        vm.applyArtifactTemplate(template)

        XCTAssertEqual(vm.draftText, "Hello Create a document using this $artifact-template-doc about…")
        XCTAssertEqual(vm.composerFocusRequest?.selection, .end)
    }

    func testFocusSelectionResolverUsesUTF16LengthAndClampsOffsets() {
        let text = "한글 🚀 end"
        let utf16End = (text as NSString).length
        XCTAssertEqual(ComposerFocusSelectionResolver.utf16Offset(for: .end, text: text), utf16End)
        XCTAssertNil(ComposerFocusSelectionResolver.utf16Offset(for: .preserve, text: text))
        XCTAssertEqual(ComposerFocusSelectionResolver.utf16Offset(for: .utf16Offset(-3), text: text), 0)
        XCTAssertEqual(ComposerFocusSelectionResolver.utf16Offset(for: .utf16Offset(999), text: text), utf16End)
        XCTAssertEqual(ComposerFocusSelectionResolver.utf16Offset(for: .utf16Offset(3), text: text), 3)
    }

    func testComposerTextEditorAppliesFocusRequestWithBecomeFirstResponderAndSelectedRange() throws {
        let source = try ComposerSourceScan.composerSources()
        XCTAssertTrue(source.contains("becomeFirstResponder()"), "ComposerTextEditor must call becomeFirstResponder()")
        XCTAssertTrue(source.contains("ComposerFocusSelectionResolver.utf16Offset"), "ComposerTextEditor must place selectedRange via ComposerFocusSelectionResolver")
    }
}
