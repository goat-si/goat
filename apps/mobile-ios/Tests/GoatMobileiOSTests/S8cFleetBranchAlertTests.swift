import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// S8c fix-check P2: a fleet draft explains why its machine stays on its branch before any write-scope check
/// (RN NewTaskContextPickerScreens.tsx:402-419 checks fleetTarget first).
@MainActor
final class S8cFleetBranchAlertTests: XCTestCase {
    func testAFleetDraftExplainsItsBranchEvenWithoutWriteScope() async {
        let client = PreviewGoatCoreClient()
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent("s8c-fleet-branch-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: directory) }
        let store = NewTaskDraftStore(fileURL: directory.appendingPathComponent("drafts.json"), scheduler: { _, work in work() })
        let fleet = try? XCTUnwrap(client.fleetTargetsByEnvironmentID.keys.sorted().first)
        guard let fleet else { return XCTFail("the preview client has no fleet machine") }
        var context = client.newTaskContext
        for index in context.environments.indices where context.environments[index].id == fleet {
            context.environments[index].canWriteSourceControl = false
        }
        client.newTaskContext = context
        let flow = NewTaskFlowStore(client: client, store: store)
        await flow.loadContext()
        let draftId = flow.activate(GoatThreadDraft(requestId: "r", environmentId: fleet, projectId: nil, extras: ["draftId": "fleet-d"]))
        XCTAssertFalse(flow.store.record(draftId).flatMap { flow.environment(for: $0) }?.canWriteSourceControl ?? false,
                       "the case under test: no write scope on the fleet machine")
        let model = NewTaskBranchListModel(flow: flow, draftId: draftId, debounceScheduler: { _, work in work() })
        let picked = await model.selectBranch(NewTaskBranchRef(name: "feature/x"))
        XCTAssertFalse(picked)
        XCTAssertEqual(flow.alert?.title.hasSuffix("stays on its branch"), true)
    }
}
