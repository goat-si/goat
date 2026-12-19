import Foundation
import XCTest
@testable import GoatMobileiOSCore

final class TerminalOutputStreamTests: XCTestCase {
    @MainActor
    func testCancellingSubscriptionTerminatesProducer() async {
        let started = expectation(description: "subscription started")
        let terminated = expectation(description: "producer terminated")
        let stream = AsyncThrowingStream<Data, any Error>(bufferingPolicy: .bufferingNewest(2)) { continuation in
            continuation.onTermination = { _ in terminated.fulfill() }
        }
        let subscription = TerminalOutputSubscription()
        subscription.start(makeStream: { started.fulfill(); return stream }, receive: { _ in }, fail: { _ in })
        await fulfillment(of: [started], timeout: 2)
        subscription.cancel()
        await fulfillment(of: [terminated], timeout: 2)
    }

    func testHardwareKeyModifiers() {
        XCTAssertEqual(TerminalHardwareKeyMap.sequence(for: .tab, modifiers: .shift), "\u{1B}[Z")
        XCTAssertEqual(TerminalHardwareKeyMap.sequence(for: .character("c"), modifiers: .control), "\u{03}")
        XCTAssertEqual(TerminalHardwareKeyMap.sequence(for: .character("a"), modifiers: [.alternate, .shift]), "\u{1B}A")
        XCTAssertEqual(TerminalHardwareKeyMap.sequence(for: .character("c"), modifiers: [.control, .alternate]), "\u{1B}\u{03}")
    }

    func testReplayBufferIsBoundedAndKeepsUTF8Boundaries() {
        let buffer = TerminalOutputBuffer()
        buffer.write(Data(repeating: 65, count: 600_000), reset: false)
        buffer.write(Data("한".utf8), reset: false)
        XCTAssertLessThanOrEqual(buffer.data.count, 512 * 1024)
        XCTAssertNotNil(String(data: buffer.data, encoding: .utf8))
        XCTAssertTrue(String(decoding: buffer.data.suffix(3), as: UTF8.self) == "한")
    }

    func testResizeConvergesAndPausesWhenHidden() {
        var tracker = TerminalResizeConvergenceTracker()
        XCTAssertTrue(tracker.beginResize(pixelWidth: 200, pixelHeight: 400, now: 0))
        XCTAssertEqual(tracker.tick(now: 0.1, visible: false, layerPixelWidth: 200, layerPixelHeight: 400), .pause)
        XCTAssertEqual(tracker.tick(now: 0.2, visible: true, layerPixelWidth: 200, layerPixelHeight: 400), .redrawAndContinue)
        XCTAssertEqual(tracker.tick(now: 0.6, visible: true, layerPixelWidth: 200, layerPixelHeight: 400), .redrawAndStop)
    }
    @MainActor
    func testInputQueuedWhileReconnectingFlushesInOrder() async throws {
        let client = PreviewGoatCoreClient()
        client.lock.withLock {
            let old = client.devSurfaces.terminalSessions[1]
            client.devSurfaces.terminalSessions[1] = TerminalSessionItem(
                sessionID: old.sessionID, environmentID: old.environmentID, threadID: old.threadID,
                cwd: old.cwd, status: .reconnecting, dimensions: old.dimensions,
                metadata: old.metadata, reconnectGeneration: old.reconnectGeneration,
                cursor: old.cursor, outputLines: old.outputLines)
            client.devSurfaces.activeTerminalSessionID = old.sessionID
        }
        let viewModel = TerminalViewModel(client: client)
        await viewModel.loadRoute()
        let first = await viewModel.writeTerminal("first")
        let second = await viewModel.writeTerminal("second")
        XCTAssertTrue(first)
        XCTAssertTrue(second)
        XCTAssertEqual(viewModel.pendingInputCount, 2)
        await viewModel.reconnectActiveSession()
        XCTAssertEqual(viewModel.pendingInputCount, 0)
        let lines = try XCTUnwrap(viewModel.activeSession?.outputLines.map(\.text))
        let firstIndex = try XCTUnwrap(lines.firstIndex(where: { $0.contains("first") }))
        let secondIndex = try XCTUnwrap(lines.firstIndex(where: { $0.contains("second") }))
        XCTAssertLessThan(firstIndex, secondIndex)
    }

    func testPreviewStreamContainsVTControlSequences() async throws {
        let client = PreviewGoatCoreClient()
        let stream = try await client.subscribeTerminalOutput(sessionID: "term-build-1")
        var output = Data()
        for try await chunk in stream { output.append(chunk) }
        let text = try XCTUnwrap(String(data: output, encoding: .utf8))
        XCTAssertTrue(text.contains("\u{1B}[?1049h"))
        XCTAssertTrue(text.contains("\u{1B}[?1049l"))
        XCTAssertTrue(text.contains("\u{1B}[32m"))
        XCTAssertTrue(text.contains("\u{1B}[2;1H"))
    }

    @MainActor
    func testPreviewProjectScriptOpensFixture() async {
        let model = TerminalViewModel(client: PreviewGoatCoreClient(), environmentID: "preview",
                                      target: .projectScript(scriptId: "build"))
        await model.loadRoute()
        XCTAssertEqual(model.activeSession?.sessionID, "preview-script-build")
    }
}
