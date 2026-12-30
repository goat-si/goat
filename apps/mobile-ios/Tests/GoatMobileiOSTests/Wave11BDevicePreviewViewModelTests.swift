import CoreGraphics
import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

// MARK: - View model

@MainActor
final class Wave11BDevicePreviewViewModelTests: XCTestCase {
    /// Bounded by wall time (`waitUntilPolled`), not by a count of yields: some conditions read plain fakes such as
    /// `ManualTimer`, so there is no Observation change to wait on.
    private func waitUntil(_ what: String, file: StaticString = #filePath, line: UInt = #line, _ condition: () -> Bool) async {
        await waitUntilPolled(what, file: file, line: line) { condition() }
    }

    private func makeLoaded(
        snapshot: DeviceServiceSnapshot = .preview,
        liveAccess: DeviceLiveAccessReading = .supported(.control),
        remoteThread: Bool = false,
        initialKey: String? = nil,
        clock: ManualClock = ManualClock(),
        timer: ManualTimer = ManualTimer(),
        initialStatus: DeviceStreamStatus? = .connecting
    ) async -> (DevicePreviewViewModel, PreviewDevicePreviewClient) {
        let client = PreviewDevicePreviewClient(snapshot: snapshot, liveAccess: liveAccess)
        await client.setInitialStatus(initialStatus)
        let model = DevicePreviewViewModel(
            threadId: DeviceServiceSnapshot.previewThreadId, isRemoteThread: remoteThread, client: client,
            initialDeviceKey: initialKey, nowProvider: { clock.now }, sleeper: { _ in try await timer.park() }
        )
        await model.load()
        return (model, client)
    }

    private func streamLive(_ model: DevicePreviewViewModel, _ client: PreviewDevicePreviewClient, key: String, seq: UInt64 = 1) async {
        await DevicePreviewFixtures.waitForStream(client, key: key)
        await client.emit(.status(.streaming), deviceKey: key)
        await client.emit(.frame(DevicePreviewFixtures.frame(seq: seq)), deviceKey: key)
        await client.emit(.inputConnected(true), deviceKey: key)
        await waitUntil("input connected") { model.inputConnected && model.displayedImage != nil }
    }

    private func sends(_ client: PreviewDevicePreviewClient) async -> [PreviewDevicePreviewClient.Call] {
        await client.calls.filter { if case .send = $0 { return true } else { return false } }
    }

    private func openCount(_ client: PreviewDevicePreviewClient, _ key: String) async -> Int {
        await client.calls.filter { $0 == .openStream(key) }.count
    }

    func testViewOnlyShowsThePictureButSendsNothing() async {
        let (model, client) = await makeLoaded(liveAccess: .supported(.view))
        await DevicePreviewFixtures.waitForStream(client, key: DevicePreviewFixtures.simKey)
        await client.emit(.status(.streaming), deviceKey: DevicePreviewFixtures.simKey)
        await client.emit(.frame(DevicePreviewFixtures.frame(seq: 1)), deviceKey: DevicePreviewFixtures.simKey)
        await client.emit(.inputConnected(true), deviceKey: DevicePreviewFixtures.simKey)
        await waitUntil("frame") { model.displayedImage != nil && model.inputConnected }
        XCTAssertTrue(model.liveAccessGate.viewOnly)
        XCTAssertFalse(model.canControl)
        XCTAssertFalse(model.canShutDown, "view only withholds shutdown")
        XCTAssertFalse(model.press(.home))
        XCTAssertFalse(model.perform(gestureFrom: .zero, to: .zero, durationSeconds: 0, in: CGSize(width: 10, height: 10)))
        let calls = await sends(client)
        XCTAssertTrue(calls.isEmpty)
    }

    func testLiveAccessOffNeverOpensAStream() async {
        let (model, client) = await makeLoaded(liveAccess: .supported(.off))
        XCTAssertTrue(model.liveAccessGate.isBlocked)
        XCTAssertEqual(model.streamStatus, .idle)
        let calls = await client.calls
        XCTAssertTrue(calls.isEmpty, "off must not open a stream: \(calls)")
        XCTAssertNil(model.displayedImage)
        model.reconnect()
        let after = await client.calls
        XCTAssertTrue(after.isEmpty)

        let (remote, remoteClient) = await makeLoaded(liveAccess: .supported(.off), remoteThread: true)
        XCTAssertEqual(remote.liveAccessGate, .open)
        await DevicePreviewFixtures.waitForStream(remoteClient, key: DevicePreviewFixtures.simKey)
        let opened = await remoteClient.openStreamKeys
        XCTAssertEqual(opened, [DevicePreviewFixtures.simKey])
    }

    func testSwitchingDeviceDropsQueuedInputAndOpensTheNewStream() async {
        let (model, client) = await makeLoaded()
        await streamLive(model, client, key: DevicePreviewFixtures.simKey)
        await client.holdNextSend()
        let size = CGSize(width: 100, height: 100)
        for x in [10.0, 20.0, 30.0] {
            XCTAssertTrue(model.perform(gestureFrom: CGPoint(x: x, y: 50), to: CGPoint(x: x, y: 50), durationSeconds: 0, in: size))
        }
        await waitUntil("first send held") { model.pendingCommands.count == 2 }
        var held = await client.isSendHeld
        await waitUntilPolled("the client holds the call") {
            held = await client.isSendHeld
            return held
        }
        XCTAssertTrue(held)

        model.select(DevicePreviewFixtures.emulatorKey)
        XCTAssertTrue(model.pendingCommands.isEmpty)
        XCTAssertNil(model.displayedImage, "the old device's picture goes with it")
        XCTAssertFalse(model.canControl)
        await client.resumeHeldSend()
        await model.waitForRetiredInput()
        let calls = await sends(client)
        XCTAssertEqual(calls.count, 1, "only the send already in flight reached the client")
        XCTAssertEqual(model.deliveredCommandCount, 0, "a send that answers after the switch is not counted")
        let keys = await client.openStreamKeys
        XCTAssertTrue(keys.contains(DevicePreviewFixtures.emulatorKey))
    }

    func testInputDisconnectShowsControlsAndClearsQueue() async {
        let (model, client) = await makeLoaded()
        await streamLive(model, client, key: DevicePreviewFixtures.simKey)
        model.hideControls()
        XCTAssertFalse(model.controlsVisible)
        model.toggleControls()
        XCTAssertTrue(model.controlsVisible)
        model.hideControls()
        await client.emit(.inputConnected(false), deviceKey: DevicePreviewFixtures.simKey)
        await waitUntil("input lost") { !model.inputConnected }
        XCTAssertTrue(model.controlsVisible, "RN shows the controls again when input disconnects")
        model.hideControls()
        XCTAssertTrue(model.controlsVisible, "nothing to hide the controls for without input")
    }

    func testUnauthorizedRefreshesOnceAndPhysicalKeepsThePicture() async {
        let (model, client) = await makeLoaded(initialKey: DevicePreviewFixtures.physicalKey)
        await streamLive(model, client, key: DevicePreviewFixtures.physicalKey)
        await client.emit(.unauthorized, deviceKey: DevicePreviewFixtures.physicalKey)
        var opens = await openCount(client, DevicePreviewFixtures.physicalKey)
        await waitUntilPolled("the viewer opened 2 times") {
            opens = await openCount(client, DevicePreviewFixtures.physicalKey)
            return opens >= 2
        }
        XCTAssertEqual(opens, 2, "unauthorized reopens with fresh access")
        XCTAssertNotNil(model.displayedImage, "a physical iPhone keeps its last picture while it polls again")
        await DevicePreviewFixtures.waitForStream(client, key: DevicePreviewFixtures.physicalKey)
        await client.emit(.unauthorized, deviceKey: DevicePreviewFixtures.physicalKey)
        await client.emit(.frame(DevicePreviewFixtures.frame(seq: 1)), deviceKey: DevicePreviewFixtures.physicalKey)
        await waitUntil("next poll") { model.streamStatus == .streaming }
        let after = await openCount(client, DevicePreviewFixtures.physicalKey)
        XCTAssertEqual(after, 2, "a second unauthorized before streaming again does not loop")

        await client.emit(.retry, deviceKey: DevicePreviewFixtures.physicalKey)
        await waitUntilPolled("the viewer opened 3 times") {
            opens = await openCount(client, DevicePreviewFixtures.physicalKey)
            return opens >= 3
        }
        XCTAssertEqual(opens, 3, "the viewer's retry message reopens it")
    }

    func testLoadThatAnswersAfterStopOpensNothing() async {
        let (model, client) = await makeLoaded()
        await DevicePreviewFixtures.waitForStream(client, key: DevicePreviewFixtures.simKey)
        model.stop()
        XCTAssertEqual(model.streamStatus, .idle)
        await client.holdNextLoad()
        let load = Task { await model.load() }
        var held = await client.isLoadHeld
        await waitUntilPolled("the client holds the call") {
            held = await client.isLoadHeld
            return held
        }
        XCTAssertTrue(held)
        model.stop()
        await client.resumeHeldLoad()
        await load.value
        XCTAssertEqual(model.streamStatus, .idle, "the screen went away while the host answered")
        let opens = await openCount(client, DevicePreviewFixtures.simKey)
        XCTAssertEqual(opens, 1)
    }

    func testEndedStreamRecoversOnceThenReportsTheStop() async {
        let (model, client) = await makeLoaded()
        await waitUntil("open") { model.streamStatus == .connecting }
        var opens = await openCount(client, DevicePreviewFixtures.simKey)
        await waitUntilPolled("the viewer opened once") {
            opens = await openCount(client, DevicePreviewFixtures.simKey)
            return opens >= 1
        }
        await client.finishStream(deviceKey: DevicePreviewFixtures.simKey)
        await waitUntilPolled("the viewer opened 2 times") {
            opens = await openCount(client, DevicePreviewFixtures.simKey)
            return opens >= 2
        }
        XCTAssertEqual(opens, 2, "the viewer is reopened once")
        XCTAssertEqual(model.streamStatus, .connecting)
        var stillOpen = await client.openStreamKeys
        await waitUntilPolled("a stream is open") {
            stillOpen = await client.openStreamKeys
            return !stillOpen.isEmpty
        }
        await client.finishStream(deviceKey: DevicePreviewFixtures.simKey)
        await waitUntil("stopped") { model.streamStatus == .error(DevicePreviewViewModel.streamStoppedMessage) }
        model.reconnect()
        XCTAssertEqual(model.streamStatus, .connecting)
    }
}
