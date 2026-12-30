import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Build 26 lane I3: terminal sizing, words and clipboard writes, live view keys and tabs, and saving, editing and drawing
/// artifacts. Full-screen MCP apps are in Build26McpAppFullscreenTests, and the real terminal surface in
/// Build26TerminalSurfaceTests (simulator only).
@MainActor
final class Build26TerminalLiveViewArtifactsTests: XCTestCase {

    // MARK: - BT-14 Clipboard writes

    private func osc52(_ text: String, target: String = "c", end: String = "\u{07}") -> Data {
        Data("\u{1B}]52;\(target);\(Data(text.utf8).base64EncodedString())\(end)".utf8)
    }

    func testAProgramsCopyIsReadWholeOrInPieces() {
        var scanner = TerminalOSC52Scanner()
        XCTAssertEqual(scanner.scan(osc52("안녕하세요 🚀")), ["안녕하세요 🚀"])
        XCTAssertEqual(scanner.scan(osc52("st", target: "", end: "\u{1B}\\")), ["st"])
        XCTAssertEqual(scanner.scan(osc52("a") + Data("text".utf8) + osc52("b", target: "pc")), ["a", "b"])
        var collected: [String] = []
        for byte in Data("before".utf8) + osc52("split", end: "\u{1B}\\") + Data("after".utf8) { collected += scanner.scan(Data([byte])) }
        XCTAssertEqual(collected, ["split"])
    }

    func testReadsClearsAndBadPayloadsAreRefused() {
        var scanner = TerminalOSC52Scanner()
        for refused in ["52;c;?", "52;;?", "52;c;", "52;c;!", "52;c;YQ", "52;c;YR==", "52;x;YQ==", "52;c;/w==", "8;;https://a.b", "520;c;YQ=="] {
            XCTAssertEqual(scanner.scan(Data("\u{1B}]\(refused)\u{07}".utf8)), [], refused)
        }
        XCTAssertEqual(scanner.scan(Data("\u{1B}]52;c;YQ\u{18}==\u{07}".utf8)), [], "CAN ends the sequence")
        XCTAssertEqual(scanner.scan(osc52("ok")), ["ok"], "the scanner recovers")
    }

    /// The last byte of these syllables is a C1 control in 8-bit terminals.
    func testKoreanTextNeverStartsOrEndsACopy() {
        var scanner = TerminalOSC52Scanner()
        XCTAssertEqual(scanner.scan(Data("핝52;c;YQ==\u{07}".utf8)), [])
        XCTAssertEqual(scanner.scan(Data("\u{1B}]52;c;YQ==한\u{07}".utf8)), [])
    }

    func testReplayedOrUnwatchedCopiesStayOffTheClipboard() {
        var clipboard = TerminalProgramClipboard()
        XCTAssertNil(clipboard.output(osc52("old"), isLive: false, isWatched: true))
        XCTAssertNil(clipboard.output(osc52("hidden"), isLive: true, isWatched: false))
        XCTAssertNil(clipboard.output(Data("\u{1B}]52;c;YQ".utf8), isLive: true, isWatched: true))
        XCTAssertNil(clipboard.output(Data(), isLive: false, isWatched: true), "a replay drops the half-read copy")
        XCTAssertNil(clipboard.output(Data("==\u{07}".utf8), isLive: true, isWatched: true))
        XCTAssertEqual(clipboard.output(osc52("one") + osc52("two"), isLive: true, isWatched: true), "two")
    }

    // MARK: - BT-07 Keys

    func testKeysMatchTheHostContract() {
        let down = LiveGoatCoreClient.encodeLiveViewInputEvent(.key(action: .down, key: .enter))
        XCTAssertEqual(down as NSDictionary, [
            "type": "key", "action": "down", "key": "Enter", "code": "Enter", "keyCode": 13, "text": "\r", "modifiers": 0,
        ] as NSDictionary)
        let up = LiveGoatCoreClient.encodeLiveViewInputEvent(.key(action: .up, key: .enter))
        XCTAssertNil(up["text"])
        let codes = Dictionary(uniqueKeysWithValues: RemoteBrowserKey.allCases.map { ($0.rawValue, $0.keyCode) })
        XCTAssertEqual(codes, [
            "Enter": 13, "Backspace": 8, "Tab": 9, "Escape": 27, "ArrowLeft": 37, "ArrowUp": 38, "ArrowRight": 39, "ArrowDown": 40,
        ])
        XCTAssertEqual(Set(RemoteBrowserKey.row), Set(RemoteBrowserKey.allCases))
        XCTAssertNil(LiveGoatCoreClient.encodeLiveViewInputEvent(.key(action: .down, key: .tab))["text"])
    }

    // MARK: - BT-08 Tabs

    func testViewOnlyPhonesCannotOpenPages() async throws {
        let service = PreviewRemoteBrowserService(tabs: [], liveAccess: .viewOnly)
        let model = RemoteBrowserViewModel(service: service, threadId: "thread")
        await model.load()
        XCTAssertFalse(model.showsOpenPage)
        XCTAssertFalse(model.opensNewTab)
        model.teardown()
    }

    // MARK: - RP-02 Save

    func testARetryAfterALostAnswerReusesItsRequest() async throws {
        let client = EditableArtifactsClient()
        let ledger = ArtifactSaveLedger()
        let target = ArtifactSaveTarget(client: client, machineID: "env-1", threadID: "thr-1")
        let content = ArtifactSaveContent(code: "let a = 1", language: "swift")
        let key = ArtifactSaveLedger.key(content, machineID: "env-1", threadID: "thr-1")
        client.failure = ArtifactsClientError.host(message: "timed out")
        let first = await ledger.save(content, to: target)
        XCTAssertNil(first)
        XCTAssertEqual(ledger.state(for: key), .failed("Couldn't save the artifact: timed out"))
        client.failure = nil
        let saved = await ledger.save(content, to: target)
        XCTAssertEqual(ledger.state(for: key), .saved(try XCTUnwrap(saved)))
        _ = await ledger.save(content, to: target)
        XCTAssertEqual(client.creates.count, 2, "a saved block is opened, never saved again")
        XCTAssertEqual(Set(client.creates.map(\.requestKey)).count, 1)
        XCTAssertEqual(client.creates.last?.threadID, "thr-1")
    }

    // MARK: - RP-02 Edit

    private func editor() async -> (ArtifactViewerModel, EditableArtifactsClient) {
        let client = EditableArtifactsClient()
        let model = ArtifactViewerModel(
            route: ArtifactViewerRoute(machineID: "env-1", machineLabel: "Studio", artifactID: "art-1"), client: client)
        await model.start(connected: true, connecting: false)
        return (model, client)
    }

    func testAnEditIsSavedOverTheVersionItStartedFrom() async throws {
        let (model, client) = await editor()
        model.beginEditing()
        XCTAssertEqual(model.sheet, .edit)
        XCTAssertFalse(model.canSaveDraft, "nothing has changed yet")
        model.draft?.text = "mine"
        let saved = await model.saveDraft()
        XCTAssertTrue(saved)
        XCTAssertEqual(client.updates.map(\.expectedVersion), [1])
        XCTAssertNil(model.draft)
        XCTAssertNil(model.sheet)
        XCTAssertEqual(model.text, .ready(text: "mine", source: .live))
        XCTAssertEqual(model.version, 2)
    }

    /// Build 33: the editor stays open for text typed while the save runs. It was thrown away before.
    func testTypingDuringASaveStaysInTheEditor() async throws {
        let (model, client) = await editor()
        model.beginEditing()
        model.draft?.text = "mine"
        client.duringUpdate = { await MainActor.run { model.draft?.text = "mine and more" } }
        let saved = await model.saveDraft()
        XCTAssertTrue(saved)
        XCTAssertEqual(client.currentText, "mine")
        XCTAssertEqual(model.draft?.text, "mine and more")
        XCTAssertEqual(model.sheet, .edit)
        XCTAssertTrue(model.canSaveDraft)
        client.duringUpdate = nil
        let savedAgain = await model.saveDraft()
        XCTAssertTrue(savedAgain)
        XCTAssertEqual(client.currentText, "mine and more")
        XCTAssertEqual(client.updates.map(\.expectedVersion), [1, 2], "it goes on from the version just written")
        XCTAssertNil(model.draft)
        XCTAssertNil(model.sheet)
    }

    /// Before the fix a save always named the newest version it had heard of, so it could write over unseen work.
    func testAnEditNeverWritesOverUnseenWork() async throws {
        let (model, client) = await editor()
        model.beginEditing()
        model.draft?.text = "mine"
        client.saveElsewhere("theirs")
        await model.start(connected: true, connecting: false)
        XCTAssertEqual(model.newerVersionThanDraft, 2)
        let saved = await model.saveDraft()
        XCTAssertFalse(saved)
        XCTAssertEqual(client.updates.map(\.expectedVersion), [1])
        XCTAssertEqual(client.currentText, "theirs")
        XCTAssertEqual(model.draft?.text, "mine")
        XCTAssertEqual(model.draft?.hasConflict, true)
        XCTAssertFalse(model.canSaveDraft)

        await model.openLatest()
        XCTAssertEqual(model.draft?.latest, ArtifactDraft.Latest(version: 2, text: "theirs"))
        XCTAssertEqual(model.draft?.text, "mine", "both texts are there to compare")
        model.keepDraft()
        let kept = await model.saveDraft()
        XCTAssertTrue(kept)
        XCTAssertEqual(client.updates.map(\.expectedVersion), [1, 2])
        XCTAssertEqual(client.currentText, "mine")
    }

    func testTheLatestCanReplaceTheDraft() async throws {
        let (model, client) = await editor()
        model.beginEditing()
        model.draft?.text = "mine"
        client.saveElsewhere("theirs")
        _ = await model.saveDraft()
        await model.openLatest()
        model.useLatest()
        XCTAssertEqual(model.draft?.text, "theirs")
        XCTAssertEqual(model.draft?.base, 2)
        XCTAssertEqual(model.draft?.hasConflict, false)
    }

    func testAFailedSaveKeepsTheTextAndItsRequest() async throws {
        let (model, client) = await editor()
        model.beginEditing()
        model.draft?.text = "mine"
        client.failure = ArtifactsClientError.host(message: "timed out")
        _ = await model.saveDraft()
        XCTAssertEqual(model.draft?.errorMessage, "timed out")
        XCTAssertEqual(model.draft?.text, "mine")
        client.failure = nil
        let saved = await model.saveDraft()
        XCTAssertTrue(saved)
        XCTAssertEqual(client.updates.count, 2)
        XCTAssertEqual(Set(client.updates.map(\.requestKey)).count, 1)
    }

    // MARK: - I-18 and I-21 Terminal links

    private func destinations(_ link: String, _ context: TerminalLinkContext, except refused: Set<String> = []) throws -> [TerminalLinkDestination] {
        TerminalLinks.destinations(for: try XCTUnwrap(URL(string: link)), context: context) { destination in
            switch destination {
            case .pullRequest: !refused.contains("pr")
            case .issue: !refused.contains("issue")
            case .computerPage: !refused.contains("live")
            case .web, .unreachable: true
            }
        }
    }

    private var linkContext: TerminalLinkContext {
        TerminalLinkContext(thread: GoatThreadRef(environmentId: "env-1", threadId: "thr-1"), projectID: "prj", cwd: "/w", machineName: "Studio")
    }

    func testLocalhostMeansTheThreadsComputer() throws {
        let link = "http://localhost:3000/app?x=1"
        let page = try XCTUnwrap(URL(string: link))
        XCTAssertEqual(try destinations(link, linkContext), [.computerPage(page)], "over a relay it opens there")
        var direct = linkContext
        direct.directHost = "100.64.1.2"
        XCTAssertEqual(try destinations(link, direct), [.computerPage(page), .web(try XCTUnwrap(URL(string: "http://100.64.1.2:3000/app?x=1")))])
        direct.directHost = "fd7a::1"
        XCTAssertEqual(try destinations(link, direct).last, .web(try XCTUnwrap(URL(string: "http://[fd7a::1]:3000/app?x=1"))))
        XCTAssertEqual(try destinations(link, linkContext, except: ["live"]), [.unreachable(address: "localhost:3000")])
        for loopback in ["http://127.0.0.1:5173", "http://0.0.0.0:80", "http://[::1]:8080", "http://app.localhost", "http://127.9.9.9"] {
            XCTAssertTrue(TerminalLinks.isLoopback(try XCTUnwrap(URL(string: loopback))), loopback)
        }
        for other in ["http://localhost.example.com", "http://192.168.0.2", "https://127.example.com"] {
            XCTAssertFalse(TerminalLinks.isLoopback(try XCTUnwrap(URL(string: other))), other)
        }
    }

    func testOnlyAPrivateAddressStandsInForLocalhost() {
        for (address, host) in [
            ("192.168.0.5:4477", "192.168.0.5"), ("100.101.2.3:443", "100.101.2.3"), ("[fd7a:115c::1]:443", "fd7a:115c::1"),
            ("studio.local", "studio.local"), ("studio.tail1.ts.net:443", "studio.tail1.ts.net"),
        ] { XCTAssertEqual(TerminalLinks.privateHost(ofAddress: address), host) }
        for address in ["", "Hub", "via Studio", "203.0.113.9:443", "relay.example.com", "100.200.1.1", "[2001:db8::1]:443"] {
            XCTAssertNil(TerminalLinks.privateHost(ofAddress: address), address)
        }
    }

    // MARK: - Evidence pictures

    static var root: URL {
        URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
    }

    static func source(_ path: String) throws -> String {
        try String(contentsOf: root.appendingPathComponent("Sources/" + path), encoding: .utf8)
    }
}

/// One text artifact that checks `expectedVersion` as the host does.
private final class EditableArtifactsClient: GoatArtifactsClientProtocol, @unchecked Sendable {
    struct Create { let kind: String, threadID: String?, requestKey: String }
    struct Update { let expectedVersion: Int, requestKey: String }

    private let lock = NSLock()
    private var texts = ["original"]
    private var createLog: [Create] = []
    private var updateLog: [Update] = []
    private var nextFailure: ArtifactsClientError?
    private var updateHook: (@Sendable () async -> Void)?

    /// Runs while a save is on its way.
    var duringUpdate: (@Sendable () async -> Void)? {
        get { lock.withLock { updateHook } }
        set { lock.withLock { updateHook = newValue } }
    }
    var creates: [Create] { lock.withLock { createLog } }
    var updates: [Update] { lock.withLock { updateLog } }
    var currentText: String { lock.withLock { texts[texts.count - 1] } }
    var failure: ArtifactsClientError? {
        get { lock.withLock { nextFailure } }
        set { lock.withLock { nextFailure = newValue } }
    }

    func saveElsewhere(_ text: String) { lock.withLock { texts.append(text) } }

    private func version(_ number: Int) -> ArtifactVersionRecord {
        ArtifactVersionRecord(artifactId: "art-1", version: number, versionId: "ver-\(number)", contentSha256: "sha-\(number)",
                              rawBytes: 1, pinned: false, change: "Edited", createdAt: Date(timeIntervalSince1970: 0))
    }

    private var record: ArtifactRecord {
        ArtifactRecord(artifactId: "art-1", title: "Plan", kind: "markdown", latestVersion: texts.count,
                       latestVersionId: "ver-\(texts.count)", updatedAt: Date(timeIntervalSince1970: 0), createdAt: Date(timeIntervalSince1970: 0))
    }

    func listArtifacts(machineID: String) async throws -> [ArtifactRecord] { lock.withLock { [record] } }
    func getArtifact(machineID: String, artifactID: String) async throws -> ArtifactDetail {
        lock.withLock { ArtifactDetail(artifact: record, versions: (1...texts.count).reversed().map(version)) }
    }
    func readArtifactText(machineID: String, artifactID: String, version number: Int) async throws -> ArtifactText {
        lock.withLock { ArtifactText(artifact: record, version: version(number), text: texts[number - 1]) }
    }
    func setArtifactPinned(machineID: String, artifactID: String, version: Int, pinned: Bool) async throws -> ArtifactDetail { throw ArtifactsClientError.unavailable }
    func renameArtifact(machineID: String, artifactID: String, title: String) async throws -> ArtifactDetail { throw ArtifactsClientError.unavailable }
    func setArtifactStarred(machineID: String, artifactID: String, starred: Bool) async throws -> ArtifactDetail { throw ArtifactsClientError.unavailable }
    func deleteArtifact(machineID: String, artifactID: String, expectedVersion: Int) async throws { throw ArtifactsClientError.unavailable }
    func restoreArtifact(machineID: String, artifactID: String, version: Int, expectedVersion: Int) async throws -> ArtifactWrite { throw ArtifactsClientError.unavailable }

    func createArtifact(machineID: String, title: String, kind: String, text: String, projectID: String?, threadID: String?, requestKey: String) async throws -> ArtifactWrite {
        try lock.withLock {
            createLog.append(Create(kind: kind, threadID: threadID, requestKey: requestKey))
            if let nextFailure { throw nextFailure }
            return ArtifactWrite(artifact: record, version: version(1))
        }
    }

    func updateArtifact(machineID: String, artifactID: String, expectedVersion: Int, text: String, requestKey: String) async throws -> ArtifactWrite {
        await duringUpdate?()
        return try lock.withLock {
            updateLog.append(Update(expectedVersion: expectedVersion, requestKey: requestKey))
            if let nextFailure { throw nextFailure }
            guard expectedVersion == texts.count else { throw ArtifactsClientError.versionConflict(message: "version_conflict") }
            texts.append(text)
            return ArtifactWrite(artifact: record, version: version(texts.count))
        }
    }
}
