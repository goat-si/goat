import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Build 33: a new thread in a folder. The host knows no project called `goat2-folder:<path>` and starts in `cwd` exactly as it is
/// written, so the app sends the full path of the folder and no project.
@MainActor
final class Build33StartFolderTests: XCTestCase {
    private static let env = "env-b33-l9", peer = "node-b33-worker"
    private static let typed = "~/developer/new/700_projects/cli-jaw", full = "/Users/jun/developer/new/700_projects/cli-jaw"
    private let directory = FileManager.default.temporaryDirectory.appendingPathComponent("b33-l9-\(UUID().uuidString)", isDirectory: true)

    override func tearDown() async throws {
        LastExecutionMachineStore.shared.reset(primary: Self.env)
        try? FileManager.default.removeItem(at: directory)
    }

    // MARK: - Fixtures

    private func makeClient(online: Bool = true) -> (client: LiveGoatCoreClient, bridge: FakeNativeClientBridge) {
        let bridge = FakeNativeClientBridge()
        let machines = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        machines.savePairedMachines([PersistedPairedMachineRecord(
            environmentID: Self.env, nodeID: "node-\(Self.env)", displayName: "Studio",
            remoteNoisePubB64: Data(repeating: 0x42, count: 32).base64EncodedString(),
            relays: ["https://relay.example.test"], direct: [], hostAddress: "", routeKindRaw: "pen_relay"
        )])
        machines.saveActiveMachineID(Self.env)
        let client = LiveGoatCoreClient(bridge: bridge, machineStore: machines, enableNetworkMonitor: false)
        client.lock.withLock { client.activeMachineID = Self.env }
        setOnline(online, client)
        // Answers as `crates/goat2-host-assets/src/files/browse.rs` and `project_for_new_thread` do.
        bridge.rpcStructuredResponder = { method, params in
            let sent = LiveGoatCoreClientProjections.parseJSONObject(params) ?? [:]
            switch method {
            case "browse_directory":
                guard let path = sent["partialPath"] as? String, path.hasPrefix("~/developer/new/700_projects/cli-jaw/") else {
                    return (false, nil, "path_missing", "The folder does not exist.")
                }
                return (true, #"{"directoryBrowse":{"parentPath":"/Users/jun/developer/new/700_projects/cli-jaw","entries":[]}}"#, nil, nil)
            case "start_thread":
                if let project = sent["projectId"] as? String, project.hasPrefix("goat2-folder:") {
                    return (false, nil, "project_not_found", "no project \(project)")
                }
                return (true, #"{"threadId":"thr-new"}"#, nil, nil)
            default: return (true, "{}", nil, nil)
            }
        }
        return (client, bridge)
    }

    private func setOnline(_ online: Bool, _ client: LiveGoatCoreClient) {
        client.lock.withLock {
            client.socketIDByEnv[Self.env] = online ? "sock-b33" : nil
            client.connectionStatusByEnv[Self.env] = online ? .online : .offline
        }
    }

    private func starts(_ bridge: FakeNativeClientBridge) -> [[String: Any]] { sent("start_thread", bridge) }

    private func sent(_ method: String, _ bridge: FakeNativeClientBridge) -> [[String: Any]] {
        bridge.recordedRPCs.filter { $0.method == method }.compactMap { LiveGoatCoreClientProjections.parseJSONObject($0.paramsJSON) }
    }

    private func request(_ projectID: String, cwd: String?, worktree: String? = nil, id: String = "1") -> NewTaskEnqueueRequest {
        NewTaskEnqueueRequest(
            threadId: "thr-\(id)", commandId: "cmd-\(id)", messageId: "msg-\(id)", createdAt: Date(), environmentId: Self.env,
            projectId: projectID, cwd: cwd, workspace: NewTaskWorkspaceSelection(mode: .local, worktreePath: worktree),
            currentCheckoutBranch: nil, configuration: ComposerConfiguration(modelID: "default"), text: "Go", attachments: []
        )
    }

    private func params(_ projectID: String, cwd: String?, worktree: String? = nil) throws -> [String: Any] {
        try makeClient().client.buildStartThreadParams(
            environmentID: Self.env, transportEnvironmentID: Self.env, remoteMachine: nil, projectId: projectID, cwd: cwd,
            workspace: NewTaskWorkspaceSelection(mode: .local, worktreePath: worktree), configuration: ComposerConfiguration(modelID: "default"),
            text: "Go", uploadedAttachments: []
        )
    }

    // MARK: - The command

    func testAFolderIsSentAsAFolderAndNeverAsAProject() throws {
        let folder = try params("goat2-folder:/work/cli-jaw", cwd: "/work/cli-jaw")
        XCTAssertNil(folder["projectId"])
        XCTAssertEqual(folder["cwd"] as? String, "/work/cli-jaw")

        let withoutCwd = try params("goat2-folder:/work/cli-jaw", cwd: nil)
        XCTAssertNil(withoutCwd["projectId"])
        XCTAssertEqual(withoutCwd["cwd"] as? String, "/work/cli-jaw")
    }

    func testNoProjectSendsNeitherAProjectNorAFolder() throws {
        let home = try params("goat2-folder:~", cwd: "~")
        XCTAssertNil(home["projectId"])
        XCTAssertNil(home["cwd"], "the host starts at home without one")
    }

    // MARK: - Sending

    func testAMissingHomeFolderStartsNothing() async throws {
        let (client, bridge) = makeClient()
        do {
            _ = try await client.enqueueNewThread(request("goat2-folder:~/gone", cwd: "~/gone"))
            XCTFail("a folder that does not exist was started")
        } catch {
            XCTAssertTrue(GoatCoreError.userFacingMessage(for: error).contains("~/gone"), "\(error)")
        }
        XCTAssertTrue(starts(bridge).isEmpty)
    }

    // MARK: - The queue

    func testAFolderQueuedOfflineStartsInItsFullPath() async throws {
        let (client, bridge) = makeClient(online: false)
        _ = try await client.enqueueNewThread(request("goat2-folder:" + Self.typed, cwd: Self.typed))
        let waiting = try await client.pendingNewThreadCreations()
        XCTAssertEqual(waiting.first?.projectId, "goat2-folder:" + Self.typed, "the waiting row still names its folder")
        setOnline(true, client)
        await client.drainPendingOutbox(environmentID: Self.env)
        let start = try XCTUnwrap(starts(bridge).first)
        XCTAssertNil(start["projectId"])
        XCTAssertEqual(start["cwd"] as? String, Self.full)
    }

    /// Build 32 queued the project ID itself.
    func testAFolderQueuedByAnEarlierBuildStillStarts() async throws {
        let (client, bridge) = makeClient()
        _ = try bridge.enqueueOutbox(
            entryID: LiveGoatCoreClient.newThreadOutboxEntryID(messageId: "old"), clientRequestID: "cmd-old", environmentID: Self.env, scopeID: "thr-old",
            kind: .threadMessage, payloadJSON: LiveGoatCoreClientProjections.encodeJSON([
                "kind": "user", "text": "Go", "projectId": "goat2-folder:" + Self.typed, "cwd": Self.typed, "workspaceStrategy": ["type": "root"],
            ]), attachmentPaths: []
        )
        await client.drainPendingOutbox(environmentID: Self.env)
        let start = try XCTUnwrap(starts(bridge).first)
        XCTAssertNil(start["projectId"])
        XCTAssertEqual(start["cwd"] as? String, Self.full)
        XCTAssertEqual(start["text"] as? String, "Go")
    }

    /// The computer may have started it already. It refuses a repeated request whose contents changed.
    func testAQueuedStartWithoutTheIDIsRepeatedWordForWord() async throws {
        let (client, bridge) = makeClient()
        let payload = LiveGoatCoreClientProjections.encodeJSON(["kind": "user", "text": "Go", "cwd": "~", "workspaceStrategy": ["type": "root"]])
        _ = try bridge.enqueueOutbox(
            entryID: LiveGoatCoreClient.newThreadOutboxEntryID(messageId: "old"), clientRequestID: "cmd-old", environmentID: Self.env, scopeID: "thr-old",
            kind: .threadMessage, payloadJSON: payload, attachmentPaths: []
        )
        await client.drainPendingOutbox(environmentID: Self.env)
        XCTAssertEqual(starts(bridge).first?["cwd"] as? String, "~")
    }

    /// A phone without the right to read folders can still start in one. The computer expands `~` itself.
    func testAPhoneThatMayNotReadFoldersSendsThePathAsItIs() async throws {
        let (client, bridge) = makeClient()
        bridge.rpcStructuredResponder = { method, _ in
            if method == "browse_directory" { return (false, nil, "not_authorized", "") }
            return (true, #"{"threadId":"thr-new"}"#, nil, nil)
        }
        _ = try await client.enqueueNewThread(request("goat2-folder:~/cli-jaw", cwd: "~/cli-jaw"))
        XCTAssertNil(starts(bridge).first?["projectId"])
        XCTAssertEqual(starts(bridge).first?["cwd"] as? String, "~/cli-jaw")
    }

    func testABusyComputerDoesNotFailAQueuedTaskForGood() async throws {
        let (client, bridge) = makeClient()
        bridge.rpcStructuredResponder = { _, _ in (false, nil, "internal", "The host is busy.") }
        let params: [String: Any] = ["cwd": "~/cli-jaw"]
        do {
            _ = try await client.placedStart(params, transportEnvironmentID: Self.env)
            XCTFail("no failure")
        } catch { XCTAssertFalse(LiveGoatCoreClient.isPermanentOutboxDrainError(error), "\(error)") }
    }

    // MARK: - Another computer, reached through this one

    private func fleetRequest(_ folder: String) -> NewTaskFleetStartRequest {
        NewTaskFleetStartRequest(
            threadId: "thr-f", commandId: "cmd-f", messageId: "msg-f", createdAt: Date(), environmentId: Self.peer, transportEnvironmentId: Self.env,
            machineLabel: "Worker", projectId: "goat2-folder:" + folder, cwd: folder, workspace: NewTaskWorkspaceSelection(mode: .local),
            configuration: ComposerConfiguration(modelID: "default"), text: "Go", uploadedAttachments: []
        )
    }

    /// The host lists folders of another computer only for its own window (`phone_policy.rs`). The computer that runs the thread
    /// expands `~`.
    func testAHomeFolderOfAnotherComputerIsLeftToThatComputer() async throws {
        let (client, bridge) = makeClient()
        _ = try await client.startFleetThread(fleetRequest("~/cli-jaw"))
        XCTAssertNil(starts(bridge).first?["projectId"])
        XCTAssertEqual(starts(bridge).first?["cwd"] as? String, "~/cli-jaw")
        XCTAssertTrue(sent("browse_directory", bridge).isEmpty)
    }
}
