import SwiftUI
import XCTest
#if canImport(UIKit)
import UIKit
#endif
@testable import GoatMobileiOSCore

/// Build 33, lane 8, in a window on the iOS Simulator: a sheet with typed text stays open on a swipe and asks before it closes, and a pasted
/// secret keeps its spaces. Sheets and alerts open only in a host app with a scene. The package runner has none, so there the sheet's own
/// view is shown without the sheet, and the check ends at Close, which must not close it.
@MainActor
final class Build33UnsavedTextSheetTests: XCTestCase {
    #if os(iOS)
    private static let target = GoatPullRequestTarget(
        environmentId: "mac-studio", projectId: "goat", repository: "goat-si/goat", number: 6528, host: "github.com"
    )
    private var screen: HostedScreen?
    private var hasScene = false
    private var page: UIView? { hasScene ? screen?.presented?.view : screen?.controller.view }

    override func tearDown() async throws {
        screen?.close()
        screen = nil
    }

    /// The app's own route host with the app's own sheets.
    private func present(_ route: GoatRoute, guarding held: GoatRouteName? = nil) async throws -> (GoatNavigator, PullRequestCoordinatorStore) {
        let client = PreviewGoatCoreClient()
        let coordinator = PullRequestCoordinatorStore(client: client, preferences: PullRequestPreferencesStore(
            storage: MemoryPullRequestStorage(), settingsPreferences: SettingsPreferences(storage: MemoryPreferenceStorage())
        ))
        let navigator = GoatNavigator(registry: GoatDestinationRegistry(), effects: .none, onUnregisteredRoute: { XCTFail("\($0.name)") })
        PullRequestsDestinations.register(into: navigator.registry, coordinator: coordinator)
        navigator.registry.registerPartial(.gitCommit) { route in
            guard case .gitCommit(let ref) = route else { return nil }
            return AnyView(GitCommitSheetView(thread: ref, client: client))
        }
        navigator.removalGuard = { $0.name == held }
        XCTAssertTrue(navigator.navigate(route))
        hasScene = UIApplication.shared.connectedScenes.contains { $0 is UIWindowScene }
        let hosted = hasScene
            ? HostedScreen(Color.clear.goatPresentations(navigator).environment(navigator))
            : HostedScreen(GoatPresentedLayerView(navigator: navigator, level: 0))
        screen = hosted
        let isShown = await hosted.wait { self.editor != nil }
        XCTAssertTrue(isShown, "the sheet shows its field")
        return (navigator, coordinator)
    }

    private var editor: (any UIView & UITextInput)? {
        guard let root = page else { return nil }
        return HostedScreen.views(in: root).compactMap { $0 as? any (UIView & UITextInput) }.first { view in
            (view as? UITextView)?.isEditable ?? (view as? UITextField)?.isEnabled ?? false
        }
    }

    private func write(_ text: String) throws {
        let field = try XCTUnwrap(editor)
        field.becomeFirstResponder()
        field.insertText(text)
    }

    private var written: String {
        guard let field = editor else { return "" }
        return field.textRange(from: field.beginningOfDocument, to: field.endOfDocument).flatMap(field.text(in:)) ?? ""
    }

    private func tap(_ label: String) async throws {
        let hosted = try XCTUnwrap(screen)
        let isThere = await hosted.wait { self.page.map { HostedScreen.button(label, in: $0) != nil } ?? false }
        XCTAssertTrue(isThere, "\(label) is on the screen")
        let root = try XCTUnwrap(page)
        XCTAssertTrue(try XCTUnwrap(HostedScreen.button(label, in: root), label).accessibilityActivate())
    }

    /// An alert's buttons take no accessibility activation, so this runs what the button does.
    private func choose(_ title: String) throws {
        let alert = try XCTUnwrap(screen?.presented as? UIAlertController)
        let action = try XCTUnwrap(alert.actions.first { $0.title == title }, title)
        typealias Handler = @convention(block) (UIAlertAction) -> Void
        let handler = unsafeBitCast(try XCTUnwrap(action.value(forKey: "handler")) as AnyObject, to: Handler.self)
        alert.dismiss(animated: false) { handler(action) }
    }

    /// Types, and expects the sheet to hold on to the text until the person agrees to lose it.
    private func checkTextIsKept(in navigator: GoatNavigator, closeLabel: String, file: StaticString = #filePath, line: UInt = #line) async throws {
        let hosted = try XCTUnwrap(screen)
        guard hasScene else {
            try write("Needs a test")
            _ = await hosted.wait(seconds: 1) { false }
            try await tap(closeLabel)
            XCTAssertEqual(navigator.presentations.count, 1, "Close must not drop typed text", file: file, line: line)
            XCTAssertTrue(written.contains("Needs a test"), file: file, line: line)
            throw XCTSkip("Close was checked. The swipe and the question need a host app with a scene.")
        }
        let sheet = try XCTUnwrap(hosted.presented)
        XCTAssertFalse(sheet.isModalInPresentation, "nothing typed yet, so a swipe closes it", file: file, line: line)
        try write("Needs a test")
        let isHeld = await hosted.wait(seconds: 3) { sheet.isModalInPresentation }
        XCTAssertTrue(isHeld, "a swipe must not close a sheet with typed text", file: file, line: line)

        try await tap(closeLabel)
        let asks = await hosted.wait(seconds: 3) { hosted.presented is UIAlertController }
        XCTAssertTrue(asks, "Close asks first", file: file, line: line)
        XCTAssertEqual(navigator.presentations.count, 1, "the sheet is still open", file: file, line: line)
        guard asks else { return }
        try choose("Keep editing")
        let isBack = await hosted.wait { hosted.presented === sheet }
        XCTAssertTrue(isBack, file: file, line: line)
        XCTAssertEqual(navigator.presentations.count, 1, file: file, line: line)
        XCTAssertTrue(written.contains("Needs a test"), "the text is still there", file: file, line: line)

        try await tap(closeLabel)
        _ = await hosted.wait { hosted.presented is UIAlertController }
        try choose("Discard changes")
        let isClosed = await hosted.wait { navigator.presentations.isEmpty }
        XCTAssertTrue(isClosed, "Discard closes it", file: file, line: line)
    }

    private static func comment(draftId: String? = nil) -> GoatRoute {
        .pullRequestInlineComment(GoatPullRequestInlineCommentParams(
            target: target, draftId: draftId, path: "a.swift", side: "right", newLine: 4, positionKind: "added", headSha: "abc", code: "let a = 1"
        ))
    }

    func testALineCommentIsKept() async throws {
        let (navigator, coordinator) = try await present(Self.comment())
        try await checkTextIsKept(in: navigator, closeLabel: "Cancel")
        XCTAssertTrue(coordinator.draft(for: Self.target).comments.isEmpty)
    }

    func testAnUntouchedLineCommentClosesAtOnce() async throws {
        let (navigator, _) = try await present(Self.comment())
        try await tap("Cancel")
        XCTAssertTrue(navigator.presentations.isEmpty)
    }

    func testAnEditedPullRequestCommentIsKept() async throws {
        let (navigator, _) = try await present(.pullRequestEdit(GoatPullRequestEditParams(
            target: Self.target, field: .comment, commentId: "c1", commentKind: "issueComment", commentBody: "Before. "
        )))
        try await checkTextIsKept(in: navigator, closeLabel: "Cancel")
    }

    func testAnEditedPullRequestTitleIsKept() async throws {
        let (navigator, _) = try await present(.pullRequestEdit(GoatPullRequestEditParams(target: Self.target, field: .title)))
        try await checkTextIsKept(in: navigator, closeLabel: "Cancel")
    }

    func testACommitMessageIsKept() async throws {
        let (navigator, _) = try await present(.gitCommit(GoatThreadRef(environmentId: "mac-studio", threadId: "thr-ios-scaffold")))
        try await checkTextIsKept(in: navigator, closeLabel: GitL10n.cancelCommit(locale: Locale(identifier: "en")))
    }

    /// The commit can finish after the person closed the sheet.
    func testACommitThatFinishesLateLeavesThePageBelow() async throws {
        let thread = GoatThreadRef(environmentId: "mac-studio", threadId: "thr-ios-scaffold")
        let (navigator, _) = try await present(.gitCommit(thread))
        let first = navigator.topSheet
        navigator.goBack()
        navigator.path = [.thread(.existing(thread))]
        navigator.close(.gitCommit(thread), in: first)
        XCTAssertEqual(navigator.path, [.thread(.existing(thread))])
    }

    /// While a review or comment is sent the swipe is locked, so the sheet needs a button to leave it.
    func testTheReviewSheetCanBeLeft() async throws {
        for mode in [GoatPullRequestReviewParams.Mode.review, .comment] {
            let (navigator, _) = try await present(.pullRequestReview(GoatPullRequestReviewParams(target: Self.target, mode: mode)))
            try await tap("Cancel")
            XCTAssertTrue(navigator.presentations.isEmpty, "\(mode)")
            screen?.close()
        }
    }

    /// A page that must stay for another reason, such as a running checkout, still holds its sheet.
    func testTheNavigatorsGuardStillHoldsASheet() async throws {
        let (navigator, _) = try await present(Self.comment(), guarding: .pullRequestInlineComment)
        if hasScene, let hosted = screen {
            let sheet = try XCTUnwrap(hosted.presented)
            let isHeld = await hosted.wait(seconds: 3) { sheet.isModalInPresentation }
            XCTAssertTrue(isHeld)
        }
        navigator.dismissPresentation()
        XCTAssertEqual(navigator.presentations.count, 1)
        navigator.removalGuard = nil
        try XCTSkipUnless(hasScene, "The swipe lock needs a host app with a scene.")
    }

    // MARK: - P2-6: text that returns while the field is in use

    private final class Draft { var text = "" }

    private func remoteField(_ draft: Draft) async throws -> (HostedScreen, RemoteBrowserTextField.KeyForwardingField) {
        let hosted = HostedScreen(RemoteBrowserTextField(
            placeholder: "Text", text: Binding(get: { draft.text }, set: { draft.text = $0 }), isEditing: .constant(false), onSubmit: {}, onKey: { _ in }
        ))
        func found() -> RemoteBrowserTextField.KeyForwardingField? {
            HostedScreen.views(in: hosted.controller.view).compactMap { $0 as? RemoteBrowserTextField.KeyForwardingField }.first
        }
        _ = await hosted.wait { found() != nil }
        return (hosted, try XCTUnwrap(found()))
    }

    func testReturnedTextSurvivesTheNextKeyAndTheEndOfEditing() async throws {
        let draft = Draft()
        let (hosted, field) = try await remoteField(draft)
        defer { hosted.close() }
        func key(_ text: String) {
            field.text = text
            field.sendActions(for: .editingChanged)
        }
        key("ni")
        XCTAssertEqual(draft.text, "ni")
        draft.text = "hello ni"
        key("nih")
        XCTAssertEqual(draft.text, "hello nih", "a composition goes on behind the returned text")
        key("niho")
        XCTAssertEqual(draft.text, "hello niho")
        field.delegate?.textFieldDidEndEditing?(field)
        XCTAssertEqual(draft.text, "hello niho", "the field does not put its old text back")
    }

    // MARK: - P2-7

    private func paste(_ text: String, into kind: SecretInputKind) async throws -> String {
        final class Box { var text = "" }
        let box = Box()
        let hosted = HostedScreen(SecretEntryField(label: "Key", text: Binding(get: { box.text }, set: { box.text = $0 }), kind: kind))
        defer { hosted.close() }
        _ = await hosted.wait { HostedScreen.views(in: hosted.controller.view).contains { $0 is SecretPasteControlView.Target } }
        let target = try XCTUnwrap(HostedScreen.views(in: hosted.controller.view).compactMap { $0 as? SecretPasteControlView.Target }.first)
        target.paste(itemProviders: [NSItemProvider(object: text as NSString)])
        _ = await hosted.wait { !box.text.isEmpty }
        return box.text
    }

    func testAPastedSecretKeepsItsSpaces() async throws {
        let password = try await paste(" pass word ", into: .password)
        XCTAssertEqual(password, " pass word ")
        let key = try await paste(" key \n", into: .plain)
        XCTAssertEqual(key, " key ", "the line break of a copied line is not part of it")
        let code = try await paste(" 123456 ", into: .oneTimeCode)
        XCTAssertEqual(code, "123456")
    }
    #else
    func testOnTheSimulatorOnly() throws { throw XCTSkip("iOS only") }
    #endif
}
