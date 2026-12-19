import Foundation
import XCTest
@testable import GoatMobileiOSCore

final class LiveFeatureTests: XCTestCase {
    private func client() async throws -> (LiveGoatCoreClient, FakeNativeClientBridge) {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines(["A", "B"].map {
            PersistedPairedMachineRecord(environmentID: $0, nodeID: $0, displayName: $0,
                remoteNoisePubB64: Data(repeating: 5, count: 32).base64EncodedString(),
                relays: ["wss://example.invalid"], direct: [], hostAddress: "", routeKindRaw: "pen_relay")
        })
        bridge.rpcResponder = { _, _ in (true, "{}", nil) }
        let live = LiveGoatCoreClient(bridge: bridge, machineStore: store, enableNetworkMonitor: false,
            goatBotSelection: { .init(botEnvironmentID: nil, pickedEnvironmentID: "B") })
        _ = try await live.loadWorkspaceSnapshot()
        live.drainQueue.sync {}
        for socket in bridge.openedSockets {
            bridge.emitInboundFrame(environmentID: socket.nodeID, socketID: socket.socketID,
                rawJSON: #"{"type":"phone_hello","environmentId":"\#(socket.nodeID)","trustLevel":"owner","scopes":["orchestration:operate","settings:write"]}"#)
            bridge.emitInboundFrame(environmentID: socket.nodeID, socketID: socket.socketID,
                rawJSON: #"{"type":"host_status","mobileRoutineCrud":true}"#)
        }
        live.drainQueue.sync {}
        return (live, bridge)
    }

    func testLiveBotPersistsOnlyConfirmedSessionAndChecksItsMachine() async throws {
        let (live, _) = try await client()
        let prefs = await MainActor.run { SettingsPreferences(storage: MemoryPreferenceStorage()) }
        live.botPreferences = { prefs }
        live.frames.botSettings.upsertBotProfileObject(environmentID: "B",
            botObject: ["botId": "goat", "role": "main", "sessionThreadId": "session"])
        let bots = try await live.goatBotList()
        XCTAssertEqual(bots.map(\.id), ["B::goat"])
        let ref = await prefs.document.goatBotRef
        XCTAssertEqual(ref, SettingsGoatBotRef(environmentId: "B", projectId: "goat2-folder:/", threadId: "session"))
        XCTAssertThrowsError(try live.confirmedBot("A::goat", thread: "session"))
        XCTAssertThrowsError(try live.confirmedBot("B::goat", thread: "previous"))
    }

    func testOnlyChangedFieldsAreSentAndGrantIsCleared() async throws {
        let (live, bridge) = try await client()
        let baseline = MobileRoutineEdit(id: "t", project: "p", thread: "b", title: "First",
            prompt: "[team routine definition available on desktop]", schedule: .interval(everyMilliseconds: 300000),
            enabled: true, notification: "important_updates")
        var edit = baseline
        edit.title = "Next"
        XCTAssertEqual(Set(try edit.fields(changedFrom: baseline).keys), ["scheduledTaskId", "title"])
        bridge.rpcResponder = { _, _ in
            (true, #"{"scheduledTask":{"scheduledTaskId":"t","title":"Next","projectId":"p","enabled":true,"schedule":{"type":"interval","everyMs":300000}}}"#, nil)
        }
        _ = try await live.saveRoutine(environmentID: "B", input: edit, baseline: baseline)
        XCTAssertEqual(bridge.recordedRPCs.last?.environmentID, "B")
        XCTAssertEqual(bridge.recordedRPCs.last?.method, "update_scheduled_task")
        live.frames.botSettings.cancelHostStatusWaiters(for: "B")
        do {
            try await live.deleteRoutine(environmentID: "B", id: "t")
            XCTFail("An old capability must not survive disconnect")
        } catch { XCTAssertFalse(bridge.recordedRPCs.contains { $0.method == "delete_scheduled_task" }) }
    }

    func testPairedAccountStaysScopedAndDeniesStaleWrite() async throws {
        let (live, bridge) = try await client()
        let service = await LiveSettingsAccountService(live)
        bridge.penHttpRequestHandler = { _ in PenHttpUploadResponse(status: 200,
            body: #"{"authenticated":true,"account":{"accountId":"acct","displayName":"Member"}}"#) }
        _ = try await service.loadStatus(machineID: "B")
        _ = try await service.unbind(machineID: "B")
        XCTAssertEqual(bridge.recordedPenHttpRequests.map(\.nodeID), ["B", "B"])
        XCTAssertEqual(bridge.recordedPenHttpRequests.map(\.path), ["/api/account/status", "/api/account/unbind"])
        live.frames.botSettings.cancelHostStatusWaiters(for: "B")
        do {
            _ = try await service.logout(machineID: "B")
            XCTFail("No writes after grant loss")
        } catch { XCTAssertEqual(bridge.recordedPenHttpRequests.count, 2) }
    }

    func testOperateOnlyAllowsToggleButNeverDeleteOrRotate() async throws {
        let (live, bridge) = try await client()
        live.frames.botSettings.handleFrame("phone_hello", root: ["scopes": ["orchestration:operate"]], environmentID: "B")
        bridge.rpcResponder = { _, _ in (true, #"{"scheduledTask":{"scheduledTaskId":"task","enabled":true}}"#, nil) }
        try await live.setScheduledTaskEnabled(environmentID: "B", taskID: "task", enabled: true)
        do { try await live.deleteRoutine(environmentID: "B", id: "task"); XCTFail("delete without grant") } catch {}
        do { _ = try await live.rotateWebhookSecret(environmentID: "B", id: "task"); XCTFail("rotation without grant") } catch {}
        XCTAssertEqual(bridge.recordedRPCs.filter { $0.method.contains("scheduled_task") }.map(\.method), ["update_scheduled_task"])
    }

    func testAccountCannotRevokeDevicesFromAnOlderSocket() async throws {
        let (live, bridge) = try await client()
        let service = await LiveSettingsAccountService(live)
        bridge.penHttpRequestHandler = { _ in PenHttpUploadResponse(status: 200,
            body: #"{"authenticated":true,"account":{"accountId":"acct"},"revoked":true}"#) }
        _ = try await service.loadStatus(machineID: "B")
        live.frames.botSettings.handleFrame("phones", root: ["phones": [["id": "one", "name": "Phone"]]], environmentID: "B")
        let rows = try await service.loadMeshDevices(machineID: "B")
        let id = try XCTUnwrap(rows.first?.id)
        live.lock.withLock { live.socketIDByEnv["B"] = "new-socket" }
        _ = try await service.loadStatus(machineID: "B")
        do { try await service.revokeMeshDevice(machineID: "B", deviceID: id); XCTFail("stale device") } catch {}
        XCTAssertFalse(bridge.recordedPenHttpRequests.contains { $0.path.hasSuffix("/revoke") })
    }

    func testHostSelectedForCreationDeletionAndSigningSecretRotation() async throws {
        let (live, bridge) = try await client()
        let client: any GoatCoreClientProtocol = live
        bridge.rpcResponder = { method, _ in
            switch method {
            case "create_scheduled_task":
                return (true, #"{"scheduledTask":{"scheduledTaskId":"t","title":"Job","projectId":"p","enabled":true,"schedule":{"type":"fixed_time","timeOfDay":"10:00"}}}"#, nil)
            case "delete_scheduled_task":
                return (true, #"{"scheduledTaskDeleted":true}"#, nil)
            case "rotate_scheduled_task_webhook_token":
                return (true, #"{"scheduledTaskWebhookRotation":{"task":{"scheduledTaskId":"t"},"secretAlreadyRevealed":true}}"#, nil)
            default: return (false, nil, "unexpected method")
            }
        }
        let input = MobileRoutineEdit(id: nil, project: "p", thread: "bot", title: "Job", prompt: "Check",
            schedule: .fixedTime(timeOfDay: "10:00", weekdays: nil), enabled: true, notification: nil)
        let created = try await client.upsertScheduledTask(environmentID: "B", input: input, baseline: nil)
        XCTAssertEqual(created.id, "t")
        let shown = try await client.rotateScheduledTaskWebhookSecret(environmentID: "B", taskID: created.id)
        XCTAssertNil(shown)
        try await client.deleteScheduledTask(environmentID: "B", taskID: created.id)
        let sent = bridge.recordedRPCs.filter { $0.method.contains("scheduled_task") }
        XCTAssertEqual(sent.map(\.method), ["create_scheduled_task", "rotate_scheduled_task_webhook_token", "delete_scheduled_task"])
        XCTAssertEqual(sent.map(\.environmentID), ["B", "B", "B"])
        let fields = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(sent[0].paramsJSON))
        XCTAssertEqual(fields["boundThreadId"] as? String, "bot")
        XCTAssertNil(fields["gateScript"])
        XCTAssertNil(fields["freshSession"])
    }
}
