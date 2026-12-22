import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

final class ThreadFeedLinkTests: XCTestCase {
    func testWorkspaceFileWithLine() {
        XCTAssertEqual(ThreadFeedLink.classify("src/main.swift:42"), .file(path: "src/main.swift", line: 42))
    }

    func testWebAndUntrustedPaths() {
        XCTAssertEqual(ThreadFeedLink.classify("https://example.com/a.png"), .web(URL(string: "https://example.com/a.png")!))
        XCTAssertEqual(ThreadFeedLink.classify("../../secret"), .file(path: "../../secret", line: nil))
        XCTAssertEqual(ThreadFeedLink.classify("custom://host/file"), .unsupported)
        XCTAssertEqual(ThreadFeedLink.classify("src/a.swift#L9"), .file(path: "src/a.swift", line: 9))
    }

    func testRNVectors() {
        // apps/mobile/src/lib/markdownLinks.test.ts:7-13,18-20,26-27,34-35,49-57,82-90
        // packages/goat2-client/src/shared/fileLinks.test.ts:86-91,110-116
        let cases: [(String, ThreadFeedLink)] = [
            // packages/shared/src/markdownLinks.test.ts:86-95,127-159
            ("C:%5Crepo%5Cimage.png", .file(path: "C:\\repo\\image.png", line: nil)),
            ("</D:/Programme/exampleapp/ChatMarkdown.tsx:1>", .file(path: "D:/Programme/exampleapp/ChatMarkdown.tsx", line: 1)),
            ("app/(marketing)/page.tsx:12", .file(path: "app/(marketing)/page.tsx", line: 12)),
            ("pages/posts/%5Bid%5D.tsx", .file(path: "pages/posts/[id].tsx", line: nil)),
            ("/chat/settings#L3", .unsupported),
            ("TODO:12", .unsupported),
            ("me@example.com", .unsupported),
            ("/tmp/claude-1000/%2E%2E%2E", .unsupported),
            ("\\foo.ts", .unsupported),
            ("pastexam/線性代數/exam_範例.pdf", .file(path: "pastexam/線性代數/exam_範例.pdf", line: nil)),
            ("Résumé%20final.pdf", .file(path: "Résumé final.pdf", line: nil)),
            ("資料.備份", .file(path: "資料.備份", line: nil)),
            ("Makefile", .file(path: "Makefile", line: nil)),
            ("Dockerfile:8", .file(path: "Dockerfile", line: 8)),
            ("src/", .file(path: "src/", line: nil)),
            ("docs/My Folder/", .file(path: "docs/My Folder/", line: nil)),
            ("//cdn.example.com/clip.mp4?sig=a%2fb#t=2", .web(URL(string: "https://cdn.example.com/clip.mp4?sig=a%2fb#t=2")!)),
            ("/tmp/clip%23one.mp4#t=2", .file(path: "/tmp/clip#one.mp4", line: nil)),
            ("file:///Users/alex/project/src/main.ts#L42C7", .file(path: "/Users/alex/project/src/main.ts", line: 42)),
            ("file://server/share/src/main.ts#L42C7", .file(path: "\\\\server\\share\\src\\main.ts", line: 42)),
            ("apps/mobile/src/index.ts:10", .file(path: "apps/mobile/src/index.ts", line: 10)),
            ("AGENTS.md", .file(path: "AGENTS.md", line: nil)),
            ("docs/My%20Folder/checklist.xml", .file(path: "docs/My Folder/checklist.xml", line: nil)),
            ("/chat/settings", .unsupported),
            ("file:///D:/Programme/exampleapp/OpenInPicker.tsx#L69", .file(path: "D:/Programme/exampleapp/OpenInPicker.tsx", line: 69)),
            ("file://localhost/home/me/notes.md", .file(path: "/home/me/notes.md", line: nil)),
            ("src/main.ts:12:5", .file(path: "src/main.ts", line: 12)),
            ("src/main.ts#L18C2", .file(path: "src/main.ts", line: 18)),
            ("src/main.ts:3#L18C2", .file(path: "src/main.ts", line: 3)),
            ("src/main.ts:0", .file(path: "src/main.ts", line: nil)),
            ("src/main.ts:42-64", .file(path: "src/main.ts", line: 42)),
            ("src/main.ts#L42-L64", .file(path: "src/main.ts", line: 42)),
        ]
        for (input, expected) in cases {
            XCTAssertEqual(ThreadFeedLink.classify(input), expected, "vector: \(input)")
        }
    }

    @MainActor
    func testFileNavigationRequiresRegisteredDestination() throws {
        let registry = GoatDestinationRegistry()
        let navigator = GoatNavigator(registry: registry, effects: GoatNavigatorEffects(dismissKeyboard: {}, selectionHaptic: {}), onUnregisteredRoute: { _ in })
        let thread = GoatThreadRef(environmentId: "env", threadId: "thread")
        XCTAssertNil(ThreadFeedNavigation.openFile(navigator: navigator, thread: thread))
        registry.register(.threadFile) { _ in Text("File") }
        let open = try XCTUnwrap(ThreadFeedNavigation.openFile(navigator: navigator, thread: thread))
        open("src/a.swift", 9)
        XCTAssertEqual(navigator.path.last, .threadFile(GoatFilesContext(thread), path: "src/a.swift", line: 9))
    }
}
