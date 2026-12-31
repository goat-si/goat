import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// `goat-artifact://v1/<id>` links open an artifact another thread made in the phone's own artifact viewer.
@MainActor
final class ArtifactLinkTests: XCTestCase {
    private let id = "art_0123456789abcdef0123456789abcdef"
    private var href: String { "goat-artifact://v1/" + id }

    private func url(_ text: String) throws -> URL { try XCTUnwrap(URL(string: text), text) }

    private func makeWorkspace() async throws -> WorkspaceViewModel {
        let (client, _, _) = try await Build22GitWorktreesFilesTests.makeClient()
        let workspace = GoatAppRootView.makeWorkspaceViewModel(client: client, identity: .preview)
        await workspace.refresh()
        return workspace
    }

    private func opened(_ workspace: WorkspaceViewModel) -> ArtifactViewerRoute? {
        guard case .artifactViewer(let params)? = workspace.navigator.path.last else { return nil }
        return ArtifactViewerDestination.viewerRoute(from: params)
    }

    /// The vectors every client reads (packages/shared/src/artifactLinks.test.ts).
    func testLinksFollowTheSharedVectors() throws {
        let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent().appendingPathComponent("../../../..").standardizedFileURL
        let data = try Data(contentsOf: root.appendingPathComponent("packages/shared/src/artifactLinks.vectors.json"))
        let vectors = try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
        for link in try XCTUnwrap(vectors["links"] as? [[String: Any]]) {
            let text = try XCTUnwrap(link["href"] as? String)
            let parsed = try XCTUnwrap(GoatArtifactLink(text), text)
            XCTAssertEqual(parsed.artifactID, id)
            XCTAssertEqual(parsed.version, link["version"] as? Int, text)
            XCTAssertEqual(parsed.host, link["host"] as? String, text)
            XCTAssertEqual(RustRichMarkdownBridge.classifyMarkdownLink(text), .context(href: text), text)
            XCTAssertEqual(ThreadInlineMarkdownRenderer.resolveOpenURL(try url(text), handler: nil), .fallbackToSystemURL(try url(text)), text)
        }
        for text in try XCTUnwrap(vectors["refused"] as? [String]) {
            XCTAssertNil(GoatArtifactLink(text), text)
            guard let target = URL(string: text), target.scheme?.lowercased() == GoatArtifactLink.scheme else { continue }
            XCTAssertNil(GoatAppLink.destination(of: target), text)
            XCTAssertEqual(ThreadInlineMarkdownRenderer.resolveOpenURL(target, handler: nil), .discarded, text)
        }
    }

    func testATapOpensTheViewerOnTheMessagesComputerAtTheNamedVersion() async throws {
        let workspace = try await makeWorkspace()
        let context = InAppWebLinkContext(environmentID: "env-1")
        XCTAssertTrue(workspace.openLink(try url(href + "?version=3"), context: context, openExternal: { XCTFail("left the app: \($0)") }))
        let viewer = try XCTUnwrap(opened(workspace))
        XCTAssertEqual(viewer.artifactID, id)
        XCTAssertEqual(viewer.machineID, "env-1")
        XCTAssertEqual(viewer.version, 3)
    }

    func testANamedComputerNeverFallsBackToTheMessagesOwn() async throws {
        let workspace = try await makeWorkspace()
        XCTAssertTrue(workspace.openLink(try url(href + "?host=stranger"), context: InAppWebLinkContext(environmentID: "env-1"), openExternal: { XCTFail("left the app: \($0)") }))
        // discipline-allow: test-fixed-sleep bounded poll of the navigator (2 s cap), no child process
        for _ in 0..<200 where opened(workspace) == nil { try await Task.sleep(for: .milliseconds(10)) }
        XCTAssertEqual(opened(workspace)?.machineID, "stranger")
    }

    func testAMalformedLinkNeverLeavesTheApp() async throws {
        let workspace = try await makeWorkspace()
        XCTAssertTrue(workspace.openLink(try url(href + "?token=x"), context: nil, openExternal: { XCTFail("left the app: \($0)") }))
        XCTAssertNil(opened(workspace))
        XCTAssertEqual(workspace.navigator.linkAlert, .noPage)
    }

    func testTheChipShowsTheLinksWordsUntilThePhoneKnowsTheArtifact() throws {
        let other = "art_" + String(repeating: "ab", count: 16)
        let link = "goat-artifact://v1/" + other
        XCTAssertEqual(GoatArtifactLink.chipLabel("an old title", href: link), "an old title")
        XCTAssertEqual(
            RustRichMarkdownBridge.parseInlineSpansCached("See [](\(link))."),
            [.text("See "), .threadReference(label: GoatL10n.sourceText("Artifact"), urlString: link), .text(".")]
        )
        XCTAssertEqual(GoatArtifactLink.chipSymbol(href: link), "doc.text")
        KnownArtifacts.shared.remember([ArtifactRecord(
            artifactId: other, title: "Release plan", kind: "html", latestVersion: 2, latestVersionId: "v2", updatedAt: .now, createdAt: .now
        )])
        XCTAssertEqual(GoatArtifactLink.chipLabel("an old title", href: link), "Release plan · HTML")
        XCTAssertEqual(GoatArtifactLink.chipLabel("an old title", href: link + "?version=1"), "Release plan · HTML · v1")
        XCTAssertEqual(GoatArtifactLink.chipSymbol(href: link), "globe")
        XCTAssertEqual(GoatArtifactLink.chipSymbol(href: "goat-thread://v1/thr_1"), "text.bubble")
        XCTAssertEqual(
            RustRichMarkdownBridge.parseInlineSpansCached("See [an old title](\(link))."),
            [.text("See "), .threadReference(label: "Release plan · HTML", urlString: link), .text(".")]
        )
    }

    func testAPersonsOwnLinkInABotChatOpensToo() {
        let text = GoatBotUserText.attributed("Look at [Plan](\(href)) and [bad](\(href)?token=x)")
        XCTAssertEqual(text.runs.compactMap(\.link).map(\.absoluteString), [href])
    }
}
