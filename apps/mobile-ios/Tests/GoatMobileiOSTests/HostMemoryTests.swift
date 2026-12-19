import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Memory client whose listing answers can be held and released by the test.
actor ScriptedMemoryClient: GoatLibraryClientProtocol {
    private var listings: [CheckedContinuation<HostMemorySnapshot, any Error>] = []
    private(set) var reads: [String] = []
    var documents: [String: String] = [:]

    func listingCount() -> Int { listings.count }

    func answerListing(_ index: Int, with snapshot: HostMemorySnapshot) {
        listings[index].resume(returning: snapshot)
    }

    func failListing(_ index: Int, with error: any Error) {
        listings[index].resume(throwing: error)
    }

    func waitForListings(_ count: Int) async {
        for _ in 0..<2_000 where listings.count < count { await Task.yield() }
    }

    nonisolated func loadLibraryProjects(machineID: String) async -> [LibraryProject] { [] }
    nonisolated func loadPhoneCapabilities(machineID: String) async throws -> [String]? { [goat2PhoneCapabilityHostMemory] }

    nonisolated func loadHostMemorySnapshot(machineID: String) async throws -> HostMemorySnapshot {
        try await withCheckedThrowingContinuation { continuation in
            Task { await self.enqueue(continuation) }
        }
    }

    private func enqueue(_ continuation: CheckedContinuation<HostMemorySnapshot, any Error>) {
        listings.append(continuation)
    }

    func readHostMemoryFile(machineID: String, path: String) async throws -> HostMemoryFileDocument {
        reads.append(path)
        guard let content = documents[path] else { throw HostMemoryLocalError.notFound }
        return HostMemoryFileDocument(path: path, content: content, bytes: content.utf8.count)
    }

    func setDocument(_ path: String, _ content: String) { documents[path] = content }
}

final class HostMemoryListingTests: XCTestCase {
    private let entries = [
        HostMemoryFileEntry(path: "work/goat.md", bytes: 10, title: "GOAT", subtitle: "Project"),
        HostMemoryFileEntry(path: "people/ada.md", bytes: 20, hasConflict: true),
        HostMemoryFileEntry(path: "work/pen.md", bytes: 30, provenance: "thread:42"),
        HostMemoryFileEntry(path: "index.md", bytes: 40, summary: "Start here"),
        HostMemoryFileEntry(path: "about.md", bytes: 50, title: "About me"),
    ]

    func testTopLevelListsFoldersFirstThenRootFiles() {
        let rows = HostMemoryListing.rows(for: entries, activeFolder: nil, searchQuery: "")
        XCTAssertEqual(rows, [
            .folder(name: "people", fileCount: 1, hasConflict: true),
            .folder(name: "work", fileCount: 2, hasConflict: false),
            .file(entry: entries[4], displayName: "About me", secondaryLabel: "about.md"),
            .file(entry: entries[3], displayName: "index.md", secondaryLabel: nil),
        ])
    }

    func testOpenFolderListsItsFilesByRelativeName() {
        let rows = HostMemoryListing.rows(for: entries, activeFolder: "work", searchQuery: "")
        XCTAssertEqual(rows, [
            .file(entry: entries[0], displayName: "GOAT", secondaryLabel: "goat.md · Project"),
            .file(entry: entries[2], displayName: "pen.md", secondaryLabel: nil),
        ])
    }

    func testSearchMatchesPathTitleSummaryAndProvenanceAcrossFolders() {
        XCTAssertEqual(HostMemoryListing.rows(for: entries, activeFolder: "people", searchQuery: "thread:42").map(\.id), ["file:work/pen.md"])
        XCTAssertEqual(HostMemoryListing.rows(for: entries, activeFolder: nil, searchQuery: "start").map(\.id), ["file:index.md"])
        XCTAssertEqual(HostMemoryListing.rows(for: entries, activeFolder: nil, searchQuery: " goat ").map(\.id), ["file:work/goat.md"])
        XCTAssertEqual(HostMemoryListing.rows(for: entries, activeFolder: nil, searchQuery: "zzz"), [])
    }

    func testByteFormatMatchesRN() {
        XCTAssertEqual(HostMemoryListing.formatBytes(-1), "0 B")
        XCTAssertEqual(HostMemoryListing.formatBytes(512), "512 B")
        XCTAssertEqual(HostMemoryListing.formatBytes(1_536), "1.5 KB")
        XCTAssertEqual(HostMemoryListing.formatBytes(2 * 1_048_576), "2.0 MB")
    }

    func testCountCopy() {
        XCTAssertEqual(HostMemoryBrowserModel.fileCountLabel(1), "1 memory file")
        XCTAssertEqual(HostMemoryBrowserModel.fileCountLabel(6), "6 memory files")
        XCTAssertEqual(HostMemoryBrowserModel.conflictLabel(2), "2 conflicts")
        XCTAssertEqual(HostMemoryBrowserModel.folderFileCountLabel(1), "1 file")
    }
}

final class HostMemoryReaderTests: XCTestCase {
    func testFrontMatterTitleIsUsedAndARepeatedFirstHeadingIsSkipped() {
        let view = HostMemoryReader.readView(of: "---\ntitle: \"About me\"\nkind: page\n---\n# About me\nHello\n")
        XCTAssertEqual(view.title, "About me")
        XCTAssertEqual(view.lines.map(\.text), ["Hello"])
    }

    func testFactCommentsBecomeBadgesOnTheBulletBelowAndAreHidden() {
        let view = HostMemoryReader.readView(of: "<!-- fact:1 observed:2026-12-02 src:thread -->\n- Likes tea <!-- superseded:2026-12-10 -->\n- Plain\n")
        XCTAssertEqual(view.lines.map(\.text), ["• Likes tea", "• Plain"])
        XCTAssertEqual(view.lines[0].meta, HostMemoryFactMeta(observed: nil, source: nil, superseded: "2026-12-10"))
        XCTAssertNil(view.lines[1].meta)

        let above = HostMemoryReader.readView(of: "<!-- observed:2026-12-02 src:thread -->\n* Bullet\n")
        XCTAssertEqual(above.lines.first?.meta, HostMemoryFactMeta(observed: "2026-12-02", source: "thread", superseded: nil))
    }

    func testCodeFencesKeepTheirTextAndMultiLineCommentsAreHidden() {
        let content = "Intro\n\n```swift\nlet x = 1 <!-- not a comment -->\n```\n<!-- hidden\nstill hidden -->\nAfter `<!-- code -->`\n\n\n"
            .replacingOccurrences(of: "`", with: "\u{60}")
        let view = HostMemoryReader.readView(of: content)
        XCTAssertEqual(view.lines.map(\.kind), [.text, .text, .code, .text])
        XCTAssertEqual(view.lines[2].text, "let x = 1 <!-- not a comment -->")
        XCTAssertEqual(view.lines[3].text, "After \u{60}<!-- code -->\u{60}")
    }

    func testHeadingsAndNumberedBullets() {
        let view = HostMemoryReader.readView(of: "## Status ##\n1. First\nText line\n")
        XCTAssertEqual(view.lines.map(\.kind), [.heading, .bullet, .text])
        XCTAssertEqual(view.lines.map(\.text), ["Status", "• First", "Text line"])
    }
}

@MainActor
final class HostMemoryBrowserModelTests: XCTestCase {
    private let files = [HostMemoryFileEntry(path: "me/profile.md", bytes: 12)]

    func testALateListingNeverReplacesANewerOne() async {
        let client = ScriptedMemoryClient()
        let model = HostMemoryBrowserModel(client: client, machineID: "a", machineLabel: "a")
        let first = Task { await model.connectionChanged(connected: true, supported: true) }
        await client.waitForListings(1)
        let second = Task { await model.load() }
        await client.waitForListings(2)
        await client.answerListing(1, with: HostMemorySnapshot(status: nil, files: files, available: true))
        _ = await second.value
        await client.answerListing(0, with: .unavailable)
        await first.value
        XCTAssertEqual(model.listState, .ready(available: true, status: nil, files: files))
    }

    func testFailureUsesTheHostMessageOrRNFallback() async {
        let client = ScriptedMemoryClient()
        let model = HostMemoryBrowserModel(client: client, machineID: "a", machineLabel: "a")
        let task = Task { await model.connectionChanged(connected: true, supported: true) }
        await client.waitForListings(1)
        await client.failListing(0, with: GoatCoreError.rpcFailure(message: "disk full"))
        await task.value
        guard case .error(let message) = model.listState else { return XCTFail("expected error") }
        XCTAssertFalse(message.isEmpty)
        XCTAssertEqual(HostMemoryBrowserModel.failureMessage(HostMemoryLocalError.notConnected, fallback: "x"), "Machine is not connected.")
    }

    func testReconnectReopensTheSameFileOnlyWhenItIsStillListed() async {
        let client = ScriptedMemoryClient()
        await client.setDocument("me/profile.md", "# Me")
        let model = HostMemoryBrowserModel(client: client, machineID: "a", machineLabel: "a")
        let connect = Task { await model.connectionChanged(connected: true, supported: true) }
        await client.waitForListings(1)
        await client.answerListing(0, with: HostMemorySnapshot(status: nil, files: files, available: true))
        await connect.value
        await model.openFile(path: "me/profile.md", title: nil)
        guard case .ready = model.reader else { return XCTFail("reader should be open") }

        await model.connectionChanged(connected: false, supported: true)
        XCTAssertEqual(model.reader, .loading(path: "me/profile.md", title: nil), "Offline keeps the reader's place")

        let back = Task { await model.connectionChanged(connected: true, supported: true) }
        await client.waitForListings(2)
        await client.answerListing(1, with: HostMemorySnapshot(status: nil, files: files, available: true))
        await back.value
        guard case .ready(let document, _) = model.reader else { return XCTFail("reader should reopen") }
        XCTAssertEqual(document.path, "me/profile.md")

        await model.connectionChanged(connected: false, supported: true)
        let gone = Task { await model.connectionChanged(connected: true, supported: true) }
        await client.waitForListings(3)
        await client.answerListing(2, with: HostMemorySnapshot(status: nil, files: [], available: true))
        await gone.value
        XCTAssertEqual(model.reader, .idle, "A file no longer listed is not read again")
    }

    func testADisconnectDuringAReconnectKeepsTheReaderPlace() async {
        let client = ScriptedMemoryClient()
        await client.setDocument("me/profile.md", "# Me")
        let model = HostMemoryBrowserModel(client: client, machineID: "a", machineLabel: "a")
        let connect = Task { await model.connectionChanged(connected: true, supported: true) }
        await client.waitForListings(1)
        await client.answerListing(0, with: HostMemorySnapshot(status: nil, files: files, available: true))
        await connect.value
        await model.openFile(path: "me/profile.md", title: nil)
        await model.connectionChanged(connected: false, supported: true)

        // Reconnect starts listing, then the link drops again before the listing answers (RN cleanup sets active = false).
        let reconnect = Task { await model.connectionChanged(connected: true, supported: true) }
        await client.waitForListings(2)
        await model.connectionChanged(connected: false, supported: true)
        await client.answerListing(1, with: HostMemorySnapshot(status: nil, files: files, available: true))
        await reconnect.value
        XCTAssertEqual(model.reader, .loading(path: "me/profile.md", title: nil), "The superseded reconnect must not close the reader")
    }

    func testFolderBackHeaderHidesWhileSearching() {
        let model = HostMemoryBrowserModel(client: UnattachedLibraryClient(), machineID: "a", machineLabel: "a")
        model.activeFolder = "work"
        XCTAssertTrue(model.canGoBackToFolderList(searchQuery: ""))
        XCTAssertFalse(model.canGoBackToFolderList(searchQuery: "x"))
    }
}
