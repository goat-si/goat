import AVFoundation
import XCTest
@testable import GoatMobileiOSCore

/// The parts that the fixes of the second crash sweep are made of.
@MainActor
final class CrashSweepWave2GuardTests: XCTestCase {
    private var folder = URL(fileURLWithPath: "/")

    override func setUp() async throws {
        folder = FileManager.default.temporaryDirectory.appendingPathComponent("CrashSweepWave2-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
    }

    override func tearDown() async throws { try? FileManager.default.removeItem(at: folder) }

    // MARK: - Numbers

    func testANumberThatDoesNotFitIsTheNearestOne() {
        XCTAssertEqual([Double.nan, .infinity, -.infinity, 1e300, -1e300, 2.9, -2.9].map { Int(saturating: $0) }, [0, .max, .min, .max, .min, 2, -2])
        XCTAssertEqual([Double(Int.max), 9_223_372_036_854_774_784].map { Int(saturating: $0) }, [.max, 9_223_372_036_854_774_784])
        XCTAssertEqual([-1, 0, 4_294_967_295, 4_294_967_296].map { UInt32(saturating: $0 as Double) }, [0, 0, .max, .max])
        XCTAssertEqual(UInt64(saturating: CGFloat(-5)), 0)
    }

    // MARK: - Queues

    func testWorkRunsAtOnceOnlyOnTheMainQueue() async {
        let runs = Build24Box(0)
        XCTAssertTrue(MainQueue.isCurrent)
        MainQueue.run { runs.value += 1 }
        XCTAssertEqual(runs.value, 1)
        DispatchQueue(label: "other").sync {
            XCTAssertTrue(Thread.isMainThread)
            XCTAssertFalse(MainQueue.isCurrent)
            MainQueue.run { runs.value += 1 }
            XCTAssertEqual(runs.value, 1)
        }
        await Task.detached {
            XCTAssertFalse(MainQueue.isCurrent)
            MainQueue.run { runs.value += 1 }
        }.value
        await withCheckedContinuation { turn in DispatchQueue.main.async { turn.resume() } }
        XCTAssertEqual(runs.value, 3)
    }

    func testOnlyTheFirstAnswerIsPassedOn() {
        var heard: [Int] = []
        let answer = SingleAnswer<Int> { heard.append($0) }
        answer(1)
        answer(2)
        XCTAssertEqual(heard, [1])
    }

    func testAFinishedSignInIsHeldForAMoment() async {
        weak var session: NSObject?
        do {
            let object = NSObject()
            session = object
            FinishedWebSignIn.hold(object, for: .milliseconds(200))
        }
        await withCheckedContinuation { turn in DispatchQueue.main.async { turn.resume() } }
        XCTAssertNotNil(session, "the system still works with it")
        let isReleased = await waitUntilPolled("the session is released", { session == nil })
        XCTAssertTrue(isReleased)
    }

    // MARK: - Live voice

    func testAnExceptionBecomesAnErrorAndAnErrorStaysItself() {
        struct Mine: Error {}
        XCTAssertThrowsError(try LiveVoiceEngineGraph.guarded { NSException(name: .genericException, reason: "no").raise() }) {
            XCTAssertNotNil($0 as? LiveVoiceV2Error)
        }
        XCTAssertThrowsError(try LiveVoiceEngineGraph.guarded { throw Mine() }) { XCTAssertTrue($0 is Mine) }
        XCTAssertNoThrow(try LiveVoiceEngineGraph.guarded {})
    }

    func testOnlyASampleRateThatIsOneOpensTheMicrophone() throws {
        for rate in [0, -1, .nan, .infinity, -.infinity] as [Double] { XCTAssertNil(LiveVoiceEngineGraph.tapFrames(sampleRate: rate)) }
        XCTAssertEqual([8_000, 48_000, 192_000, 1e300].map { LiveVoiceEngineGraph.tapFrames(sampleRate: $0) }, [512, 1_920, 4_096, 4_096])
        XCTAssertEqual(LiveVoiceEngineGraph.tapFrames(of: try XCTUnwrap(AVAudioFormat(standardFormatWithSampleRate: 24_000, channels: 1))), 960)
    }

    /// A second tap on a bus is an exception.
    func testATapTakesThePlaceOfTheOneBefore() throws {
        let engine = AVAudioEngine(), node = engine.mainMixerNode
        let format = node.outputFormat(forBus: 0)
        try LiveVoiceEngineGraph.guarded {
            for _ in 0..<2 { LiveVoiceEngineGraph.installTap(on: node, frames: 1_024, format: format) { _ in } }
        }
        node.removeTap(onBus: 0)
    }

    func testTheEngineEndsOnItsOwnQueue() async throws {
        let queue = DispatchQueue(label: "test.voice"), kept = Build24Box<AVAudioEngine?>(nil)
        var audio: AVFoundationLiveVoiceAudioManager? = AVFoundationLiveVoiceAudioManager(
            hardwareMode: .headlessEngine, engineQueue: queue, startEngine: { engine in
                let format = try XCTUnwrap(AVAudioFormat(standardFormatWithSampleRate: 24_000, channels: 1))
                try engine.enableManualRenderingMode(.offline, format: format, maximumFrameCount: 512)
                try engine.start()
                kept.value = engine
            }
        )
        try await audio?.activateFullDuplex(speakerEnabled: true, onEvent: { _ in })
        let engine = try XCTUnwrap(kept.value)
        XCTAssertTrue(engine.isRunning)
        queue.sync {}
        queue.suspend()
        audio = nil
        XCTAssertTrue(engine.isRunning, "the last owner let go on the main thread, which must not stop it")
        queue.resume()
        let hasStopped = await waitUntilPolled("the engine stops", { !engine.isRunning })
        XCTAssertTrue(hasStopped)
    }

    func testACallThatEndsLateLeavesTheSessionToTheNewerOne() {
        struct Refused: Error {}
        let owner = LiveVoiceSessionOwner(), old = UUID(), new = UUID()
        var changes: [String] = []
        owner.take(old) { changes.append("old on") }
        owner.take(new) { changes.append("new on") }
        owner.release(old) { changes.append("old off") }
        XCTAssertThrowsError(try owner.take(old) { throw Refused() })
        owner.release(new) { changes.append("new off") }
        owner.release(new) { changes.append("new off") }
        XCTAssertEqual(changes, ["old on", "new on", "new off"])
    }

    /// AVFoundation raises an exception for a player that is not part of the engine.
    private nonisolated static func takeThePlayerOut(of engine: AVAudioEngine) {
        for case let player as AVAudioPlayerNode in engine.attachedNodes { engine.detach(player) }
    }

    func testAPlayerThatIsNotConnectedIsAnError() throws {
        let graph = try LiveVoiceEngineGraph(sampleRateHz: 24_000, isLive: false, needsMicrophone: false, startEngine: nil, onInput: { _ in })
        Self.takeThePlayerOut(of: graph.engine)
        let format = try XCTUnwrap(AVAudioFormat(standardFormatWithSampleRate: 24_000, channels: 1))
        let buffer = try XCTUnwrap(AVAudioPCMBuffer(pcmFormat: format, frameCapacity: 16))
        buffer.frameLength = 16
        XCTAssertThrowsError(try graph.play(buffer, onPlayed: {})) { XCTAssertNotNil($0 as? LiveVoiceV2Error) }
        XCTAssertThrowsError(try graph.switchPlayback(toSampleRateHz: 16_000)) { XCTAssertNotNil($0 as? LiveVoiceV2Error) }
        graph.tearDown()
    }

    func testAnEngineThatRefusesTheSoundIsReplacedAndNotForever() async throws {
        let isBroken = Build24Box(true), starts = Build24Box(0), events = Build24Box(0)
        let audio = AVFoundationLiveVoiceAudioManager(hardwareMode: .headlessEngine, startEngine: { engine in
            starts.value += 1
            if isBroken.value { Self.takeThePlayerOut(of: engine) }
        })
        try await audio.activateFullDuplex(speakerEnabled: true, onEvent: { if $0 == .engineConfigurationChanged { events.value += 1 } })
        let sound = Data(repeating: 1, count: 640)
        // An answer that changes its rate each time, so that each engine has to be connected again.
        for (index, rate) in [16_000, 24_000].enumerated() {
            await audio.enqueueDownlinkPcm16(sound, sampleRateHz: rate)
            XCTAssertEqual(events.value, index + 1)
            let rateNow = await audio.audioDiagnosticsSnapshot().configuredDownlinkSampleRateHz
            XCTAssertEqual(rateNow, rate, "the next engine starts with the rate that is wanted")
            try await audio.recoverFromConfigurationChange()
        }
        isBroken.value = false
        try await audio.recoverFromConfigurationChange()
        await audio.enqueueDownlinkPcm16(sound, sampleRateHz: 16_000)
        let state = await audio.audioDiagnosticsSnapshot()
        XCTAssertEqual(state.pendingDownlinkBuffers, 1, "the answer is heard again")
        XCTAssertEqual(events.value, 2)

        isBroken.value = true
        try await audio.recoverFromConfigurationChange()
        for rate in [24_000, 16_000] {
            await audio.enqueueDownlinkPcm16(sound, sampleRateHz: rate)
            try await audio.recoverFromConfigurationChange()
        }
        await audio.enqueueDownlinkPcm16(sound, sampleRateHz: 24_000)
        let before = starts.value
        do {
            try await audio.recoverFromConfigurationChange()
            XCTFail("the third engine in a row was given up")
        } catch { XCTAssertNotNil(error as? LiveVoiceV2Error) }
        XCTAssertEqual(starts.value, before)
        await audio.deactivateAndTeardown(reason: .sessionFailed)
    }

    // MARK: - Terminal

    func testATerminalWithoutASizeHasOnePixel() {
        typealias G = TerminalPixelGeometry
        XCTAssertEqual([0, -1, .nan, .infinity, 3].map(G.isUsable(scale:)), [false, false, false, false, true])
        XCTAssertEqual([CGFloat.nan, -.infinity, 0, 100.5, .infinity, 1e300].map { G.pixels($0, scale: 3) }, [1, 1, 1, 301, G.largestSide, G.largestSide])
        XCTAssertEqual(G.pixels(100, scale: 0), 1)
    }

    func testASharedTerminalNeverTakesMoreThanThereIs() {
        typealias G = TerminalPixelGeometry
        XCTAssertEqual(G.trimmed(1_000, cells: 100, shared: 80, cellPixels: 10), 800)
        XCTAssertEqual(G.trimmed(1_000, cells: 80, shared: 100, cellPixels: 10), 1_000)
        XCTAssertEqual(G.trimmed(1_000, cells: 100, shared: 1, cellPixels: 20), 1)
        XCTAssertEqual(G.trimmed(1_000, cells: 100, shared: 0, cellPixels: 10), 1)
        XCTAssertEqual(G.trimmed(1_000, cells: .max, shared: .min, cellPixels: .max), 1)
    }

    func testTheExpectedGridAndADragStayNumbers() {
        typealias G = TerminalPixelGeometry
        let usual = G.estimatedGrid(size: CGSize(width: 390, height: 600), fontSize: 12)
        XCTAssertEqual([usual.cols, usual.rows], [52, 37])
        for size in [CGFloat.nan, .infinity, 0, -1] {
            let grid = G.estimatedGrid(size: CGSize(width: size, height: size), fontSize: size)
            XCTAssertTrue((20...400).contains(grid.cols) && (5...200).contains(grid.rows))
        }
        XCTAssertEqual(G.scrollSteps(points: 50, step: 20).steps, 2)
        XCTAssertEqual(G.scrollSteps(points: 50, step: 20).rest, 10)
        for (points, step) in [(CGFloat.nan, CGFloat(20)), (.infinity, 20), (50, 0), (50, .nan)] {
            XCTAssertEqual(G.scrollSteps(points: points, step: step).steps, 0)
            XCTAssertEqual(G.scrollSteps(points: points, step: step).rest, 0)
        }
    }

    func testAShareThatEndsTwiceHasOneOutcome() async {
        let outcome = await ThreadMediaSharePresenter.shareOutcome(URL(fileURLWithPath: "/unused"), present: { _, completion in
            completion(.completed)
            completion(.dismissed)
        })
        XCTAssertEqual(outcome, .completed)
    }

    // MARK: - Large files

    private func archive(_ item: Build22Zip.Item) throws -> ZipArchive { try ZipArchive(data: Build22Zip.make([item])) }

    func testAZipEntryIsWrittenPieceByPiece() async throws {
        let text = Data((0..<40_000).flatMap { Array("line \($0)\n".utf8) })
        XCTAssertGreaterThan(text.count, 4 * 64 * 1024)
        for deflate in [true, false] {
            let zip = try archive(.init("big.log", text, deflate: deflate))
            let file = try await AttachmentDocumentSource.zipEntry(zip, zip.entries[0]).staged(name: "big.log")
            XCTAssertEqual(try Data(contentsOf: file.url), text)
        }
        let empty = try archive(.init("empty.txt", Data()))
        let file = try await AttachmentDocumentSource.zipEntry(empty, empty.entries[0]).staged(name: "empty.txt")
        XCTAssertEqual(try Data(contentsOf: file.url), Data())
    }

    func testADamagedZipEntryLeavesNoFile() throws {
        let body = Data(repeating: 7, count: 500)
        let damaged: [(Build22Zip.Item, ZipArchiveError)] = [
            (.init("a", body, deflate: true, declaredSize: 400), .damagedEntry), (.init("a", body, deflate: true, declaredSize: 600), .damagedEntry),
            (.init("a", body, crc: 1), .damagedEntry), (.init("a", body, method: 14), .unknownMethod),
            (.init("a", body, method: 8), .damagedEntry),
        ]
        for (index, (item, reason)) in damaged.enumerated() {
            let zip = try archive(item), url = folder.appendingPathComponent("\(index)")
            XCTAssertThrowsError(try zip.write(zip.entries[0], to: url), "\(index)") { XCTAssertEqual($0 as? ZipArchiveError, reason, "\(index)") }
            XCTAssertFalse(FileManager.default.fileExists(atPath: url.path))
        }
    }

    func testAZipEntryOverThePreviewLimitIsOnlyWrittenToAFile() async throws {
        // Pseudo random, so the archive is no bomb.
        var state: UInt64 = 1
        let large = Data((0..<(ZipArchiveLimits.entryPreviewBytes + 1)).map { _ in
            state = state &* 6_364_136_223_846_793_005 &+ 1
            return UInt8(truncatingIfNeeded: state >> 56)
        })
        let zip = try archive(.init("large.bin", large)), source = AttachmentDocumentSource.zipEntry(zip, zip.entries[0])
        do {
            _ = try await source.read()
            XCTFail("it does not come into memory")
        } catch { XCTAssertEqual(error as? ZipArchiveError, .expands) }
        let file = try await source.staged(name: "large.bin")
        XCTAssertEqual(try FileManager.default.attributesOfItem(atPath: file.url.path)[.size] as? Int, large.count)
    }

    func testADraftFileIsCopiedUnderItsName() async throws {
        let original = folder.appendingPathComponent("draft-1.txt")
        try Data("hello".utf8).write(to: original)
        var file: SentAttachmentFile? = try await AttachmentDocumentSource.file(original).staged(name: "notes.txt")
        let copy = try XCTUnwrap(file?.url)
        XCTAssertEqual(copy.lastPathComponent, "notes.txt")
        XCTAssertEqual(try Data(contentsOf: copy), Data("hello".utf8))
        file = nil
        XCTAssertFalse(FileManager.default.fileExists(atPath: copy.path))
        XCTAssertTrue(FileManager.default.fileExists(atPath: original.path))
    }

    // MARK: - Shared files

    func testASharedFileIsMeasuredBeforeItIsCopied() throws {
        let png = Data([0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]) + Data(count: 92)
        let url = folder.appendingPathComponent("IMG_1.png"), copy = folder.appendingPathComponent("copy.png")
        try png.write(to: url)
        let file = try ShareSourceFile(url, maxBytes: 100)
        XCTAssertEqual([file.byteCount, 100], [100, 100])
        XCTAssertEqual(file.mimeType, "image/png")
        XCTAssertEqual(file.imageFormat(), ShareSourceFile.ImageFormat(fileExtension: "png", mimeType: "image/png"))
        try file.copy(to: copy)
        XCTAssertEqual(try Data(contentsOf: copy), png)
        XCTAssertThrowsError(try file.copy(to: copy)) { XCTAssertEqual($0 as? ShareSourceFile.Problem, .unreadable) }

        func problem(_ url: URL, maxBytes: Int64 = 100) -> ShareSourceFile.Problem? {
            do { _ = try ShareSourceFile(url, maxBytes: maxBytes); return nil } catch { return error }
        }
        XCTAssertEqual(problem(url, maxBytes: 99), .tooLarge)
        let empty = folder.appendingPathComponent("empty"), link = folder.appendingPathComponent("link")
        try Data().write(to: empty)
        try FileManager.default.createSymbolicLink(at: link, withDestinationURL: url)
        for other in [empty, link, folder, folder.appendingPathComponent("missing"), try XCTUnwrap(URL(string: "https://goat.si"))] {
            XCTAssertEqual(problem(other), .unreadable, other.lastPathComponent)
        }
    }

    func testAPictureIsKnownByItsFirstBytes() {
        func format(_ bytes: [UInt8]) -> String? { ShareSourceFile.imageFormat(of: Data(bytes))?.fileExtension }
        func box(_ brand: String) -> [UInt8] { [0, 0, 0, 24] + Array("ftyp\(brand)".utf8) }
        XCTAssertEqual([[0xFF, 0xD8, 0xFF, 0xE0], Array("GIF89a".utf8), Array("RIFF1234WEBP".utf8), box("heic"), box("mif1"), box("avif")].map(format),
                       ["jpg", "gif", "webp", "heic", "heic", "avif"])
        for other in [[], [0xFF], Array("RIFF1234WAVE".utf8), box("isom"), Array("II*\0".utf8), Array("%PDF-1.7 abcd".utf8)] { XCTAssertNil(format(other)) }
    }
}
