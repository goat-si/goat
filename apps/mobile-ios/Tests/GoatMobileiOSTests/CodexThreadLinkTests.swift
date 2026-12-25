import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// The vectors of `crates/goat2-client-markdown/tests/codex_thread_links.rs`, and what a tap on such a link opens.
@MainActor
final class CodexThreadLinkTests: XCTestCase {
    private struct Vectors: Decodable {
        struct Href: Decodable { let href: String; let thread: String? }
        struct Bare: Decodable { let text: String; let link: String? }
        let hrefs: [Href], bare: [Bare]
    }

    private static let session = "019a2b3c-4d5e-7f60-8a9b-0c1d2e3f4a5b"
    private static let link = "codex://threads/" + session

    private func vectors() throws -> Vectors {
        let root = (0..<5).reduce(URL(fileURLWithPath: #filePath)) { url, _ in url.deletingLastPathComponent() }
        let file = root.appendingPathComponent("crates/goat2-client-markdown/tests/fixtures/codex-thread-links.json")
        return try JSONDecoder().decode(Vectors.self, from: Data(contentsOf: file))
    }

    private func threads(in markdown: String) -> [String] {
        InlineMarkdownParser.parse(markdown).compactMap { span in
            guard case .threadReference(_, let url) = span else { return nil }
            return URL(string: url).flatMap(ThreadInlineMarkdownRenderer.extractThreadID)
        }
    }

    func testOnlyALinkToASessionNamesAThread() throws {
        for item in try vectors().hrefs {
            XCTAssertEqual(CodexThreadLink.threadID(ofLink: item.href), item.thread, item.href)
            XCTAssertEqual(threads(in: "[Fix login](\(item.href))").first, item.thread, item.href)
        }
    }

    func testABareLinkIsFoundInText() throws {
        for item in try vectors().bare {
            XCTAssertEqual(threads(in: item.text).first, item.link.flatMap(CodexThreadLink.threadID), item.text)
        }
    }

    private func thread(_ id: String, machine: String = "studio", session: String? = nil) -> ThreadSummary {
        var thread = ThreadSummary(
            id: HostScopedThreadID.format(environmentID: machine, threadID: id), title: id, projectName: "", machineName: machine,
            previewText: "", runState: .idle, unreadCount: 0, isPinned: false, machineID: machine
        )
        thread.codexSessionID = session
        return thread
    }

    private func open(_ threads: [ThreadSummary]) -> WorkspaceViewModel.LinkedThreadResolution {
        WorkspaceViewModel.resolveLinkedThread(
            threadID: "codex-" + Self.session, currentEnvironmentID: "studio", threads: threads, machines: []
        )
    }

    func testTheImportedThreadOpensBeforeOneThatRunsOnTheSession() {
        let imported = thread("codex-" + Self.session), running = thread("thr_a", session: Self.session)
        XCTAssertEqual(open([running, imported]), .resolved(GoatThreadRef(environmentId: "studio", threadId: imported.id)))
        XCTAssertEqual(open([running, thread("thr_b")]), .resolved(GoatThreadRef(environmentId: "studio", threadId: running.id)))
        let remote = thread("thr_c", machine: "mini", session: Self.session)
        XCTAssertEqual(open([remote]), .resolved(GoatThreadRef(environmentId: "mini", threadId: remote.id)))
        XCTAssertEqual(open([running, remote]), .ambiguous)
        XCTAssertEqual(open([]), .resolved(GoatThreadRef(environmentId: "studio", threadId: "codex-" + Self.session)))
    }

    func testACardKeepsTheSessionOnlyForCodex() {
        XCTAssertEqual(CodexThreadLink.sessionID(ofEngine: ["driver": "codex", "id": Self.session.uppercased()]), Self.session)
        XCTAssertNil(CodexThreadLink.sessionID(ofEngine: ["driver": "claudeAgent", "id": Self.session]))
        XCTAssertNil(CodexThreadLink.sessionID(ofEngine: nil))
    }
}
