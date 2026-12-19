import CoreGraphics
import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// S13a device preview parity (pass-3 Slice C rows P3C-11..14).
final class S13aDevicePreviewWireTests: XCTestCase {
    func testFramePointIsClampedButNotRounded() throws {
        let container = CGSize(width: 300, height: 300)
        let media = CGSize(width: 100, height: 300)
        // Pillarboxed: the frame spans x 100...200.
        let point = try XCTUnwrap(DevicePreviewGeometry.framePoint(CGPoint(x: 133.3333, y: 100), container: container, media: media))
        XCTAssertEqual(point.x, 0.333333, accuracy: 0.000001)
        XCTAssertEqual(point.y, 1.0 / 3.0, accuracy: 0.000001)
        XCTAssertEqual(DevicePreviewGeometry.framePoint(CGPoint(x: 10, y: 400), container: container, media: media), DeviceNormalizedPoint(x: 0, y: 1))
        XCTAssertNil(DevicePreviewGeometry.framePoint(CGPoint(x: CGFloat.infinity, y: 0), container: container, media: media))
    }

    func testTouchMessagesPerPlatform() {
        let p = DeviceNormalizedPoint(x: 0.25, y: 0.5)
        // stream.ts:1580-1586: iOS begin/move/end, Android down/move/up.
        XCTAssertEqual(DeviceHubWire.touchMessage(.begin, p, platform: .ios), .iosTouch(type: "begin", x: 0.25, y: 0.5))
        XCTAssertEqual(DeviceHubWire.touchMessage(.move, p, platform: .ios), .iosTouch(type: "move", x: 0.25, y: 0.5))
        XCTAssertEqual(DeviceHubWire.touchMessage(.end, p, platform: .ios), .iosTouch(type: "end", x: 0.25, y: 0.5))
        XCTAssertEqual(DeviceHubWire.touchMessage(.begin, p, platform: .android), .androidTouch(action: "down", x: 0.25, y: 0.5))
        XCTAssertEqual(DeviceHubWire.touchMessage(.move, p, platform: .android), .androidTouch(action: "move", x: 0.25, y: 0.5))
        XCTAssertEqual(DeviceHubWire.touchMessage(.end, p, platform: .android), .androidTouch(action: "up", x: 0.25, y: 0.5))
    }

    func testIosKeysSendHidUsageDownAndUpOnlyForRNKeys() {
        let a = DeviceKeyPress(hidUsage: 0x04, characters: "a", command: false, control: false)
        XCTAssertEqual(DeviceHubWire.keyMessage(a, isDown: true, platform: .ios), .iosKey(type: "down", usage: 0x04))
        XCTAssertEqual(DeviceHubWire.keyMessage(a, isDown: false, platform: .ios), .iosKey(type: "up", usage: 0x04))
        let enter = DeviceKeyPress(hidUsage: 0x28, characters: "\r", command: false, control: false)
        XCTAssertEqual(DeviceHubWire.keyMessage(enter, isDown: true, platform: .ios), .iosKey(type: "down", usage: 0x28))
        // F1 (0x3a) and Caps Lock (0x39) are not in HID_USAGE_BY_CODE (stream.ts:329-382).
        XCTAssertNil(DeviceHubWire.keyMessage(DeviceKeyPress(hidUsage: 0x3a, characters: "", command: false, control: false), isDown: true, platform: .ios))
        XCTAssertNil(DeviceHubWire.keyMessage(DeviceKeyPress(hidUsage: 0x39, characters: "", command: false, control: false), isDown: true, platform: .ios))
        XCTAssertEqual(DeviceHubWire.keyMessage(DeviceKeyPress(hidUsage: 0xE1, characters: "", command: false, control: false), isDown: true, platform: .ios), .iosKey(type: "down", usage: 0xE1))
    }

    func testAndroidKeysFollowStreamRules() {
        func press(_ usage: Int, _ chars: String, command: Bool = false, control: Bool = false) -> DeviceKeyPress {
            DeviceKeyPress(hidUsage: usage, characters: chars, command: command, control: control)
        }
        // stream.ts:1592-1600: key-up ignored, Escape -> back, keymap -> keycode, one plain character -> text.
        XCTAssertNil(DeviceHubWire.keyMessage(press(0x04, "a"), isDown: false, platform: .android))
        XCTAssertEqual(DeviceHubWire.keyMessage(press(0x29, "\u{1b}"), isDown: true, platform: .android), .androidBack)
        XCTAssertEqual(DeviceHubWire.keyMessage(press(0x52, ""), isDown: true, platform: .android), .androidKey(keycode: 19))
        XCTAssertEqual(DeviceHubWire.keyMessage(press(0x2A, "\u{8}"), isDown: true, platform: .android), .androidKey(keycode: 67))
        XCTAssertEqual(DeviceHubWire.keyMessage(press(0x28, "\r"), isDown: true, platform: .android), .androidKey(keycode: 66))
        XCTAssertEqual(DeviceHubWire.keyMessage(press(0x04, "a"), isDown: true, platform: .android), .androidText("a"))
        XCTAssertNil(DeviceHubWire.keyMessage(press(0x04, "a", command: true), isDown: true, platform: .android))
        XCTAssertNil(DeviceHubWire.keyMessage(press(0x04, "a", control: true), isDown: true, platform: .android))
        XCTAssertNil(DeviceHubWire.keyMessage(press(0x3a, ""), isDown: true, platform: .android))
    }

    func testPhysicalActEndpointTakesNoLiveTouchOrKeys() {
        XCTAssertNil(PhysicalIosActCommand(.touch(.begin, DeviceNormalizedPoint(x: 0, y: 0))))
        XCTAssertNil(PhysicalIosActCommand(.key(DeviceKeyPress(hidUsage: 4, characters: "a", command: false, control: false), isDown: true)))
    }

    func testStatusCopyAndBarInset() {
        // PhysicalIosDevicePreview.tsx:516-537 (three dots, Retry); DeviceStreamWebView.tsx:234-238 (ellipsis, Reconnect).
        XCTAssertEqual(DevicePreviewStatusCopy.connecting(isPhysical: true), "Connecting to device...")
        XCTAssertEqual(DevicePreviewStatusCopy.connecting(isPhysical: false), "Connecting to device…")
        XCTAssertEqual(DevicePreviewStatusCopy.retryTitle(isPhysical: true), "Retry")
        XCTAssertEqual(DevicePreviewStatusCopy.retryTitle(isPhysical: false), "Reconnect")
        // DevicePreviewRouteScreen.tsx:370-371,391: Math.max(insets.top, 12) from the screen edge.
        XCTAssertEqual(DevicePreviewScreenView.barTopInset(safeAreaTop: 59), 59)
        XCTAssertEqual(DevicePreviewScreenView.barTopInset(safeAreaTop: 0), 12)
    }

    func testSourcesShowNoInventedDeviceSentences() throws {
        let directory = NativeDesignGateTests.sourcesDirectory.appendingPathComponent("Features/DevicePreview", isDirectory: true)
        let files = try FileManager.default.contentsOfDirectory(at: directory, includingPropertiesForKeys: nil)
        let text = try files.filter { $0.pathExtension == "swift" }.map { try String(contentsOf: $0, encoding: .utf8) }.joined()
        for sentence in [
            "Device preview is not connected to GOAT on this build yet.",
            "This device is no longer open in the thread.",
            "Device access expired. Reconnect to try again.",
        ] {
            XCTAssertFalse(text.contains(sentence), "Not in the RN device feature: \(sentence)")
        }
    }
}

@MainActor
final class S13aDevicePreviewLiveInputTests: XCTestCase {
    private func waitUntil(_ what: String, _ condition: () -> Bool) async {
        for _ in 0..<20_000 {
            if condition() { return }
            await Task.yield()
        }
        XCTFail("Timed out waiting for: \(what)")
    }

    private func live(key: String = DevicePreviewFixtures.simKey) async -> (DevicePreviewViewModel, PreviewDevicePreviewClient) {
        let client = PreviewDevicePreviewClient()
        let timer = ManualTimer()
        let model = DevicePreviewViewModel(
            threadId: DeviceServiceSnapshot.previewThreadId, client: client, initialDeviceKey: key,
            sleeper: { _ in try await timer.park() }
        )
        await model.load()
        await DevicePreviewFixtures.waitForStream(client, key: key)
        await client.emit(.status(.streaming), deviceKey: key)
        await client.emit(.frame(DevicePreviewFixtures.frame(seq: 1, width: 100, height: 300)), deviceKey: key)
        await client.emit(.inputConnected(true), deviceKey: key)
        await waitUntil("live") { model.inputConnected && model.displayedImage != nil }
        return (model, client)
    }

    private func sent(_ client: PreviewDevicePreviewClient) async -> [DeviceInputCommand] {
        await client.calls.compactMap { if case .send(let command, _) = $0 { return command } else { return nil } }
    }

    func testHubDragStreamsBeginMoveEndAsTheyHappen() async {
        let (model, client) = await live()
        let size = CGSize(width: 300, height: 300)
        XCTAssertTrue(model.pointer(.begin, at: CGPoint(x: 150, y: 150), in: size))
        await waitUntil("begin sent before the finger lifts") { model.deliveredCommandCount == 1 }
        XCTAssertTrue(model.pointer(.move, at: CGPoint(x: 160, y: 120), in: size))
        await waitUntil("move") { model.deliveredCommandCount == 2 }
        XCTAssertFalse(model.pointer(.begin, at: CGPoint(x: 10, y: 10), in: size), "one pointer at a time")
        XCTAssertTrue(model.pointer(.end, at: CGPoint(x: 160, y: 120), in: size))
        await waitUntil("end") { model.deliveredCommandCount == 3 }
        let commands = await sent(client)
        XCTAssertEqual(commands.count, 3)
        guard case .touch(.begin, let begin) = commands[0], case .touch(.move, let move) = commands[1], case .touch(.end, _) = commands[2] else {
            return XCTFail("unexpected commands \(commands)")
        }
        XCTAssertEqual(begin, DeviceNormalizedPoint(x: 0.5, y: 0.5))
        XCTAssertEqual(move.x, 0.6, accuracy: 0.000001)
        XCTAssertEqual(move.y, 0.4, accuracy: 0.000001)
        XCTAssertFalse(model.pointer(.move, at: .zero, in: size), "no move without a pointer down")
    }

    func testQueuedMovesCoalesceWhileASendIsInFlight() async {
        let (model, client) = await live()
        let size = CGSize(width: 300, height: 300)
        await client.holdNextSend()
        XCTAssertTrue(model.pointer(.begin, at: CGPoint(x: 150, y: 150), in: size))
        var held = await client.isSendHeld
        for _ in 0..<20_000 where !held {
            await Task.yield()
            held = await client.isSendHeld
        }
        for y in stride(from: 140.0, through: 100.0, by: -10.0) {
            XCTAssertTrue(model.pointer(.move, at: CGPoint(x: 150, y: y), in: size))
        }
        XCTAssertEqual(model.pendingCommands.count, 1, "only the latest move waits")
        await client.resumeHeldSend()
        XCTAssertTrue(model.pointer(.end, at: CGPoint(x: 150, y: 100), in: size))
        await waitUntil("drained") { model.pendingCommands.isEmpty && model.deliveredCommandCount == 3 }
    }

    func testPhysicalIphoneKeepsTapsOnly() async {
        let (model, _) = await live(key: DevicePreviewFixtures.physicalKey)
        XCTAssertFalse(model.pointer(.begin, at: CGPoint(x: 150, y: 150), in: CGSize(width: 300, height: 300)))
        XCTAssertFalse(model.key(DeviceKeyPress(hidUsage: 4, characters: "a", command: false, control: false), isDown: true))
        XCTAssertFalse(model.streamsLiveTouches)
    }

    func testHeldPointerAndKeysAreReleasedOnSwitchAndNeverReachTheNewStream() async {
        let (model, client) = await live()
        let size = CGSize(width: 300, height: 300)
        let a = DeviceKeyPress(hidUsage: 4, characters: "a", command: false, control: false)
        XCTAssertTrue(model.pointer(.begin, at: CGPoint(x: 150, y: 150), in: size))
        XCTAssertTrue(model.key(a, isDown: true))
        await waitUntil("held") { model.deliveredCommandCount == 2 }
        model.select(DevicePreviewFixtures.emulatorKey)
        await model.waitForRetiredInput()
        let calls = await client.calls.compactMap { call -> (DeviceInputCommand, String)? in
            if case .send(let command, let key) = call { return (command, key) } else { return nil }
        }
        let releases = calls.dropFirst(2)
        XCTAssertTrue(releases.contains { $0.0 == .touch(.end, DeviceNormalizedPoint(x: 0.5, y: 0.5)) && $0.1 == DevicePreviewFixtures.simKey },
                      "best-effort end on the old stream: \(calls)")
        XCTAssertTrue(releases.contains { $0.0 == .key(a, isDown: false) && $0.1 == DevicePreviewFixtures.simKey })
        XCTAssertFalse(calls.contains { $0.1 == DevicePreviewFixtures.emulatorKey }, "nothing old reaches the new stream")
        XCTAssertFalse(model.pointer(.move, at: .zero, in: size), "held state cleared")
    }

    func testInputLossClearsHeldStateWithoutSending() async {
        let (model, client) = await live()
        let size = CGSize(width: 300, height: 300)
        XCTAssertTrue(model.pointer(.begin, at: CGPoint(x: 150, y: 150), in: size))
        await waitUntil("begin") { model.deliveredCommandCount == 1 }
        await client.emit(.inputConnected(false), deviceKey: DevicePreviewFixtures.simKey)
        await waitUntil("lost") { !model.inputConnected }
        let count = await sent(client).count
        XCTAssertEqual(count, 1, "the channel is gone, so nothing more is sent")
        await client.emit(.inputConnected(true), deviceKey: DevicePreviewFixtures.simKey)
        await waitUntil("back") { model.inputConnected }
        XCTAssertFalse(model.pointer(.move, at: .zero, in: size), "the old pointer is forgotten")
    }

    func testViewerLoadFailureShowsTheRNSentence() async {
        let client = PreviewDevicePreviewClient()
        await client.setStreamFailure(.transport("socket closed"))
        let timer = ManualTimer()
        let model = DevicePreviewViewModel(
            threadId: DeviceServiceSnapshot.previewThreadId, client: client, sleeper: { _ in try await timer.park() }
        )
        await model.load()
        await waitUntil("failed") { if case .error = model.streamStatus { return true } else { return false } }
        XCTAssertEqual(model.streamStatus, .error(DevicePreviewViewModel.viewerLoadFailedMessage))
        XCTAssertEqual(DevicePreviewViewModel.viewerLoadFailedMessage, "Device viewer could not load. Reconnect to try again.")
    }
}
