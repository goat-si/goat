import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class S13aRemoteBrowserSurfaceTests: XCTestCase {
    func testDesktopUnavailableCopy() {
        XCTAssertEqual(RemoteBrowserUnavailableReason.tabClosed.message(for: .desktop), "The window is closed.")
        XCTAssertEqual(RemoteBrowserUnavailableReason.waitingForTab.message(for: .desktop), "Waiting for the agent's window...")
        XCTAssertEqual(RemoteBrowserUnavailableReason.hostUnsupported.message(for: .desktop), "Live view is not supported on this host.")
        XCTAssertEqual(RemoteBrowserUnavailableReason.liveAccessOff.message(for: .desktop), "This machine does not share its desktop with other devices.")
        XCTAssertEqual(RemoteBrowserUnavailableReason.liveAccessViewOnly.message(for: .desktop), "View only. This machine lets other devices watch its desktop but not control it.")
    }
}

extension S13aRemoteBrowserSurfaceTests {
    func testEachSurfaceRoutesControlAndKeepsItsStoppedPresentation() async {
        for surface in [RemoteBrowserSurface.browser, .desktop] {
            let service = PreviewRemoteBrowserService()
            let model = RemoteBrowserViewModel(service: service, threadId: "thread", surface: surface)
            await model.load()
            for _ in 0..<10_000 {
                if model.frame != nil { break }
                await Task.yield()
            }
            XCTAssertNotNil(model.frame)
            XCTAssertEqual(model.showsTabMenu, surface == .browser)
            XCTAssertEqual(model.showsAddressBar, surface == .browser)
            XCTAssertEqual(surface.title, surface == .browser ? "Browser" : "Desktop")
            XCTAssertEqual(surface.stopLabel, surface == .browser ? "Stop browser control" : "Stop screen control")
            XCTAssertEqual(surface.textPlaceholder, surface == .browser ? "Type into the browser..." : "Type text...")
            let granted = await model.takeControl()
            XCTAssertTrue(granted)
            model.textDraft = "hello"
            model.sendText()
            for _ in 0..<10_000 {
                if !(await service.recordedInputs()).isEmpty { break }
                await Task.yield()
            }
            let inputs = await service.recordedInputs()
            XCTAssertFalse(inputs.isEmpty)
            let released = await model.releaseControl()
            XCTAssertTrue(released)
            await model.emergencyStop()
            XCTAssertEqual(model.unavailableReason, surface == .desktop ? .stopped : nil)
            XCTAssertNotNil(model.frame)
            XCTAssertFalse(model.hasControlLease)
            let calls = service.recordedSurfaces()
            for method in ["liveAccess", "frames", "controlUpdates", "takeControl", "releaseControl", "sendInput", "stop"] {
                XCTAssertEqual(calls[method]?.first, surface, "\(method) must use the selected surface")
            }
            model.teardown()
        }
    }

    func testStopFailureUsesSurfaceCopy() async {
        for surface in [RemoteBrowserSurface.browser, .desktop] {
            let service = PreviewRemoteBrowserService()
            let model = RemoteBrowserViewModel(service: service, threadId: "thread", surface: surface)
            await model.load()
            await service.setFailsStop(true)
            await model.emergencyStop()
            XCTAssertEqual(model.errorMessage, surface == .browser ? "Could not stop browser control." : "Could not stop computer use.")
            model.teardown()
        }
    }
}
