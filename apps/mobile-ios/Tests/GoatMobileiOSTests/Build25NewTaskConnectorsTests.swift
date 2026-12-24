import CoreGraphics
import Foundation
import ImageIO
import SwiftUI
import UniformTypeIdentifiers
import XCTest
@testable import GoatMobileiOSCore
#if canImport(UIKit)
import UIKit
#endif

/// Build 25 lanes I3 and I7: New Task defaults, large photos and connector truth
/// (GP-14, ST-02, NQ-05, GP-01, GP-02, GP-03, GP-17; NQ-01 stays fixed).
@MainActor
final class Build25NewTaskConnectorsTests: XCTestCase {
    private nonisolated static let active = "env-b25-active", other = "env-b25-other"
    private let directory = FileManager.default.temporaryDirectory
        .appendingPathComponent("b25-i3i7-\(UUID().uuidString)", isDirectory: true)

    override func setUp() async throws {
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        LastExecutionMachineStore.shared.reset(primary: Self.active)
    }

    override func tearDown() async throws {
        LastExecutionMachineStore.shared.reset(primary: Self.active)
        try? FileManager.default.removeItem(at: directory)
    }

    // MARK: - Fixtures

    private final class Calls: @unchecked Sendable {
        private let lock = NSLock()
        private var items: [(method: String, params: String)] = []
        func add(_ method: String, _ params: String) { lock.withLock { items.append((method, params)) } }
        func params(_ method: String) -> [[String: Any]] {
            lock.withLock { items }.filter { $0.method == method }.compactMap { LiveGoatCoreClientProjections.parseJSONObject($0.params) }
        }
    }

    private func makeClient(connected: [String] = [active, other]) -> (client: LiveGoatCoreClient, bridge: FakeNativeClientBridge, calls: Calls) {
        let bridge = FakeNativeClientBridge(), calls = Calls()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines([Self.active, Self.other].map {
            PersistedPairedMachineRecord(
                environmentID: $0, nodeID: "node-\($0)", displayName: $0 == Self.active ? "Studio" : "Laptop",
                remoteNoisePubB64: Data(repeating: 0x42, count: 32).base64EncodedString(),
                relays: ["https://relay.example.test"], direct: [], hostAddress: "", routeKindRaw: "pen_relay"
            )
        })
        store.saveActiveMachineID(Self.active)
        let client = LiveGoatCoreClient(bridge: bridge, machineStore: store, enableNetworkMonitor: false)
        client.lock.withLock {
            client.activeMachineID = Self.active
            for id in connected { client.socketIDByEnv[id] = "sock-\(id)"; client.connectionStatusByEnv[id] = .online }
        }
        bridge.rpcResponder = { method, params in
            calls.add(method, params)
            switch method {
            case "list_refs":
                return (true, #"{"refs":[{"name":"main","current":true,"isDefault":true}],"nextCursor":null,"isRepo":true}"#, nil)
            case "start_thread": return (true, #"{"threadId":"thr-new"}"#, nil)
            default: return (true, "{}", nil)
            }
        }
        return (client, bridge, calls)
    }

    private func deliverProject(_ id: String = "proj-1", mode: String?, git: Bool = true, from environmentID: String = active, to client: LiveGoatCoreClient) {
        var project: [String: Any] = ["id": id, "title": id, "workspaceRoot": "/w/\(id)", "isGitRepository": git]
        project["defaultThreadEnvMode"] = mode
        client.frames.catalog.updateProjects(from: ["projects": [project]], environmentID: environmentID)
    }

    private func setDefaultMachine(_ value: String, on environmentID: String = active, _ client: LiveGoatCoreClient) {
        _ = client.frames.botSettings.handleFrame(
            "settings", root: ["settings": ["defaultExecutionMachine": value]], rawJSON: nil, environmentID: environmentID
        )
    }

    private func makeFlow(_ client: any GoatCoreClientProtocol) -> NewTaskFlowStore {
        NewTaskFlowStore(
            client: client,
            store: NewTaskDraftStore(fileURL: directory.appendingPathComponent("drafts/drafts.json"), scheduler: { _, work in work() }),
            shareHandoff: IncomingShareAttachmentHandoff(directory: nil)
        )
    }

    private func draft(_ id: String, project: String = "proj-1", on environmentID: String = active) -> GoatThreadDraft {
        GoatThreadDraft(requestId: id, environmentId: environmentID, projectId: project, defaultMachine: false, extras: [:])
    }

    // MARK: - GP-14: the project's New worktree default

    func testANewTaskStartsInANewWorktreeWhenTheProjectSaysSo() async throws {
        let (client, _, calls) = makeClient()
        deliverProject(mode: "worktree", to: client)
        let flow = makeFlow(client)
        await flow.loadContext()
        let model = NewTaskDraftModelCache(flow: flow).model(for: draft("wt"))
        XCTAssertEqual(model.workspace.mode, .worktree)
        model.text = "Fix the login page"
        model.configuration = ComposerConfiguration(modelID: "default")
        await model.loadInitialBranchIfNeeded()
        _ = await model.send()
        let strategy = try XCTUnwrap(calls.params("start_thread").first?["workspaceStrategy"] as? [String: Any])
        XCTAssertEqual(strategy["type"] as? String, "worktree", "the agent must not edit the main checkout")
        XCTAssertEqual(strategy["baseRef"] as? String, "main")
    }

    private func openDraft(_ id: String, _ client: LiveGoatCoreClient) async -> (NewTaskFlowStore, NewTaskDraftViewModel) {
        let flow = makeFlow(client)
        await flow.loadContext()
        return (flow, NewTaskDraftModelCache(flow: flow).model(for: draft(id)))
    }

    func testAWorkspaceThePersonChoseIsKept() async {
        let (client, _, _) = makeClient()
        deliverProject(mode: "worktree", to: client)
        let (flow, model) = await openDraft("chosen", client)
        model.toggleWorkspaceMode()
        XCTAssertEqual(model.workspace.mode, .local)
        await flow.refreshContext()
        _ = flow.activate(draft("chosen"))
        XCTAssertEqual(model.workspace.mode, .local)
        // Another project brings its own default again.
        deliverProject("proj-2", mode: "worktree", to: client)
        await flow.refreshContext()
        XCTAssertNil(flow.chooseProject(environmentId: Self.active, projectId: "proj-2", retargeting: "chosen"))
        XCTAssertEqual(model.workspace.mode, .worktree)
    }

    func testAnUntouchedDraftFollowsAProjectThatLoadsOrChangesLater() async {
        let (client, _, _) = makeClient()
        let (flow, model) = await openDraft("late", client)
        XCTAssertEqual(model.workspace.mode, .local)
        deliverProject(mode: "worktree", to: client)
        await flow.refreshContext()
        XCTAssertEqual(model.workspace.mode, .worktree)
        await model.loadInitialBranchIfNeeded()
        XCTAssertEqual(model.workspace.branch?.name, "main")
        deliverProject(mode: "local", to: client)
        await flow.refreshContext()
        XCTAssertEqual(model.workspace, NewTaskWorkspaceSelection(), "an automatically picked branch is not a choice")
    }

    func testLocalInheritedAndNonGitProjectsStartInLocal() async {
        for (mode, git) in [("local", true), (nil, true), ("worktree", false)] {
            let (client, _, _) = makeClient()
            deliverProject(mode: mode, git: git, to: client)
            let (_, model) = await openDraft("local-\(mode ?? "none")-\(git)", client)
            XCTAssertEqual(model.workspace.mode, .local, "\(mode ?? "none") git=\(git)")
        }
    }

    func testABranchPickedForAnEarlierModeDoesNotUndoTheDefault() async {
        let (client, bridge, _) = makeClient()
        deliverProject(mode: nil, to: client)
        let (flow, model) = await openDraft("race", client)
        bridge.rpcResponder = { _, _ in
            // The project's default arrives while the host still lists branches for Local.
            DispatchQueue.main.async {
                MainActor.assumeIsolated {
                    flow.store.update("race", keepsProjectDefault: true) { $0.workspace = NewTaskWorkspaceSelection(mode: .worktree) }
                }
            }
            return (true, #"{"refs":[{"name":"main","current":true}]}"#, nil)
        }
        let load = Task { await model.loadInitialBranchIfNeeded() }
        await load.value
        for _ in 0..<50 where model.workspace.mode != .worktree { await Task.yield() }
        XCTAssertEqual(model.workspace.mode, .worktree)
    }

    func testADraftFromAnEarlierBuildKeepsItsWorkspace() async throws {
        let (client, _, _) = makeClient()
        deliverProject(mode: "worktree", to: client)
        let flow = makeFlow(client)
        flow.store.update("old") { $0.environmentId = Self.active; $0.projectId = "proj-1"; $0.workspaceFollowsProject = nil }
        flow.store.update("old") { $0.workspaceFollowsProject = nil; $0.text = "typed" }
        await flow.loadContext()
        XCTAssertEqual(flow.store.record("old")?.workspace.mode, .local)
    }

    func testAMachineOpenedThroughAnotherOneGivesItsProjectDefault() async throws {
        let (client, bridge, _) = makeClient()
        client.frames.catalog.updateFleet(from: LiveGoatCoreClientProjections.parseJSONObject(Self.fleet) ?? [:], transportEnvironmentID: Self.active)
        bridge.rpcResponder = { method, _ in
            method == "get_machine_new_thread_options"
                ? (true, #"{"machineNewThreadOptions":{"projects":[{"id":"far","title":"far","workspaceRoot":"/w/far","defaultThreadEnvMode":"worktree"}],"providers":[],"worktreeProjectIds":["far"]}}"#, nil)
                : (true, "{}", nil)
        }
        let projects = try await client.openFleetMachine(environmentId: "peer-1")
        XCTAssertEqual(projects.map(\.defaultWorkspaceMode), [.worktree])
    }

    private static let fleet = #"{"snapshot":{"machines":[{"status":{"machine":{"nodeId":"peer-1","name":"Peer"},"state":"online","enabled":true,"link":{"phase":"connected"}},"penNodeId":"cccccccccccccccccccccccccc"}]}}"#

    // MARK: - ST-02: the Default machine setting

    func testLastUsedMachineIsTheOneTheLastTaskStartedOn() async throws {
        let (client, _, _) = makeClient()
        let before = try await client.loadNewTaskContext()
        XCTAssertEqual(before.environments.filter(\.isDefault).map(\.id), [Self.active])
        _ = try await client.enqueueNewThread(NewTaskEnqueueRequest(
            threadId: "t", commandId: "c", messageId: "m", createdAt: Date(), environmentId: Self.other, projectId: "p", cwd: nil,
            workspace: .init(), currentCheckoutBranch: nil, configuration: ComposerConfiguration(modelID: "default"), text: "Go", attachments: []
        ))
        let after = try await client.loadNewTaskContext()
        XCTAssertEqual(after.environments.filter(\.isDefault).map(\.id), [Self.other])
        client.lock.withLock { client.socketIDByEnv[Self.other] = nil; client.connectionStatusByEnv[Self.other] = .offline }
        let offline = try await client.loadNewTaskContext()
        XCTAssertEqual(offline.environments.filter(\.isDefault).map(\.id), [Self.active], "an offline last used machine is passed over")
    }

    func testAnUnknownDefaultMachineLeavesTheActiveOne() async throws {
        let (client, _, _) = makeClient()
        for value in ["removed-node", "hub", "last"] {
            setDefaultMachine(value, client)
            let context = try await client.loadNewTaskContext()
            XCTAssertEqual(context.environments.filter(\.isDefault).map(\.id), [Self.active], value)
        }
        setDefaultMachine("node-\(Self.other)", client)
        let context = try await client.loadNewTaskContext()
        XCTAssertEqual(context.environments.filter(\.isDefault).map(\.id), [Self.other], "Settings can save the node id")
    }

    func testNewThreadOpensOnTheDefaultMachine() async throws {
        let (client, _, _) = makeClient()
        setDefaultMachine(Self.other, client)
        let context = try await client.loadNewTaskContext()
        XCTAssertEqual(context.environments.filter(\.isDefault).map(\.id), [Self.other])
    }

    func testADraftOpenEarlierDoesNotReplaceTheDefaultMachine() async throws {
        let (client, _, _) = makeClient()
        setDefaultMachine(Self.other, client)
        let context = try await client.loadNewTaskContext()
        let preferred = NewTaskProjectPickerModel.resolvePreferredEnvironmentId(
            context: context, activeEnvironmentId: Self.active, defaultMachine: true
        )
        XCTAssertEqual(preferred, Self.other)
    }

    private func deliverRepository(_ id: String, from environmentID: String, _ client: LiveGoatCoreClient) {
        client.frames.catalog.updateProjects(from: ["projects": [[
            "id": id, "title": "goat", "workspaceRoot": "/w/goat", "isGitRepository": true, "repositoryIdentity": ["canonicalKey": "github.com/goat-si/goat"],
        ]]], environmentID: environmentID)
    }

    /// What tapping New thread does: the route names the last project, and the draft screen makes its model from it.
    private func newThread(_ flow: NewTaskFlowStore, _ id: String, project: String, on environmentID: String = active) -> NewTaskDraftViewModel {
        NewTaskDraftModelCache(flow: flow).model(for: GoatThreadDraft(
            requestId: id, environmentId: environmentID, projectId: project, defaultMachine: true
        ))
    }

    func testNewThreadMovesTheLastProjectToTheDefaultMachine() async throws {
        let (client, _, _) = makeClient()
        deliverRepository("goat-a", from: Self.active, client)
        deliverRepository("goat-b", from: Self.other, client)
        setDefaultMachine(Self.other, client)
        let flow = makeFlow(client)
        await flow.loadContext()
        let model = newThread(flow, "moved", project: "goat-a")
        XCTAssertEqual(model.record?.environmentId, Self.other)
        XCTAssertEqual(model.record?.projectId, "goat-b")
        // A draft for a named project, as other screens open it, stays there.
        let named = NewTaskDraftModelCache(flow: flow).model(for: draft("named", project: "goat-a"))
        XCTAssertEqual(named.record?.environmentId, Self.active)
        // Coming back to the draft does not move it again.
        flow.retarget("moved", environmentId: Self.active, projectId: "goat-a")
        XCTAssertEqual(newThread(flow, "moved", project: "goat-a").record?.environmentId, Self.active)
    }

    func testWithoutACopyThereNewThreadStartsWithNoProject() async throws {
        let (client, _, _) = makeClient()
        deliverRepository("goat-a", from: Self.active, client)
        setDefaultMachine(Self.other, client)
        let flow = makeFlow(client)
        await flow.loadContext()
        let model = newThread(flow, "none", project: "goat-a")
        XCTAssertEqual(model.record?.environmentId, Self.other)
        XCTAssertEqual(model.record?.projectId, newTaskNoProjectStartLocationID, "never another checkout")
    }

    func testAnOfflineDefaultMachineIsSaid() async throws {
        let (client, _, _) = makeClient(connected: [Self.active])
        deliverRepository("goat-a", from: Self.active, client)
        setDefaultMachine(Self.other, client)
        let flow = makeFlow(client)
        await flow.loadContext()
        let model = newThread(flow, "offline", project: "goat-a")
        XCTAssertEqual(model.record?.environmentId, Self.active)
        XCTAssertEqual(model.draftNotice, "Laptop is not connected, so this task starts on Studio.")
    }

    func testNewThreadOpensADefaultMachineBehindAnotherOne() async throws {
        let (client, bridge, calls) = makeClient()
        client.frames.catalog.updateFleet(from: LiveGoatCoreClientProjections.parseJSONObject(Self.fleet) ?? [:], transportEnvironmentID: Self.active)
        deliverRepository("goat-a", from: Self.active, client)
        setDefaultMachine("peer-1", client)
        bridge.rpcResponder = { method, params in
            calls.add(method, params)
            return method == "get_machine_new_thread_options"
                ? (true, #"{"machineNewThreadOptions":{"projects":[{"id":"goat-far","title":"goat","workspaceRoot":"/far/goat","repositoryIdentity":{"canonicalKey":"github.com/goat-si/goat"}}],"providers":[],"worktreeProjectIds":["goat-far"]}}"#, nil)
                : (true, "{}", nil)
        }
        let flow = makeFlow(client)
        await flow.loadContext()
        let model = newThread(flow, "far", project: "goat-a")
        model.text = "Fix it"
        model.configuration = ComposerConfiguration(modelID: "default")
        // A send while the machine opens waits, then asks again, because the task moved.
        let sent = await model.send()
        XCTAssertNil(sent)
        XCTAssertTrue(calls.params("start_thread").isEmpty)
        XCTAssertEqual(model.alert?.message, "It now starts in goat on Peer. Send again to start it there.")
        XCTAssertEqual(model.record?.environmentId, "peer-1")
        XCTAssertEqual(model.record?.projectId, "goat-far")
        XCTAssertEqual(model.text, "Fix it")
    }

    private static let twoPeers = #"{"snapshot":{"machines":[{"status":{"machine":{"nodeId":"peer-1","name":"Peer"},"state":"online","enabled":true,"link":{"phase":"connected"}},"penNodeId":"cccccccccccccccccccccccccc"},{"status":{"machine":{"nodeId":"peer-2","name":"Second"},"state":"online","enabled":true,"link":{"phase":"connected"}},"penNodeId":"dddddddddddddddddddddddddd"}]}}"#

    /// A New thread draft on the active machine whose default machine, a fleet one, is still being opened.
    private func openingDraft(_ id: String) async throws -> (flow: NewTaskFlowStore, model: NewTaskDraftViewModel, move: Task<Void, Never>) {
        let (client, bridge, _) = makeClient()
        client.frames.catalog.updateFleet(from: LiveGoatCoreClientProjections.parseJSONObject(Self.twoPeers) ?? [:], transportEnvironmentID: Self.active)
        deliverRepository("goat-a", from: Self.active, client)
        setDefaultMachine("peer-1", client)
        bridge.rpcResponder = { method, _ in
            method == "get_machine_new_thread_options"
                ? (true, #"{"machineNewThreadOptions":{"projects":[{"id":"goat-far","title":"goat","workspaceRoot":"/far/goat","repositoryIdentity":{"canonicalKey":"github.com/goat-si/goat"}}],"providers":[],"worktreeProjectIds":["goat-far"]}}"#, nil)
                : (true, "{}", nil)
        }
        let flow = makeFlow(client)
        await flow.loadContext()
        let model = newThread(flow, id, project: "goat-a")
        return (flow, model, try XCTUnwrap(flow.defaultMachineMoves[id]))
    }

    func testAChoiceMadeWhileTheDefaultMachineOpensWins() async throws {
        let machine = try await openingDraft("machine")
        let outcome = await machine.flow.selectEnvironmentOutcome(environmentId: "peer-2", draftId: "machine")
        await machine.move.value
        XCTAssertEqual(outcome, .switched)
        XCTAssertEqual(machine.model.record?.environmentId, "peer-2")

        let same = try await openingDraft("same")
        XCTAssertNil(same.flow.chooseProject(environmentId: Self.active, projectId: "goat-a", retargeting: "same"))
        await same.move.value
        XCTAssertEqual(same.model.record?.environmentId, Self.active)

        let stay = try await openingDraft("stay")
        let stayed = await stay.flow.selectEnvironmentOutcome(environmentId: Self.active, draftId: "stay")
        await stay.move.value
        XCTAssertEqual(stayed, .switched)
        XCTAssertEqual(stay.model.record?.environmentId, Self.active)
        XCTAssertNil(stay.model.draftNotice)
    }

    func testALinkThatNamesNoMachineStartsOnTheDefaultOne() async throws {
        let (client, _, _) = makeClient()
        deliverRepository("goat-a", from: Self.active, client)
        deliverRepository("goat-b", from: Self.other, client)
        setDefaultMachine(Self.other, client)
        let flow = makeFlow(client)
        await flow.loadContext()
        let models = NewTaskDraftModelCache(flow: flow)
        models.initialDestination = { .thread(.draft(GoatThreadDraft(environmentId: Self.active, projectId: "goat-a"))) }
        let model = models.model(for: GoatThreadDraft(requestId: "link", defaultMachine: false))
        XCTAssertEqual(model.record?.environmentId, Self.other)
        XCTAssertEqual(model.record?.projectId, "goat-b")
    }

    func testPickingTheShownBranchIsAChoice() async throws {
        let (client, _, _) = makeClient()
        deliverProject(mode: "worktree", to: client)
        let (flow, model) = await openDraft("branch", client)
        await model.loadInitialBranchIfNeeded()
        let picked = await flow.selectBranch(try XCTUnwrap(model.workspace.branch), draftId: "branch")
        XCTAssertTrue(picked)
        deliverProject(mode: "local", to: client)
        await flow.refreshContext()
        XCTAssertEqual(model.workspace.mode, .worktree)
    }

    // MARK: - NQ-05: photos over 10 MB

    func testASendWaitsForAPhotoThatIsStillBeingAdded() async throws {
        let (client, _, _) = makeClient()
        deliverProject(mode: "local", to: client)
        let (flow, model) = await openDraft("adding", client)
        model.importPickedData(Data("tiny".utf8), fileExtension: "jpg")
        XCTAssertTrue(flow.isSettingUp("adding"))
        await flow.finishAttaching(draftId: "adding")
        XCTAssertEqual(model.attachments.count, 1)
        let file = directory.appendingPathComponent("notes.txt")
        try Data("notes".utf8).write(to: file)
        model.importPickedFileURLs([file])
        XCTAssertTrue(flow.isSettingUp("adding"))
        await flow.finishAttaching(draftId: "adding")
        XCTAssertEqual(model.attachments.map(\.fileName).last, "notes.txt")
        // A library photo is read first and written after that.
        flow.addPastedImages(draftId: "adding") { model.importPickedData(Data("late".utf8), fileExtension: "jpg") }
        await flow.finishAttaching(draftId: "adding")
        XCTAssertEqual(model.attachments.count, 3)
        XCTAssertFalse(flow.isSettingUp("adding"))
    }

    /// Random pixels do not compress, so the file is really over the limit.
    private func writeNoise(_ name: String, width: Int, height: Int, type: UTType, orientation: Int = 1, alpha: Bool = false) throws -> URL {
        var generator = SystemRandomNumberGenerator()
        var words = (0..<(width * height)).map { _ in UInt32.random(in: .min ... .max, using: &generator) }
        let info = alpha ? CGImageAlphaInfo.premultipliedLast : .noneSkipLast
        let image = try words.withUnsafeMutableBytes { bytes in
            try XCTUnwrap(CGContext(
                data: bytes.baseAddress, width: width, height: height, bitsPerComponent: 8, bytesPerRow: width * 4,
                space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: info.rawValue
            )?.makeImage())
        }
        let url = directory.appendingPathComponent(name)
        let destination = try XCTUnwrap(CGImageDestinationCreateWithURL(url as CFURL, type.identifier as CFString, 1, nil))
        CGImageDestinationAddImage(destination, image, [
            kCGImageDestinationLossyCompressionQuality: 1.0, kCGImagePropertyOrientation: orientation,
        ] as CFDictionary)
        XCTAssertTrue(CGImageDestinationFinalize(destination))
        let size = try XCTUnwrap(url.resourceValues(forKeys: [.fileSizeKey]).fileSize)
        XCTAssertGreaterThan(size, 10 * 1024 * 1024, "the fixture must be over the limit")
        return url
    }

    private func pixels(_ uri: String) throws -> (width: Int, height: Int) {
        let url = try XCTUnwrap(URL(string: uri))
        let source = try XCTUnwrap(CGImageSourceCreateWithURL(url as CFURL, nil))
        let image = try XCTUnwrap(CGImageSourceCreateImageAtIndex(source, 0, nil))
        return (image.width, image.height)
    }

    func testALargePhotoIsResizedInTheThreadComposer() async throws {
        let photo = try writeNoise("IMG_1.jpg", width: 3000, height: 2400, type: .jpeg, orientation: 6)
        let vm = ThreadDetailViewModel(threadID: "thr-1", machineID: "mac-studio", client: PreviewGoatCoreClient())
        await vm.stageImportedFileURLsAsync([photo], stagingDirectory: directory.appendingPathComponent("stage"))
        XCTAssertNil(vm.sendErrorMessage)
        let item = try XCTUnwrap(vm.stagedAttachments.first)
        XCTAssertLessThanOrEqual(ThreadDetailViewModel.attachmentByteSize(for: item), ThreadDetailViewModel.maxImageAttachmentBytes)
        XCTAssertEqual(item.mimeType, "image/jpeg")
        let size = try pixels(item.localURI)
        XCTAssertEqual(size.width, 1600)
        XCTAssertEqual(size.height, 2000, "a portrait photo stays upright")
        XCTAssertNil(vm.validateStagedAttachmentsForSend(vm.stagedAttachments))
    }

    func testALargePhotoIsResizedInANewTask() async throws {
        let flow = makeFlow(PreviewGoatCoreClient())
        await flow.loadContext()
        let id = flow.activate(draft("photo", project: "proj-goat", on: "mac-studio"))
        let photo = try writeNoise("scan.png", width: 2200, height: 2200, type: .png)
        let refusal = await flow.addDraftFile(name: "scan.png", mimeType: "image/png", data: try Data(contentsOf: photo))
        XCTAssertNil(refusal)
        let item = try XCTUnwrap(flow.store.record(id)?.attachmentItems.first)
        XCTAssertLessThanOrEqual(ThreadDetailViewModel.attachmentByteSize(for: item), ThreadDetailViewModel.maxImageAttachmentBytes)
        XCTAssertEqual(item.fileName, "scan.jpg", "the name matches what the file now is")
    }

    func testAPastedImageOverTheLimitIsResized() async throws {
        let photo = try writeNoise("paste.png", width: 2200, height: 2200, type: .png)
        let vm = ThreadDetailViewModel(threadID: "thr-1", machineID: "mac-studio", client: PreviewGoatCoreClient())
        vm.stagePastedImages([ComposerPastedImagePayload(data: try Data(contentsOf: photo), mimeType: "image/png", fileExtension: "png")],
                             stagingDirectory: directory.appendingPathComponent("paste"))
        XCTAssertTrue(vm.isStagingAttachments, "a send waits for the smaller copy")
        await vm.waitForPendingAttachmentStaging()
        XCTAssertFalse(vm.isStagingAttachments)
        XCTAssertNil(vm.sendErrorMessage)
        let item = try XCTUnwrap(vm.stagedAttachments.first)
        XCTAssertLessThanOrEqual(ThreadDetailViewModel.attachmentByteSize(for: item), ThreadDetailViewModel.maxImageAttachmentBytes)
        let left = try FileManager.default.contentsOfDirectory(atPath: directory.appendingPathComponent("paste").path)
        XCTAssertTrue(left.isEmpty, "the large original is gone")
        vm.removeStagedAttachment(id: item.id)
        await vm.waitForPendingAttachmentCleanup()
    }

    func testATransparentImageStaysAPNGAndABrokenOneIsRefused() throws {
        let clear = try writeNoise("clear.png", width: 2200, height: 2200, type: .png, alpha: true)
        let image = try XCTUnwrap(ComposerImageFit.resizedIfTooLarge(clear, name: "clear.png", mimeType: "image/png"))
        XCTAssertEqual(image.mimeType, "image/png")
        XCTAssertLessThanOrEqual(image.data.count, 10 * 1024 * 1024)
        XCTAssertThrowsError(try ComposerImageFit.sendable(Data(count: 10 * 1024 * 1024 + 1), name: "bad.png", mimeType: "image/png")) {
            XCTAssertTrue($0.localizedDescription.contains("10 MB"))
        }
        let small = Data([1, 2, 3])
        XCTAssertEqual(try ComposerImageFit.sendable(small, name: "a.png", mimeType: "image/png").data, small, "an image within the limit is not touched")
    }

    // MARK: - GP-01, GP-03: what the host says about connectors

    private func serveConnectors(_ bridge: FakeNativeClientBridge, bots: String = "[]", approvals: String = "[]") {
        bridge.penHttpRequestHandler = { request in
            let body = switch request.path {
            case "/api/connectors/snapshot":
                #"{"connectors":[{"id":"gmail","displayName":"Gmail on \#(request.nodeID)","enabled":true,"onboardingState":"connected","health":"healthy"}],"pendingApprovals":\#(approvals)}"#
            case "/api/connectors/bots": #"{"bots":\#(bots)}"#
            default: #"{"ok":true}"#
            }
            return PenHttpUploadResponse(status: 200, contentType: "application/json", body: body)
        }
    }

    private static let externalAction = #"[{"kind":"external_action","approvalId":"ap-1","approvalHash":"ah-1","requestId":"rq","connectorId":"linear","accountId":"acct","toolName":"create_issue","actionClass":"write","recipientOrTarget":"ENG-42","argumentsPreview":"{\"title\":\"Bug\"}","allowedScopes":["once","standing_grant_exact"],"reason":"needs_approval","expiresAtMs":1800000000000}]"#

    func testABotWithoutBindingsHasFullAccess() async throws {
        let (client, bridge, _) = makeClient()
        serveConnectors(bridge, bots: #"[{"botId":"free","name":"Free"},{"botId":"null","name":"Null","connectors":null},{"botId":"bare","name":"Bare","connectors":{"policyVersion":1}},{"botId":"some","name":"Some","connectors":{"defaultAccess":"read_only","connectors":{"gmail":{"access":"off"}}}}]"#)
        guard case let .detailed(_, bots, _, _, _, _) = try await client.loadBotSettingsConnectors() else { return XCTFail("no details") }
        XCTAssertEqual(bots.map(\.defaultAccess), [.readWrite, .readWrite, .off, .readOnly], "the host reads bindings without a default as Off")
        XCTAssertEqual(bots.last?.connectorAccess, ["gmail": .off])
    }

    func testAHeldActionIsNotAnEmail() async throws {
        let (client, bridge, _) = makeClient()
        serveConnectors(bridge, approvals: Self.externalAction)
        guard case let .detailed(_, _, _, approvals, _, _) = try await client.loadBotSettingsConnectors() else { return XCTFail("no details") }
        let approval = try XCTUnwrap(approvals.first)
        if case .draft = approval.details { XCTFail("a Linear issue must not be presented as an email send") }
        if case .install = approval.details { XCTFail("a Linear issue must not be presented as an install") }
    }

    private func connector(_ state: String, _ health: String, enabled: Bool = true) -> SettingsBotConnector {
        SettingsBotConnector(id: "gmail", displayName: "Gmail", enabled: enabled, onboardingState: state, health: health)
    }

    func testTheHeldActionCardSaysWhatItAllows() async throws {
        let (client, bridge, _) = makeClient()
        serveConnectors(bridge, approvals: Self.externalAction)
        guard case let .detailed(_, _, _, approvals, _, _) = try await client.loadBotSettingsConnectors() else { return XCTFail("no details") }
        let approval = try XCTUnwrap(approvals.first)
        guard case let .externalAction(action) = approval.details else { return XCTFail("\(approval.details)") }
        XCTAssertEqual(action.expiresAt, Date(timeIntervalSince1970: 1_800_000_000))
        let model = SettingsBotConnectorsModel(load: { .noComputer }, canOpen: { _ in false }, onOpen: { _ in })
        let row = SettingsConnectorApprovalRow(model: model, approval: approval)
        XCTAssertEqual(row.titleText, "Approve action: create_issue")
        XCTAssertEqual(row.approveLabel, "Allow once")
        XCTAssertEqual(row.badgeText, "Write")
        XCTAssertEqual(row.standingChoices.map(\.label), ["Always allow for ENG-42"])
        XCTAssertEqual(row.standingChoices.map(\.scope), [.standingGrantExact])
        _ = try await client.performSettingsConnectorAction(.approveAction(id: approval.id, hash: approval.hash, scope: .standingGrantExact))
        let request = try XCTUnwrap(bridge.recordedPenHttpRequests.last)
        let body = LiveGoatCoreClientProjections.parseJSONObject(request.bodyText) ?? [:]
        XCTAssertEqual(body["scope"] as? String, "standing_grant_exact")
        XCTAssertEqual(body["approve"] as? Bool, true)
    }

    // MARK: - GP-02: a broken connector

    func testOnlyAHealthyConnectorReadsConnected() {
        let expected: [(String, String, String)] = [
            ("connected", "healthy", "Connected"), ("connected", "refused", "Refused"), ("connected", "unreachable", "Unreachable"),
            ("connected", "degraded", "Degraded"), ("connected", "stopped", "Stopped"), ("connected", "needs_auth", "Needs sign-in"),
            ("connected", "needs_reconsent", "Needs re-consent"), ("connected", "new_health", "Status unknown"),
            ("failed", "healthy", "Failed"), ("expired", "needs_auth", "Expired"), ("verifying", "healthy", "Setting up"),
            ("installing", "stopped", "Setting up"), ("disabled", "stopped", "Disabled"), ("pending_approval", "stopped", "Pending approval"),
        ]
        for (state, health, label) in expected {
            let status = SettingsConnectorStatus(connector(state, health))
            XCTAssertEqual(status.label, label, "\(state) / \(health)")
            XCTAssertEqual(status.tone == .success, label == "Connected", "\(state) / \(health)")
        }
        XCTAssertEqual(SettingsConnectorStatus(connector("connected", "healthy", enabled: false)).label, "Disabled")
    }

    // MARK: - GP-17: which computer

    private func makeConnectorsModel(_ client: any GoatCoreClientProtocol) -> SettingsBotConnectorsModel {
        SettingsBotConnectorsModel(
            load: { try await client.loadBotSettingsConnectors() }, canOpen: { _ in false }, onOpen: { _ in },
            setEnabled: { try await client.setBotSettingsConnectorEnabled(id: $0, enabled: $1) },
            perform: { try await client.performSettingsConnectorAction($0) },
            computerService: client as? any SettingsConnectorComputersServing
        )
    }

    private func names(_ model: SettingsBotConnectorsModel) -> [String]? {
        guard case let .detailed(connectors, _, _, _, _, _)? = model.snapshot else { return nil }
        return connectors.map(\.displayName)
    }

    func testConnectorsNamesTheComputerAndChangesOnlyTheChosenOne() async throws {
        let (live, bridge, _) = makeClient()
        serveConnectors(bridge)
        let unlocked = ProtectedDataGate(provider: FakeProtectedDataProvider(available: true))
        let gate = BootstrapCutoverGate(migrator: LegacyExpoSecureStoreMigrator(
            reader: LegacyExpoSecureStoreReader(backend: InMemoryKeychainBackend(), protectedDataGate: unlocked),
            protectedDataGate: unlocked,
            localCatalogMetadataProvider: SQLiteHotShellCatalogMetadataProvider(databasePath: "/nonexistent/connectors.db")
        ))
        _ = await gate.awaitMigration(waitForUnlock: false)
        let model = makeConnectorsModel(CutoverGatedGoatCoreClient(underlying: live, cutoverGate: gate))
        await model.refresh()
        XCTAssertEqual(model.computers.map(\.label), ["Studio", "Laptop"])
        XCTAssertEqual(model.selectedComputer?.label, "Studio")
        XCTAssertEqual(names(model), ["Gmail on node-\(Self.active)"])
        await model.selectComputer(Self.other)
        XCTAssertEqual(names(model), ["Gmail on node-\(Self.other)"])
        let before = bridge.recordedPenHttpRequests.count
        await model.toggle(connector("connected", "healthy"))
        await model.perform(.setBotAccess(botID: "b", connectorID: "gmail", access: .off))
        let sent = bridge.recordedPenHttpRequests.dropFirst(before)
        XCTAssertEqual(sent.filter { $0.method == "POST" }.count, 2)
        XCTAssertEqual(Set(sent.map(\.nodeID)), ["node-\(Self.other)"])
    }

    func testAChosenComputerThatGoesOfflineIsNotReplaced() async throws {
        let (client, bridge, _) = makeClient()
        serveConnectors(bridge)
        let model = makeConnectorsModel(client)
        await model.refresh()
        await model.selectComputer(Self.other)
        client.lock.withLock { client.connectionStatusByEnv[Self.other] = .offline }
        let before = bridge.recordedPenHttpRequests.count
        let saved = await model.perform(.saveSecret(connectorID: "gmail", slotName: "key", value: "v"))
        XCTAssertFalse(saved)
        await model.refresh()
        XCTAssertEqual(bridge.recordedPenHttpRequests.count, before, "nothing goes to the other computer")
        XCTAssertEqual(model.selectedComputerID, Self.other)
        XCTAssertNil(model.snapshot)
        XCTAssertEqual(model.error, "Laptop is offline. Connect it or choose another computer.")
        await model.selectComputer(Self.active)
        XCTAssertNil(model.error)
        XCTAssertEqual(names(model), ["Gmail on node-\(Self.active)"])
    }

    func testAComputerRemovedWhileShownTakesItsConnectorsAlong() async throws {
        let (client, bridge, _) = makeClient()
        serveConnectors(bridge)
        let model = makeConnectorsModel(client)
        await model.refresh()
        await model.selectComputer(Self.other)
        client.lock.withLock {
            client.machineOrder.removeAll { $0 == Self.other }
            client.pairedMachines[Self.other] = nil
            client.connectionStatusByEnv[Self.active] = .offline
        }
        await model.refresh(preservingSnapshotOnFailure: true)
        XCTAssertEqual(model.selectedComputerID, Self.active)
        XCTAssertNil(model.snapshot, "the removed computer's connectors must not show under another name")
    }

    // MARK: - Pictures of the changed page

    func testWriteConnectorSnapshots() async throws {
        #if canImport(UIKit)
        guard let path = ProcessInfo.processInfo.environment["GOAT_SNAPSHOT_DIR"], !path.isEmpty else {
            throw XCTSkip("Set GOAT_SNAPSHOT_DIR to write snapshots")
        }
        let folder = URL(fileURLWithPath: path, isDirectory: true)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let (client, bridge, _) = makeClient(), held = Self.externalAction
        bridge.penHttpRequestHandler = { request in
            let body = request.path == "/api/connectors/bots" ? #"{"bots":[{"botId":"goat","name":"GOAT Bot"}]}"#
                : #"{"connectors":[{"id":"gmail","displayName":"Gmail","enabled":true,"onboardingState":"connected","health":"healthy"},{"id":"linear","displayName":"Linear","enabled":true,"onboardingState":"connected","health":"refused","healthDetail":"The server refused the token."}],"pendingApprovals":\#(held)}"#
            return PenHttpUploadResponse(status: 200, contentType: "application/json", body: body)
        }
        let model = makeConnectorsModel(client)
        await model.refresh()
        for scheme in [ColorScheme.light, .dark] {
            let palette = GoatColorPalette.resolved(for: scheme)
            let page = NavigationStack { SettingsBotConnectorsPage(model: model) }
            let controller = UIHostingController(rootView: page.environment(\.goatPalette, palette).tint(palette.focus.color))
            controller.overrideUserInterfaceStyle = scheme == .dark ? .dark : .light
            let size = CGSize(width: 402, height: 1300)
            let window = UIWindow(frame: CGRect(origin: .zero, size: size))
            window.rootViewController = controller
            window.makeKeyAndVisible()
            controller.view.layoutIfNeeded()
            // discipline-allow: test-fixed-sleep layout settles before a headless render; no child process or deadline
            try? await Task.sleep(for: .milliseconds(600))
            let image = UIGraphicsImageRenderer(size: size).image { controller.view.layer.render(in: $0.cgContext) }
            try XCTUnwrap(image.pngData()).write(to: folder.appendingPathComponent("connectors-\(scheme == .dark ? "dark" : "light").png"))
            window.isHidden = true
        }
        #else
        throw XCTSkip("Snapshot rendering needs UIKit")
        #endif
    }
}
