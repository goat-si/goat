import SwiftUI
import XCTest
#if canImport(UIKit)
import UIKit
#endif
@testable import GoatMobileiOSCore

/// What only shows once the lanes of Build 24 are together.
@MainActor
final class Build24IntegrationTests: XCTestCase {
    private typealias Style = RustRichMarkdownStyle
    private static let env = "env-1"

    // MARK: - A card keeps what the host said about it

    private func framesWithTwoPinnedCards() throws -> LiveGoatCoreClientFrames {
        let frames = LiveGoatCoreClientFrames()
        let cards: [[String: Any]] = [("first", "a", "2026-12-20T10:00:00Z"), ("second", "b", "2026-12-20T12:00:00Z")].map { id, key, updated in
            [
                "id": id, "kind": "user", "title": id, "status": "running", "activeRunId": "run-\(id)", "unread": true, "pinnedAt": "2026-12-20T09:00:00Z",
                "pinOrderKey": key, "createdAt": "2026-12-20T09:00:00Z", "updatedAt": updated, "appliedSeq": 41, "cardSeq": 41,
                "engine": ["providerInstanceId": "work"],
            ]
        }
        emit(["type": "cards_changed", "cards": cards], to: frames)
        XCTAssertEqual(frames.pinnedEntriesInOrder(forMachineID: Self.env).compactMap(\.pinOrderKey), ["a", "b"])
        return frames
    }

    private func emit(_ frame: [String: Any], to frames: LiveGoatCoreClientFrames) {
        frames.handleInboundFrame(
            environmentID: Self.env, socketID: "sock", rawJSON: LiveGoatCoreClientProjections.encodeJSON(frame), machineNameLookup: { _ in "Studio" }
        )
    }

    private func entry(_ id: String, in frames: LiveGoatCoreClientFrames) throws -> LiveGoatCoreClientFrames.CardEntry {
        try XCTUnwrap(frames.lock.withLock { frames.cardsByEnv[Self.env]?["\(Self.env)::\(id)"] })
    }

    func testReadingAThreadKeepsTheRestOfItsCard() throws {
        let frames = try framesWithTwoPinnedCards()
        let before = try entry("first", in: frames)
        XCTAssertEqual(before.activeRunID, "run-first")
        XCTAssertEqual(before.appliedSeq, 41)
        frames.markCardLocallyRead(scopedID: "\(Self.env)::first", visitedAtMs: 1_900_000_000_000)
        let after = try entry("first", in: frames)
        XCTAssertEqual(after, before.replacing(summary: after.summary))
        XCTAssertEqual(after.summary.unreadCount, 0)
        XCTAssertEqual(frames.pinnedEntriesInOrder(forMachineID: Self.env).map(\.scopedID), ["\(Self.env)::first", "\(Self.env)::second"])
    }

    /// A card that came through a Hub must not turn into one of the Hub's own.
    func testReadingARelayedThreadKeepsItRelayed() throws {
        let frames = try framesWithTwoPinnedCards()
        let id = "\(Self.env)::first", direct = try entry("first", in: frames)
        let relayed = LiveGoatCoreClientFrames.CardEntry(
            summary: direct.summary, updatedMs: direct.updatedMs, appliedSeq: 41, activeRunID: "run-first", metadata: direct.metadata,
            isDirect: false, transportEnvironmentID: "hub", pinOrderKey: "a"
        )
        frames.lock.withLock { frames.cardsByEnv = ["hub": [id: relayed]] }
        frames.markCardLocallyRead(scopedID: id, visitedAtMs: 1_900_000_000_000)
        let after = try XCTUnwrap(frames.lock.withLock { frames.cardsByEnv["hub"]?[id] })
        XCTAssertEqual(after, relayed.replacing(summary: after.summary))
        XCTAssertFalse(after.isDirect)
    }

    func testLearningAProvidersNameKeepsTheRestOfTheCard() throws {
        let frames = try framesWithTwoPinnedCards()
        let before = try entry("first", in: frames)
        emit(["type": "providers", "subId": "p", "providers": [["instanceId": "work", "driver": "codex", "label": "Work", "ready": true]]], to: frames)
        let after = try entry("first", in: frames)
        XCTAssertEqual(after.summary.providerID, "codex")
        XCTAssertNotEqual(before.summary.providerID, "codex")
        XCTAssertEqual(after, before.replacing(summary: after.summary))
        XCTAssertEqual(frames.pinnedEntriesInOrder(forMachineID: Self.env).compactMap(\.pinOrderKey), ["a", "b"])
    }

    // MARK: - A removed machine leaves nothing behind

    /// A message cut off during its upload waits in the journal. Its machine is removed, then paired again.
    func testAnInterruptedUploadIsNotSentAfterItsMachineWasRemoved() async throws {
        let folder = temporaryFolder(), original = UploadingSendJournal.shared
        defer { UploadingSendJournal.current.withLock { $0 = original } }
        let photo = folder.appendingPathComponent("photo.png")
        try Data("photo".utf8).write(to: photo)
        let earlier = UploadingSendJournal(directory: folder)
        for (entry, env) in [("outbox-gone", Self.env), ("outbox-kept", "env-2")] {
            try earlier.begin(
                entryID: entry, clientRequestID: "cid-\(entry)", environmentID: env, scopeID: "thr-1", payload: ["threadId": "thr-1", "text": "old"],
                attachments: [ComposerAttachmentItem(id: "p", fileName: "photo.png", mimeType: "image/png", sizeLabel: "5 B", localURI: photo.absoluteString)]
            )
        }
        UploadingSendJournal.current.withLock { $0 = UploadingSendJournal(directory: folder) }
        let bridge = FakeNativeClientBridge(), machines = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        machines.savePairedMachines([Self.env, "env-2"].map { env in
            PersistedPairedMachineRecord(
                environmentID: env, nodeID: "node-\(env)", displayName: env, remoteNoisePubB64: Data(repeating: 0x42, count: 32).base64EncodedString(),
                relays: ["https://relay.example.test"], direct: [], hostAddress: "", routeKindRaw: "pen_relay"
            )
        })
        let client = LiveGoatCoreClient(bridge: bridge, identity: .preview, machineStore: machines, enableNetworkMonitor: false)
        _ = try await client.removeMachine(id: Self.env)
        var offered: [String] = []
        UploadingSendJournal(directory: folder).recover { offered.append($0.entryID); return false }
        XCTAssertEqual(offered, ["outbox-kept"], "Nothing old is left to send, and the other machine keeps its message")
        UploadingSendJournal.shared.recover { offered.append($0.entryID); return false }
        XCTAssertEqual(offered, ["outbox-kept", "outbox-kept"], "Also in the run that removed the machine")
        XCTAssertEqual(try FileManager.default.contentsOfDirectory(atPath: folder.appendingPathComponent("attachments").path), ["uploading-outbox-kept"])
    }

    /// Drafts of earlier builds moved to one key per thread, and their files stayed in the folder of the old key.
    func testRemovingAMachineDeletesTheFilesOfItsOldDrafts() throws {
        let folder = temporaryFolder(), photo = folder.appendingPathComponent("photo.png"), file = folder.appendingPathComponent("drafts.json")
        try Data("photo".utf8).write(to: photo)
        let item = ComposerAttachmentItem(id: "p", fileName: "photo.png", mimeType: "image/png", sizeLabel: "5 B", localURI: photo.absoluteString)
        let earlier = ComposerDraftStore(fileURL: file, scheduler: { _, _ in })
        for key in ["m::thr-1", "n::thr-1"] { earlier.setDraft("text", attachments: [item], for: key) }
        earlier.flush()
        func saved(_ store: ComposerDraftStore, _ machine: String) throws -> URL? {
            try store.draft(for: ComposerDraftStore.key(environmentID: machine, threadID: "thr-1"))?.attachments.first
                .map { try XCTUnwrap(URL(string: $0.localURI)) }
        }
        let store = ComposerDraftStore(fileURL: file, scheduler: { _, _ in })
        let gone = try XCTUnwrap(saved(store, "m")), kept = try XCTUnwrap(saved(store, "n"))
        XCTAssertTrue(FileManager.default.fileExists(atPath: gone.path))
        store.removeDrafts(environmentID: "m")
        XCTAssertNil(try saved(store, "m"))
        XCTAssertFalse(FileManager.default.fileExists(atPath: gone.path))
        XCTAssertTrue(FileManager.default.fileExists(atPath: kept.path))
    }

    private func temporaryFolder() -> URL {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent("b24-int-\(UUID().uuidString)", isDirectory: true)
        try? FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        addTeardownBlock { try? FileManager.default.removeItem(at: folder) }
        return folder
    }

    // MARK: - The host's code decides whether a terminal failed for good

    func testTheCodeOfATerminalErrorDecidesOverItsWords() async throws {
        let outage: [String: Any] = ["code": "remote_unreachable", "message": "The machine went away"]
        let final: [String: Any] = ["code": "terminal_error", "message": "t1 is offline or unreachable"]
        for (fields, isOutage) in [(outage, true), (["error": outage], true), (final, false), (["error": final], false)] {
            let frames = LiveGoatCoreClientFrames()
            let stream = frames.botSettings.terminalOutput.subscribeEvents(subID: "s", environmentID: Self.env, remoteNodeID: "peer", rawTerminalID: "t1", onCancel: {})
            emit(fields.merging(["type": "error", "subId": "s"]) { $1 }, to: frames)
            do {
                for try await event in stream { XCTFail("A failed attach reports nothing first: \(event)") }
                XCTFail("The stream ends with an error")
            } catch { XCTAssertEqual(error is LiveTerminalStreamDisconnectError, isOutage, "\(fields)") }
        }
    }

    // MARK: - A table cell with a formula and styled text

    func testACellWithAFormulaKeepsBoldStruckText() {
        let spans: [MarkdownInlineSpan] = [.strikethrough("mmmmmmmmmmmm"), .text(" "), .inlineMath("x")]
        func width(_ styles: MarkdownSpanStyles) -> CGFloat {
            let cell = NativeInlineMathCellText(source: "", spans: spans, styles: styles, fontSize: 14, width: 300, canOpenFeedFile: true)
                .environment(\.threadFeedStaticRendering, true).fixedSize()
            #if canImport(UIKit)
            return UIHostingController(rootView: cell).sizeThatFits(in: CGSize(width: 1_000, height: 1_000)).width
            #else
            return NSHostingView(rootView: cell).fittingSize.width
            #endif
        }
        XCTAssertGreaterThan(width([0: Style.strong | Style.strikethrough]), width([:]) + 1)
    }

    // MARK: - A bot's reply that ended inside a code block

    /// Only the open fence settles. The blocks inside lists and quotes and the styles of the text stay.
    func testASettledReplyKeepsEverythingElseItsMarkdownSays() {
        var parsed = RustRichMarkdownParsedDocument.empty
        parsed.blocks = MarkdownBlockParser.parse("- Step\n\nText")
        parsed.trailingFenceOpen = true
        parsed.inlineStylesByBlockID = [1: [0: Style.strong]]
        parsed.listItemStylesByBlockID = [2: [[0: Style.emphasis]]]
        parsed.listItemColumnMarkersByBlockID = [2: ["10."]]
        parsed.containerChildBlocksByBlockID = [2: MarkdownBlockParser.parse("Step")]
        var expected = parsed
        expected.trailingFenceOpen = false
        XCTAssertEqual(GoatBotReplyDocument.settled(parsed), expected)
    }

    #if canImport(UIKit)
    func testTheLiveCellWithAFormulaKeepsItsStyles() throws {
        let spans: [MarkdownInlineSpan] = [
            .strikethrough("gone"), .link(label: "code", urlString: "https://goat.si"), .inlineCode("old"), .text("plain"), .inlineMath("x"),
        ]
        let text = ThreadInlineMarkdownRenderer.uiAttributedString(
            from: spans, styles: [0: Style.strong | Style.emphasis | Style.strikethrough, 1: Style.code | Style.strikethrough, 2: Style.strikethrough],
            font: ThreadSelectableFontSpec(size: 14, bold: false), menuLinks: [], palette: .light, baseColor: .black, inlineCodeBackground: .gray,
            chipBackground: .gray, lineSpacing: 0, canOpenFeedFile: true, canOpenFeedMedia: false
        )
        func attributes(_ part: String) -> [NSAttributedString.Key: Any] {
            text.attributes(at: (text.string as NSString).range(of: part).location, effectiveRange: nil)
        }
        func traits(_ part: String) throws -> UIFontDescriptor.SymbolicTraits {
            try XCTUnwrap(attributes(part)[.font] as? UIFont).fontDescriptor.symbolicTraits
        }
        XCTAssertTrue(try traits("gone").isSuperset(of: [.traitBold, .traitItalic]))
        XCTAssertTrue(try traits("code").contains(.traitMonoSpace))
        XCTAssertNotNil(attributes("code")[.backgroundColor])
        XCTAssertNotNil(attributes("code")[.link])
        for part in ["gone", "code", "old"] { XCTAssertNotNil(attributes(part)[.strikethroughStyle], part) }
        XCTAssertNil(attributes("plain")[.strikethroughStyle])
        XCTAssertNotNil(attributes("\u{FFFC}")[.attachment] as? NativeInlineMathAttachment)
    }
    #endif

    // MARK: - No made-up face in the Threads tab

    #if os(macOS)
    /// On a cold launch the saved bots have no faces. The open Bots fold then shows a neutral circle for a computer's bot.
    func testTheThreadsTabShowsNoMadeUpFace() async throws {
        let unknown = "b24-unknown", known = "b24-known", machine = "b24-machine"
        guard case .preset(_, let madeUp) = BotFaceResolvedPresentation.resolve(face: nil, botID: unknown, isMain: false) else {
            return XCTFail("A bot without a face gets a drawn one")
        }
        let snapshot = WorkspaceSnapshot(
            accountInitials: "G", activeMachine: nil,
            machines: [MachineSummary(id: machine, name: "Studio", transportLabel: "Direct LAN", status: .online, activeThreadCount: 2)],
            bots: [
                bot(known, machine: machine, face: BotFaceDescriptor(shape: "round", color: "#ff00ff", isGoat: false)),
                bot(unknown, machine: machine, face: nil),
            ],
            threads: [work(of: known, machine: machine), work(of: unknown, machine: machine)], inboxItems: [], librarySections: []
        )
        let preview = try await drawnColors(PreviewGoatCoreClient(snapshot: snapshot, page2Threads: []), waitingFor: "#ff00ff", and: madeUp)
        XCTAssertTrue(preview.contains(madeUp), "Demo bots have only their drawn faces")
        let live = try await drawnColors(TestGoatCoreClient(snapshot: snapshot), waitingFor: "#ff00ff", and: madeUp)
        XCTAssertTrue(live.contains("#ff00ff"), "The fold is open and shows the face it knows")
        XCTAssertFalse(live.contains(madeUp), "A computer names its bots' faces, so one that is not known yet is not made up")
    }

    private func bot(_ id: String, machine: String, face: BotFaceDescriptor?) -> BotRosterItem {
        BotRosterItem(
            id: id, name: "Helper", roleSummary: "", machineID: machine, activityState: .working, needsYou: false, unreadCount: 0,
            activeThreadID: "chat-\(id)", face: face
        )
    }

    private func work(of bot: String, machine: String) -> ThreadSummary {
        ThreadSummary(
            id: "work-\(bot)", title: "Work", projectName: "goat", machineName: "Studio", previewText: "", runState: .running, unreadCount: 0,
            isPinned: false, isArchived: false, machineID: machine, status: .working, updatedAt: ThreadListFixtures.now, botWorkKind: "coding",
            launchOrigin: ThreadLaunchOrigin(kind: "launch", threadID: "chat-\(bot)", environmentID: nil, via: "thread_launch", workKind: "coding")
        )
    }

    /// Which of two colors the Threads tab draws with its Bots fold open. It waits (bounded) for the first one.
    private func drawnColors(_ client: any GoatCoreClientProtocol, waitingFor first: String, and second: String) async throws -> Set<String> {
        let defaults = try XCTUnwrap(UserDefaults(suiteName: "b24-int-\(UUID().uuidString)"))
        let workspace = WorkspaceViewModel(client: client, identity: .preview, fleetUI: FleetUIStore(defaults: defaults))
        await workspace.refresh()
        let model = ThreadListFixtures.viewModel()
        let screen = Build24Window(ThreadsTabView(workspace: workspace, viewModel: model), size: CGSize(width: 390, height: 844))
        defer { screen.close() }
        var colors: Set<String> = []
        for _ in 0..<150 where !colors.contains(first) {
            // The fold closes itself while there is nothing in it, which is so until the threads are listed.
            model.isBotsFoldExpanded = true
            // macOS 26 can leave the list resting a little scrolled, with the first bot behind the header.
            screen.scrollToTop()
            screen.turn()
            colors = screen.drawn([first, second])
            // discipline-allow: test-fixed-sleep bounded poll that lets SwiftUI run; the condition is checked every round
            try await Task.sleep(for: .milliseconds(20))
        }
        return colors
    }
    #endif
}

#if os(macOS)
extension Build24Window {
    /// Puts every scroll view of the screen at its start.
    func scrollToTop() {
        var views = [window.contentView].compactMap { $0 }
        while let view = views.popLast() {
            views += view.subviews
            guard let scroll = view as? NSScrollView else { continue }
            let clip = scroll.contentView
            let far = clip.isFlipped ? -100_000.0 : 100_000.0
            let start = clip.constrainBoundsRect(CGRect(origin: CGPoint(x: clip.bounds.minX, y: far), size: clip.bounds.size)).origin
            guard start != clip.bounds.origin else { continue }
            clip.scroll(to: start)
            scroll.reflectScrolledClipView(clip)
        }
    }

    /// The colors ("#rrggbb") that fill at least a few points of the window.
    func drawn(_ colors: [String]) -> Set<String> {
        guard let view = window.contentView, let bitmap = view.bitmapImageRepForCachingDisplay(in: view.bounds) else { return [] }
        view.cacheDisplay(in: view.bounds, to: bitmap)
        let width = bitmap.pixelsWide, height = bitmap.pixelsHigh
        var pixels = [UInt8](repeating: 0, count: width * height * 4)
        guard let image = bitmap.cgImage, let space = CGColorSpace(name: CGColorSpace.sRGB) else { return [] }
        pixels.withUnsafeMutableBytes { bytes in
            CGContext(
                data: bytes.baseAddress, width: width, height: height, bitsPerComponent: 8, bytesPerRow: width * 4, space: space,
                bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
            )?.draw(image, in: CGRect(x: 0, y: 0, width: width, height: height))
        }
        var counts: [String: Int] = [:]
        for color in colors {
            guard let value = Int(color.dropFirst(), radix: 16) else { continue }
            let wanted = [value >> 16 & 255, value >> 8 & 255, value & 255]
            for pixel in stride(from: 0, to: pixels.count, by: 4) where (0..<3).allSatisfy({ abs(Int(pixels[pixel + $0]) - wanted[$0]) <= 12 }) {
                counts[color, default: 0] += 1
            }
        }
        return Set(counts.filter { $0.value >= 40 }.keys)
    }
}
#endif
