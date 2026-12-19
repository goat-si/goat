import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// P5B1-03: artifact-template cards (RN packages/shared/src/codexMarkdownDirectives.test.ts:32, :140-178;
/// packages/goat2-client/src/shared/codexArtifactTemplates.ts:60-139; AssistantMarkdownBlocks.tsx:72-113).
@MainActor
final class ThreadArtifactTemplateTests: XCTestCase {
    private let directive = "::artifact-template{skill_name=\"artifact-template-hello-world\" skill_directory=\"/Users/test/.codex/skills/artifact-template-hello-world\" display_name=\"Hello World\" artifact_kind=\"document\"}"

    func testATemplateDirectiveSplitsOutAsACard() throws {
        let segments = try XCTUnwrap(ThreadArtifactTemplate.segments(in: "Before\n" + directive + "\nAfter"))
        XCTAssertEqual(segments.count, 3)
        XCTAssertEqual(segments.first, .markdown("Before"))
        XCTAssertEqual(segments.last, .markdown("After"))
        guard case .template(let template) = segments[1] else { return XCTFail("no card") }
        XCTAssertEqual(template.displayName, "Hello World")
        XCTAssertEqual(template.kind, .document)
        XCTAssertEqual(template.presentationLabel, "Document template")
    }

    func testMalformedAndCodeExamplesStayText() {
        XCTAssertNil(ThreadArtifactTemplate.segments(in: "::artifact-template{display_name=\"Hello World\"}"))
        XCTAssertNil(ThreadArtifactTemplate.segments(in: "`" + directive + "`"))
        XCTAssertNil(ThreadArtifactTemplate.resolve(["artifact_kind": "document", "display_name": "X", "skill_directory": "relative/dir", "skill_name": "artifact-template-x"]),
                     "the skill directory must be absolute")
        XCTAssertNil(ThreadArtifactTemplate.resolve(["artifact_kind": "document", "display_name": "X", "skill_directory": "/a", "skill_name": "other"]))
        XCTAssertNil(ThreadArtifactTemplate.resolve(["artifact_kind": "video", "display_name": "X", "skill_directory": "/a", "skill_name": "artifact-template-x"]))
        XCTAssertNotNil(ThreadArtifactTemplate.resolve(["artifact_kind": "slack", "display_name": "X", "skill_directory": "C:\\skills", "skill_name": "artifact-template-x"]))
    }

    /// A leaf directive may carry a label (RN codexMarkdownDirectives.ts:143 parses the leaf directive construct).
    func testALabelledDirectiveStillMakesACard() throws {
        let labelled = directive.replacingOccurrences(of: "::artifact-template{", with: "::artifact-template[Hello]{")
        let segments = try XCTUnwrap(ThreadArtifactTemplate.segments(in: labelled))
        guard case .template(let template) = try XCTUnwrap(segments.first) else { return XCTFail("no card") }
        XCTAssertEqual(template.displayName, "Hello World")
    }

    func testUseTemplateAddsRNsPromptOnce() throws {
        let template = try XCTUnwrap(ThreadArtifactTemplate.directive(directive))
        XCTAssertEqual(template.usePrompt, "Create a document using this $artifact-template-hello-world about…")
        XCTAssertEqual(template.appending(to: ""), template.usePrompt)
        XCTAssertEqual(template.appending(to: "Hi"), "Hi " + template.usePrompt)
        XCTAssertEqual(template.appending(to: "Hi\n"), "Hi\n" + template.usePrompt)
        let once = template.appending(to: "Hi")
        XCTAssertEqual(template.appending(to: once), once, "an existing prompt is not added again")
        XCTAssertEqual(ThreadArtifactTemplate.resolve(["artifact_kind": "presentation", "display_name": "D", "skill_directory": "/a", "skill_name": "artifact-template-deck"])?.usePrompt,
                       "Create a presentation using the $artifact-template-deck template about…")
    }

    func testTheCardOffersUseTemplateOnlyWithAHandler() throws {
        let template = try XCTUnwrap(ThreadArtifactTemplate.directive(directive))
        func height(_ handler: (@MainActor (ThreadArtifactTemplate) -> Void)?) throws -> CGFloat {
            let view = ThreadArtifactTemplateCard(template: template)
                .frame(width: 200)
                .environment(\.goatPalette, .light)
                .environment(\.threadUseArtifactTemplate, handler)
            let renderer = ImageRenderer(content: view)
            return CGFloat(try XCTUnwrap(renderer.cgImage).height)
        }
        XCTAssertNotEqual(try height { _ in }, try height(nil), "the narrow card wraps differently with the button")
        if let dir = ProcessInfo.processInfo.environment["THREAD_FEED_EVIDENCE_DIR"] {
            for (palette, scheme, suffix) in [(GoatColorPalette.light, ColorScheme.light, "light"), (GoatColorPalette.dark, ColorScheme.dark, "dark")] {
                let view = ThreadArtifactTemplateCard(template: template)
                    .padding(16).frame(width: 393)
                    .background(ThreadRNFeedStyle.threadCanvas(for: palette).color)
                    .environment(\.goatPalette, palette).environment(\.colorScheme, scheme)
                    .environment(\.threadUseArtifactTemplate, { _ in })
                let renderer = ImageRenderer(content: view)
                renderer.scale = 3
                let image = try XCTUnwrap(renderer.cgImage)
                let url = URL(fileURLWithPath: dir).appendingPathComponent("headless-artifact-template-card-\(suffix).png")
                let destination = try XCTUnwrap(CGImageDestinationCreateWithURL(url as CFURL, "public.png" as CFString, 1, nil))
                CGImageDestinationAddImage(destination, image, nil)
                XCTAssertTrue(CGImageDestinationFinalize(destination))
            }
        }
    }
}
