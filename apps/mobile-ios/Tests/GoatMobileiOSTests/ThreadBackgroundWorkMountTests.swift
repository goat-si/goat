import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Stopping background work (RN `ThreadDetailScreen.tsx:641-756`, `threadExecution.ts:773-790`). What the status line shows is in
/// `Build27StatusLineTests`.
@MainActor
final class ThreadBackgroundWorkMountTests: XCTestCase {
    private func work(canOperate: Bool = true, items: [ThreadBackgroundWork.Item]? = nil) -> ThreadBackgroundWork {
        ThreadBackgroundWork(items: items ?? [
            .init(taskID: "cmd", kind: .command, label: "pnpm test", description: "pnpm test", childThreadID: nil, waiting: false),
        ], parentBusy: false, canOperateThread: canOperate)
    }

    private let scaffold = GoatThreadRef(environmentId: "mac-studio", threadId: "thr-ios-scaffold")

    func testWithoutPermissionNothingIsStopped() async {
        let store = ThreadBackgroundStopStore()
        let model = ThreadFloatingControlModel(stopStore: store)
        model.backgroundWork = work(canOperate: false)
        await model.stopTasks(thread: scaffold, client: PreviewGoatCoreClient())
        XCTAssertNil(store.request(for: scaffold))
    }
}
