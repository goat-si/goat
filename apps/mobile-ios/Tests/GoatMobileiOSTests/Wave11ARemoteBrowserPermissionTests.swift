import CoreGraphics
import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class Wave11ARemoteBrowserPermissionTests: XCTestCase {
    func testOperateDenialBlocksControlAndHidesActions() async {
        let caps = RemoteBrowserCapabilities(previewFrames: true, liveControl: true, computerUseStop: true, canOperate: false)
        let service = PreviewRemoteBrowserService(capabilities: caps)
        let model = RemoteBrowserViewModel(service: service, threadId: "thread")
        await model.load()
        XCTAssertEqual(model.statusNotice, "This device does not have permission to take control.")
        XCTAssertFalse(model.canTakeControl)
        XCTAssertFalse(model.showsAddressBar)
        XCTAssertFalse(model.showsStop)
        let taken = await model.takeControl()
        XCTAssertFalse(taken)
        XCTAssertFalse(model.handle(.click(x: 1, y: 1, clickCount: 1), containerSize: CGSize(width: 10, height: 10)))
        model.teardown()
    }
}
