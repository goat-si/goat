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

    func testLoadOpensFirstDeviceAndTapMapsThroughTheFrame() async {
        let (model, client) = await makeLoaded()
        XCTAssertEqual(model.selectedPreview?.key, DevicePreviewFixtures.simKey)
        XCTAssertFalse(model.canControl, "no input before the stream says input connected")
        await streamLive(model, client, key: DevicePreviewFixtures.simKey)
        XCTAssertTrue(model.canControl)
        // Frame 118x256 in a 300x300 viewport: pillarboxed, width 138.28.
        XCTAssertTrue(model.perform(gestureFrom: CGPoint(x: 150, y: 75), to: CGPoint(x: 151, y: 75), durationSeconds: 0.05, in: CGSize(width: 300, height: 300)))
        await waitUntil("tap delivered") { model.deliveredCommandCount == 1 }
        let calls = await sends(client)
        XCTAssertEqual(calls, [.send(.tap(DeviceNormalizedPoint(x: 0.5, y: 0.25)), deviceKey: DevicePreviewFixtures.simKey)])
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

    func testStreamInputGateFullScreenVersusEmbedded() async {
        let (model, client) = await makeLoaded()
        await streamLive(model, client, key: DevicePreviewFixtures.simKey)
        model.showControls()
        XCTAssertFalse(model.acceptsStreamInput(isEmbedded: false), "full screen: the dim layer over the stream takes the touch")
        XCTAssertTrue(model.acceptsStreamInput(isEmbedded: true), "embedded: the controls sit beside the stream")
        model.hideControls()
        XCTAssertTrue(model.acceptsStreamInput(isEmbedded: false))
        await client.emit(.inputConnected(false), deviceKey: DevicePreviewFixtures.simKey)
        await waitUntil("input lost") { !model.inputConnected }
        XCTAssertFalse(model.acceptsStreamInput(isEmbedded: true), "no input without the stream's input channel")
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

    func testBootstrapTimeoutFiresOnlyWhenTheViewerNeverReports() async {
        // A viewer that never sends a status: the 15 s timer fails it.
        let timer = ManualTimer()
        let (model, client) = await makeLoaded(timer: timer, initialStatus: nil)
        await DevicePreviewFixtures.waitForStream(client, key: DevicePreviewFixtures.simKey)
        await waitUntil("timer armed") { timer.pendingCount == 1 }
        timer.fireAll()
        await waitUntil("timed out") { model.streamStatus == .error(DevicePreviewViewModel.bootstrapTimeoutMessage) }
        XCTAssertNil(model.displayedImage)

        // Any status, even connecting, clears the timer (DeviceStreamWebView.tsx clearBootstrapTimer).
        let reportingTimer = ManualTimer()
        let (reporting, reportingClient) = await makeLoaded(timer: reportingTimer, initialStatus: nil)
        await DevicePreviewFixtures.waitForStream(reportingClient, key: DevicePreviewFixtures.simKey)
        await waitUntil("timer armed") { reportingTimer.pendingCount == 1 }
        await reportingClient.emit(.status(.connecting), deviceKey: DevicePreviewFixtures.simKey)
        await waitUntil("timer cleared by the status") { reportingTimer.pendingCount == 0 }
        reportingTimer.fireAll()
        XCTAssertEqual(reporting.streamStatus, .connecting)

        // The physical iOS poll never times out the viewer.
        let physicalTimer = ManualTimer()
        let (physical, physicalClient) = await makeLoaded(
            initialKey: DevicePreviewFixtures.physicalKey, timer: physicalTimer, initialStatus: nil
        )
        await DevicePreviewFixtures.waitForStream(physicalClient, key: DevicePreviewFixtures.physicalKey)
        XCTAssertEqual(physicalTimer.pendingCount, 0)
        XCTAssertEqual(physical.streamStatus, .connecting)
    }

    func testHubViewerHidesItsPictureWhileReconnecting() async {
        let (model, client) = await makeLoaded()
        await streamLive(model, client, key: DevicePreviewFixtures.simKey)
        await client.emit(.status(.connecting), deviceKey: DevicePreviewFixtures.simKey)
        await waitUntil("reconnecting") { model.streamStatus == .connecting }
        XCTAssertNil(model.displayedImage)
        await client.emit(.status(.streaming), deviceKey: DevicePreviewFixtures.simKey)
        await waitUntil("streaming") { model.streamStatus == .streaming }
        XCTAssertNotNil(model.displayedImage)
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

    func testSuccessfulShutdownMovesOnOrClosesLikeRN() async {
        let (model, client) = await makeLoaded()
        await model.shutDownDevice()
        XCTAssertNil(model.alert)
        XCTAssertEqual(model.previews.count, 2)
        XCTAssertEqual(model.selectedPreview?.key, DevicePreviewFixtures.emulatorKey)
        XCTAssertFalse(model.shouldClose)
        let calls = await client.calls
        XCTAssertTrue(calls.contains(.shutdown(DevicePreviewFixtures.simKey)))

        var single = DeviceServiceSnapshot.preview
        single.sessions = [single.sessions[0]]
        let (only, _) = await makeLoaded(snapshot: single)
        await only.shutDownDevice()
        XCTAssertTrue(only.shouldClose, "the thread has no device left")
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

    func testHomeDoubleTapOnHubButNotOnPhysicalIphone() async {
        let clock = ManualClock()
        let (model, client) = await makeLoaded(clock: clock)
        await streamLive(model, client, key: DevicePreviewFixtures.simKey)
        XCTAssertTrue(model.press(.home))
        clock.advance(200)
        XCTAssertTrue(model.press(.home))
        XCTAssertFalse(model.press(.back), "iOS has no Back")
        await waitUntil("hub keys") { model.deliveredCommandCount == 2 }
        let hub = await sends(client)
        XCTAssertEqual(hub, [
            .send(.button(.home), deviceKey: DevicePreviewFixtures.simKey),
            .send(.button(.appSwitcher), deviceKey: DevicePreviewFixtures.simKey),
        ])

        let (physical, physicalClient) = await makeLoaded(initialKey: DevicePreviewFixtures.physicalKey, clock: clock)
        await streamLive(physical, physicalClient, key: DevicePreviewFixtures.physicalKey)
        XCTAssertTrue(physical.press(.home))
        clock.advance(100)
        XCTAssertTrue(physical.press(.home))
        XCTAssertFalse(physical.press(.rotate))
        XCTAssertFalse(physical.perform(gestureFrom: CGPoint(x: 5, y: 90), to: CGPoint(x: 5, y: 10), durationSeconds: 0.3, in: CGSize(width: 100, height: 100)),
                       "a physical iPhone takes taps only")
        await waitUntil("physical keys") { physical.deliveredCommandCount == 2 }
        let direct = await sends(physicalClient)
        XCTAssertEqual(direct, [
            .send(.button(.home), deviceKey: DevicePreviewFixtures.physicalKey),
            .send(.button(.home), deviceKey: DevicePreviewFixtures.physicalKey),
        ])
    }

    func testActionFailureShowsBannerUntilTheNextSuccess() async {
        let (model, client) = await makeLoaded(initialKey: DevicePreviewFixtures.emulatorKey)
        await streamLive(model, client, key: DevicePreviewFixtures.emulatorKey)
        await client.setActionFailure(.transport("HTTP 502"))
        XCTAssertTrue(model.press(.back))
        await waitUntil("failed") { model.actionError }
        await client.setActionFailure(nil)
        XCTAssertTrue(model.press(.back))
        await waitUntil("cleared") { !model.actionError && model.deliveredCommandCount == 1 }
    }

    func testStalledPollKeepsThePictureAndAFreshFrameClearsIt() async {
        let (model, client) = await makeLoaded(initialKey: DevicePreviewFixtures.physicalKey)
        await streamLive(model, client, key: DevicePreviewFixtures.physicalKey)
        await client.emit(.stalled("Physical iOS preview timed out."), deviceKey: DevicePreviewFixtures.physicalKey)
        await waitUntil("stalled") { model.stalledMessage != nil }
        XCTAssertNotNil(model.displayedImage)
        XCTAssertFalse(model.canControl)
        await client.emit(.frame(DevicePreviewFixtures.frame(seq: 1)), deviceKey: DevicePreviewFixtures.physicalKey)
        await client.emit(.frame(DevicePreviewFixtures.frame(seq: 2)), deviceKey: DevicePreviewFixtures.physicalKey)
        await waitUntil("recovered") { model.frame?.seq == 2 }
        XCTAssertNil(model.stalledMessage)
    }

    func testStaleFramesAreDropped() async {
        let (model, client) = await makeLoaded()
        await streamLive(model, client, key: DevicePreviewFixtures.simKey, seq: 5)
        await client.emit(.frame(DevicePreviewFixtures.frame(seq: 4, width: 50, height: 50)), deviceKey: DevicePreviewFixtures.simKey)
        await client.emit(.frame(DevicePreviewFixtures.frame(seq: 6, width: 60, height: 120)), deviceKey: DevicePreviewFixtures.simKey)
        await waitUntil("seq 6") { model.frame?.seq == 6 }
        XCTAssertEqual(model.frame?.width, 60)
    }

    func testShutdownGatingAndFailureAlert() async {
        let (model, client) = await makeLoaded()
        XCTAssertTrue(model.canShutDown, "a simulator can be shut down without a stream or control")
        await client.setActionFailure(.transport("simctl: device busy"))
        await model.shutDownDevice()
        XCTAssertEqual(model.alert, DevicePreviewAlert(title: "Could not shut down device", message: "simctl: device busy"))
        XCTAssertFalse(model.isShuttingDown)

        let (physical, _) = await makeLoaded(initialKey: DevicePreviewFixtures.physicalKey)
        XCTAssertFalse(physical.canShutDown)
    }

    func testToolVersionsRetryHostAndEmptyThreadClose() async {
        var snapshot = DeviceServiceSnapshot.preview
        snapshot.hostStatuses["mbp"] = DeviceHostStatusRecord(status: .failed, detail: "ssh: connection refused")
        let (model, client) = await makeLoaded(snapshot: snapshot)
        XCTAssertEqual(model.snapshot?.retryableHosts.map(\.id), ["mbp"])
        await model.retry(host: DeviceHostRecord(id: "mbp", label: "MacBook Pro"))
        await model.checkToolVersions()
        let calls = await client.calls.filter { $0 == .retryHost("mbp") || $0 == .inspectTools }
        XCTAssertEqual(calls, [.retryHost("mbp"), .inspectTools])
        model.showToolVersions()
        XCTAssertEqual(model.alert?.title, "Device tool versions")
        XCTAssertTrue(model.alert?.message.contains("Device hub: installed 0.9.4; required 0.9.4; running 0.9.4.") == true)

        let empty = DeviceServiceSnapshot(hosts: [], devices: [], sessions: [])
        let (closing, _) = await makeLoaded(snapshot: empty)
        XCTAssertTrue(closing.shouldClose)
    }
}
