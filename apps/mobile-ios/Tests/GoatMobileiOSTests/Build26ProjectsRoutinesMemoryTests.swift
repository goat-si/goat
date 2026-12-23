import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Build 26 lane I6: project edits, routine destinations, memory pages, Add route and the machine page.
@MainActor
final class Build26ProjectsRoutinesMemoryTests: XCTestCase {
    private static let nodeID = "ab23cd45ef67gh23ij45kl67mn"

    // MARK: Projects: the record

    private static let setupScript: [String: Any] = [
        "id": "setup", "name": "Set up", "command": "pnpm install", "icon": "configure", "runOnWorktreeCreate": true,
        "async": false, "stopOnSettle": true, "previewUrl": "http://localhost:3000", "autoOpenPreview": true, "futureField": "kept",
    ]

    private static func project(_ overrides: [String: Any] = [:]) -> [String: Any] {
        var row: [String: Any] = [
            "id": "proj-1", "title": "GOAT", "workspaceRoot": "/work/goat", "autoPull": true, "defaultThreadEnvMode": "worktree",
            "defaultModelSelection": ["instanceId": "codex", "model": "gpt-6-sol", "options": [["id": "effort", "value": "high"]]],
            "projectIcon": ["kind": "monogram", "text": "GO", "color": "teal"],
            "scripts": [setupScript, ["id": "check", "name": "Check", "command": "pnpm test", "icon": "test", "runOnWorktreeCreate": false, "runAsCheck": true]],
            "createdAt": "2026-12-01T00:00:00Z", "updatedAt": "2026-12-01T00:00:00Z", "deletedAt": NSNull(),
        ]
        for (key, value) in overrides { row[key] = value }
        return row
    }

    private static let folders: [[String: Any]] = [
        ["id": "goat", "path": "/work/goat", "label": "Main", "isGit": true, "primary": true, "secrets": ["env": [["key": "TOKEN", "reference": "op://a/b/c"]]]],
        ["id": "docs", "path": "/work/docs", "label": "docs", "isGit": true, "primary": false],
    ]

    private func json(_ value: Any?) -> String { value.map { LiveGoatCoreClientProjections.encodeJSON(["v": $0]) } ?? "nil" }

    func testAProjectRecordReadsWhatTheComputerStores() throws {
        let record = try XCTUnwrap(SettingsProjectRecord.parse(Self.project(["memberRoots": Self.folders])))
        XCTAssertEqual(record.workspaceRoot, "/work/goat")
        XCTAssertTrue(record.autoPull)
        XCTAssertEqual(record.threadEnvMode, .worktree)
        XCTAssertEqual(record.defaultModel?.instanceID, "codex")
        XCTAssertEqual(record.defaultModel?.model, "gpt-6-sol")
        XCTAssertEqual(record.icon, .monogram(text: "GO", color: "teal"))
        XCTAssertEqual(record.scripts.map(\.id), ["setup", "check"])
        XCTAssertEqual(record.scripts.first?.runAsync, false)
        XCTAssertEqual(record.scripts.last?.runAsCheck, true)
        XCTAssertEqual(record.memberRoots.map(\.path), ["/work/goat", "/work/docs"])
        XCTAssertEqual(record.memberRoots.map(\.isPrimary), [true, false])
        let plain = try XCTUnwrap(SettingsProjectRecord.parse(["id": "p", "title": "P", "workspaceRoot": "/p", "defaultModelSelection": NSNull(), "scripts": []]))
        XCTAssertNil(plain.defaultModel)
        XCTAssertEqual(plain.threadEnvMode, .inherit)
        XCTAssertFalse(plain.autoPull)
        XCTAssertNil(plain.icon)
        XCTAssertNil(SettingsProjectRecord.parse(["title": "no id"]))
    }

    func testSavingTheActionListKeepsEveryFieldOfTheOnesThatDidNotChange() throws {
        let record = try XCTUnwrap(SettingsProjectRecord.parse(Self.project()))
        XCTAssertEqual(json(SettingsProjectPatch.scripts(record.scripts).wireFields["scripts"]), json(Self.project()["scripts"]))
    }

    func testEditingAnActionTakesTheRoleFromTheActionThatHadIt() throws {
        let record = try XCTUnwrap(SettingsProjectRecord.parse(Self.project()))
        var draft = SettingsProjectScriptDraft(script: record.scripts[1])
        XCTAssertEqual(draft.name, "Check")
        XCTAssertTrue(draft.runAsCheck)
        draft.name = " Check all "
        draft.runOnWorktreeCreate = true
        draft.waitForSetup = true
        let next = try XCTUnwrap(SettingsProjectScriptEdits.upsert(draft, editingID: "check", into: record.scripts, takenIDs: ["setup", "check"]))
        XCTAssertEqual(next.map(\.id), ["setup", "check"])
        let wire = try XCTUnwrap(SettingsProjectPatch.scripts(next).wireFields["scripts"] as? [[String: Any]])
        XCTAssertEqual(wire[0]["runOnWorktreeCreate"] as? Bool, false, "Only one action sets up a worktree")
        XCTAssertNil(wire[0]["async"], "async only means something on the setup action")
        XCTAssertEqual(wire[0]["futureField"] as? String, "kept")
        XCTAssertEqual(wire[0]["previewUrl"] as? String, "http://localhost:3000")
        XCTAssertEqual(wire[1]["name"] as? String, "Check all")
        XCTAssertEqual(wire[1]["runOnWorktreeCreate"] as? Bool, true)
        XCTAssertEqual(wire[1]["async"] as? Bool, false)
        XCTAssertEqual(wire[1]["runAsCheck"] as? Bool, true)
        XCTAssertNil(SettingsProjectScriptEdits.upsert(draft, editingID: "gone", into: record.scripts, takenIDs: []))
    }

    func testANewActionGetsAnIDTheHostAccepts() throws {
        XCTAssertEqual(SettingsProjectScriptEdits.nextID(name: "Run all Tests!", taken: []), "run-all-tests")
        XCTAssertEqual(SettingsProjectScriptEdits.nextID(name: "검사", taken: []), "script")
        XCTAssertEqual(SettingsProjectScriptEdits.nextID(name: "Check", taken: ["check", "check-2"]), "check-3")
        let long = SettingsProjectScriptEdits.nextID(name: String(repeating: "abcde ", count: 9), taken: ["abcde-abcde-abcde-abcde"])
        XCTAssertLessThanOrEqual(long.count, 24)
        XCTAssertNotNil(long.range(of: "^[a-z0-9][a-z0-9-]{0,23}$", options: .regularExpression))
        var draft = SettingsProjectScriptDraft()
        XCTAssertFalse(draft.isComplete)
        draft.name = "Lint"
        draft.command = " pnpm lint "
        XCTAssertTrue(draft.isComplete)
        let added = try XCTUnwrap(SettingsProjectScriptEdits.upsert(draft, editingID: nil, into: [], takenIDs: []))
        XCTAssertEqual(json(SettingsProjectPatch.scripts(added).wireFields["scripts"]), json([
            ["id": "lint", "name": "Lint", "command": "pnpm lint", "icon": "play", "runOnWorktreeCreate": false],
        ]))
    }

    func testAProjectDefaultSendsOnlyItsOwnField() {
        let model = SettingsProjectModelSelection(instanceID: "claude", model: "opus")
        XCTAssertEqual(json(SettingsProjectPatch.defaultModel(model).wireFields), json(["defaultModelSelection": ["instanceId": "claude", "model": "opus"]]))
        XCTAssertEqual(json(SettingsProjectPatch.defaultModel(nil).wireFields), json(["defaultModelSelection": NSNull()]))
        XCTAssertEqual(json(SettingsProjectPatch.threadEnvMode(.local).wireFields), json(["defaultThreadEnvMode": "local"]))
        XCTAssertEqual(json(SettingsProjectPatch.threadEnvMode(.inherit).wireFields), json(["defaultThreadEnvMode": NSNull()]))
        XCTAssertEqual(json(SettingsProjectPatch.autoPull(false).wireFields), json(["autoPull": false]))
        XCTAssertEqual(json(SettingsProjectPatch.icon(nil).wireFields), json(["projectIcon": NSNull()]))
        XCTAssertEqual(json(SettingsProjectPatch.workspaceRoot("/work/new", memberRoots: []).wireFields), json(["workspaceRoot": "/work/new"]))
    }

    func testTheIconFormChecksWhatTheHostWouldRefuse() {
        var draft = SettingsProjectIconDraft(icon: nil, title: "Goat mobile")
        XCTAssertEqual(draft.kind, .monogram)
        XCTAssertEqual(draft.monogram, "GM")
        draft.color = "rose"
        XCTAssertEqual(draft.icon, .monogram(text: "GM", color: "rose"))
        XCTAssertEqual(json(SettingsProjectPatch.icon(draft.icon).wireFields), json(["projectIcon": ["kind": "monogram", "text": "GM", "color": "rose"]]))
        for (text, problem) in [("", SettingsProjectIconDraft.Problem.monogramEmpty), ("ABC", .monogramTooLong), ("-A", .monogramStart)] {
            draft.monogram = text
            XCTAssertEqual(draft.problem, problem, text)
            XCTAssertNil(draft.icon)
        }
        draft.monogram = "고트"
        XCTAssertNil(draft.problem)
        draft.kind = .emoji
        XCTAssertEqual(draft.problem, .emojiEmpty)
        draft.emoji = "🐐"
        XCTAssertEqual(draft.icon, .emoji("🐐"))
        let symbol = SettingsProjectIconDraft(icon: .symbol(name: "code", color: "sky"), title: "x")
        XCTAssertEqual(symbol.icon, .symbol(name: "code", color: "sky"))
    }

    // MARK: Projects: edits

    private final class ProjectService: SettingsProjectEditing, @unchecked Sendable {
        private let lock = NSLock()
        private var stored: [String: SettingsProjectRecord]
        private var sent: [(environmentID: String, projectID: String, patch: SettingsProjectPatch)] = []
        private var refusal: String?
        nonisolated(unsafe) var others: [SettingsProjectRecord] = []
        init(_ stored: [String: SettingsProjectRecord]) { self.stored = stored }
        var patches: [(environmentID: String, projectID: String, patch: SettingsProjectPatch)] { lock.withLock { sent } }
        func change(_ environmentID: String, _ body: (inout SettingsProjectRecord) -> Void) { lock.withLock { body(&stored[environmentID]!) } }
        func refuse(_ message: String?) { lock.withLock { refusal = message } }
        func loadRecords(environmentID: String) async throws -> [SettingsProjectRecord] { lock.withLock { (stored[environmentID].map { [$0] } ?? []) + others } }
        func models(environmentID: String) async -> [ComposerModelOption] { [] }
        func save(environmentID: String, projectID: String, patch: SettingsProjectPatch) async throws -> SettingsProjectRecord {
            try lock.withLock {
                sent.append((environmentID, projectID, patch))
                if let refusal { throw GoatCoreError.rpcFailure(message: refusal) }
                switch patch {
                case .scripts(let scripts): stored[environmentID]?.scripts = scripts
                case .memberRoots(let roots): stored[environmentID]?.memberRoots = roots
                case .icon(let icon): stored[environmentID]?.icon = icon
                case .autoPull(let on): stored[environmentID]?.autoPull = on
                case .threadEnvMode(let mode): stored[environmentID]?.threadEnvMode = mode
                case .defaultModel(let model): stored[environmentID]?.defaultModel = model
                case .workspaceRoot(let path, let roots): stored[environmentID]?.workspaceRoot = path; stored[environmentID]?.memberRoots = roots
                }
                return stored[environmentID]!
            }
        }
    }

    private static func member(_ environmentID: String) -> SettingsProjectOverviewMember {
        SettingsProjectOverviewMember(projectID: "proj-1", environmentID: environmentID, title: "GOAT", workspaceRoot: "/work/goat")
    }

    private static func record(_ overrides: [String: Any] = [:]) throws -> SettingsProjectRecord {
        try XCTUnwrap(SettingsProjectRecord.parse(project(overrides)))
    }

    func testAnActionAddedOnTheComputerMeanwhileSurvivesAnEditFromThePhone() async throws {
        let service = ProjectService(["mac": try Self.record()])
        let model = SettingsProjectEditingModel(service: service)
        let member = Self.member("mac")
        await model.load([member])
        XCTAssertEqual(model.record(for: member)?.scripts.map(\.id), ["setup", "check"])
        service.change("mac") { $0.scripts.append(SettingsProjectScriptRecord(id: "deploy", name: "Deploy", command: "make deploy")) }
        var draft = SettingsProjectScriptDraft()
        draft.name = "Lint"
        draft.command = "pnpm lint"
        let added = await model.saveScript(draft, editingID: nil, member: member)
        XCTAssertTrue(added)
        XCTAssertEqual(model.record(for: member)?.scripts.map(\.id), ["setup", "check", "deploy", "lint"])
        let deleted = await model.deleteScript(id: "check", member: member)
        XCTAssertTrue(deleted)
        XCTAssertEqual(model.record(for: member)?.scripts.map(\.id), ["setup", "deploy", "lint"])
    }

    func testARefusedEditSaysWhyAndKeepsTheStoredValue() async throws {
        let service = ProjectService(["mac": try Self.record()])
        let model = SettingsProjectEditingModel(service: service)
        let member = Self.member("mac")
        await model.load([member])
        service.refuse("Not allowed here.")
        let saved = await model.save(.autoPull(false), member: member)
        XCTAssertFalse(saved)
        XCTAssertEqual(model.errors[member.id], "Not allowed here.")
        XCTAssertEqual(model.record(for: member)?.autoPull, true)
        XCTAssertTrue(model.saving.isEmpty)
    }

    func testTaskFoldersAreAddedAndRemovedButNeverTheProjectsOwn() async throws {
        let service = ProjectService(["mac": try Self.record()])
        let model = SettingsProjectEditingModel(service: service)
        let member = Self.member("mac")
        await model.load([member])
        let added = await model.addFolder(" /work/docs ", member: member)
        XCTAssertTrue(added)
        guard case .memberRoots(let sent)? = service.patches.last?.patch else { return XCTFail("No folders were sent") }
        XCTAssertEqual(sent.map(\.path), ["/work/goat", "/work/docs"], "The first added folder keeps the project's own one first")
        XCTAssertEqual(sent.map(\.isPrimary), [true, false])
        let again = await model.addFolder("/work/docs/", member: member)
        XCTAssertFalse(again, "A folder is listed once")
        service.change("mac") { $0.memberRoots = SettingsProjectRecord.parse(Self.project(["memberRoots": Self.folders]))!.memberRoots }
        await model.load([member])
        let primary = await model.removeFolder(id: "goat", member: member)
        XCTAssertFalse(primary)
        let removed = await model.removeFolder(id: "docs", member: member)
        XCTAssertTrue(removed)
        XCTAssertEqual(model.record(for: member)?.memberRoots.map(\.id), ["goat"])
    }

    func testMovingATaskFolderProjectSendsItsFoldersToo() async throws {
        let service = ProjectService(["mac": try Self.record(["memberRoots": Self.folders])])
        let model = SettingsProjectEditingModel(service: service)
        let member = Self.member("mac")
        await model.load([member])
        let moved = await model.changeProjectFolder("/work/goat-v2", member: member)
        XCTAssertTrue(moved)
        let fields = try XCTUnwrap(service.patches.last?.patch.wireFields)
        XCTAssertEqual(fields["workspaceRoot"] as? String, "/work/goat-v2")
        let roots = try XCTUnwrap(fields["memberRoots"] as? [[String: Any]])
        XCTAssertEqual(roots.map { $0["path"] as? String }, ["/work/goat-v2", "/work/docs"])
        XCTAssertEqual(roots.first?["primary"] as? Bool, true)
        XCTAssertNotNil(roots.first?["secrets"], "The project's folder keeps its own secrets")
        XCTAssertNil(roots.first?["isGit"], "The host refuses fields it derives itself")
        XCTAssertNil(roots.last?["primary"])
    }

    func testMovingTheProjectOntoAMemberFolderKeepsThatFoldersOwnSettings() async throws {
        let service = ProjectService(["mac": try Self.record(["memberRoots": Self.folders])])
        let model = SettingsProjectEditingModel(service: service)
        let member = Self.member("mac")
        await model.load([member])
        let moved = await model.changeProjectFolder("/work/docs", member: member)
        XCTAssertTrue(moved)
        let roots = try XCTUnwrap(service.patches.last?.patch.wireFields["memberRoots"] as? [[String: Any]])
        XCTAssertEqual(json(roots), json([["path": "/work/docs", "primary": true], ["path": "/work/goat"]]), "Both folders stay, so the host keeps what each one has")
    }

    func testMovingTheProjectFolderKeepsItsIDAndTheNameThePersonGaveIt() async throws {
        let service = ProjectService(["mac": try Self.record(["memberRoots": Self.folders])])
        let model = SettingsProjectEditingModel(service: service)
        let member = Self.member("mac")
        await model.load([member])
        _ = await model.changeProjectFolder("/work/goat-v2", member: member)
        let first = try XCTUnwrap((service.patches.last?.patch.wireFields["memberRoots"] as? [[String: Any]])?.first)
        XCTAssertEqual(first["id"] as? String, "goat")
        XCTAssertEqual(first["label"] as? String, "Main")
    }

    func testAProjectMovedOnTheComputerCanBeMovedBack() async throws {
        let service = ProjectService(["mac": try Self.record()])
        let model = SettingsProjectEditingModel(service: service)
        let member = Self.member("mac")
        await model.load([member])
        service.change("mac") { $0.workspaceRoot = "/work/elsewhere" }
        let moved = await model.changeProjectFolder("/work/goat", member: member)
        XCTAssertTrue(moved)
        XCTAssertEqual(model.record(for: member)?.workspaceRoot, "/work/goat")
        XCTAssertEqual(service.patches.count, 1)
        let again = await model.changeProjectFolder("/work/goat/", member: member)
        XCTAssertTrue(again)
        XCTAssertEqual(service.patches.count, 1, "The folder it already has is not saved again")
    }

    func testAnEditChangesOnlyWhatThePersonChanged() async throws {
        let service = ProjectService(["mac": try Self.record()])
        let model = SettingsProjectEditingModel(service: service)
        let member = Self.member("mac")
        await model.load([member])
        let opened = SettingsProjectScriptDraft(script: try XCTUnwrap(model.record(for: member)?.scripts.last))
        service.change("mac") { $0.scripts[1].command = "pnpm test --all" }
        var draft = opened
        draft.name = "Check all"
        let saved = await model.saveScript(draft, editingID: "check", original: opened, member: member)
        XCTAssertTrue(saved)
        XCTAssertEqual(model.record(for: member)?.scripts.last?.name, "Check all")
        XCTAssertEqual(model.record(for: member)?.scripts.last?.command, "pnpm test --all", "Changed on the computer while the form was open")
    }

    func testANewActionTakesNoIDOfAnotherProject() async throws {
        let service = ProjectService(["mac": try Self.record()])
        service.others = [try Self.record(["id": "proj-2", "scripts": [["id": "lint", "name": "Lint", "command": "x"]]])]
        let model = SettingsProjectEditingModel(service: service)
        let member = Self.member("mac")
        await model.load([member])
        var draft = SettingsProjectScriptDraft()
        draft.name = "Lint"
        draft.command = "pnpm lint"
        _ = await model.saveScript(draft, editingID: nil, member: member)
        XCTAssertEqual(model.record(for: member)?.scripts.last?.id, "lint-2", "A shortcut names an action by its ID alone")
        draft.name = "Docs"
        service.change("mac") { $0.memberRoots = SettingsProjectRecord.parse(Self.project(["memberRoots": [
            ["id": "docs", "path": "/work/docs", "label": "docs", "primary": false, "scripts": [["id": "docs", "name": "Docs", "command": "x"]]],
        ]]))!.memberRoots }
        _ = await model.saveScript(draft, editingID: nil, member: member)
        XCTAssertEqual(model.record(for: member)?.scripts.last?.id, "docs-2", "A folder's own action with the same ID would run in its place")
    }

    func testAnIconForACheckoutThatCouldNotBeReadIsSavedOrSaysWhy() async throws {
        let service = ProjectService(["mac": try Self.record(), "mini": try Self.record()])
        let model = SettingsProjectEditingModel(service: service)
        let members = [Self.member("mac"), Self.member("mini")]
        await model.load([members[0]])
        let saved = await model.saveIcon(.emoji("🐐"), members: members)
        XCTAssertTrue(saved)
        XCTAssertEqual(model.record(for: members[1])?.icon, .emoji("🐐"))
        let gone = Self.member("gone")
        let refused = await model.saveIcon(.emoji("🐐"), members: [gone])
        XCTAssertFalse(refused)
        XCTAssertNotNil(model.errors[gone.id])
    }

    func testTheIconGoesToEveryShownCheckout() async throws {
        let service = ProjectService(["mac": try Self.record(), "mini": try Self.record()])
        let model = SettingsProjectEditingModel(service: service)
        let members = [Self.member("mac"), Self.member("mini")]
        await model.load(members)
        let saved = await model.saveIcon(.emoji("🐐"), members: members)
        XCTAssertTrue(saved)
        XCTAssertEqual(service.patches.map(\.environmentID).sorted(), ["mac", "mini"])
        XCTAssertEqual(members.map { model.record(for: $0)?.icon }, [.emoji("🐐"), .emoji("🐐")])
    }

    // MARK: Projects: the live client

    private func liveClient(_ envID: String, scopes: [String] = ["orchestration:read", "orchestration:operate", "settings:write"]) async -> (LiveGoatCoreClient, FakeNativeClientBridge) {
        let (client, bridge) = await Build23SchedMemSettingsTests.makeLiveClient(envID: envID, scopes: scopes)
        await Build23SchedMemSettingsTests.emit(bridge, client, envID, ["type": "host_status", "mobileRoutineCrud": true])
        return (client, bridge)
    }

    /// Answers the one-shot read once it was sent.
    private func answerProjectsRead(_ client: LiveGoatCoreClient, _ bridge: FakeNativeClientBridge, _ envID: String, _ projects: [[String: Any]]) async -> String? {
        for _ in 0..<2000 {
            let asked = bridge.rawFramesSent.compactMap { LiveGoatCoreClientProjections.parseJSONObject($0.text) }
                .last { $0["type"] as? String == "subscribe_projects" }
            if let subID = asked?["subId"] as? String {
                await Build23SchedMemSettingsTests.emit(bridge, client, envID, ["type": "projects", "subId": "another", "projects": [["id": "wrong", "workspaceRoot": "/x"]]])
                await Build23SchedMemSettingsTests.emit(bridge, client, envID, ["type": "projects", "subId": subID, "projects": projects])
                return subID
            }
            await Task.yield()
        }
        return nil
    }

    func testProjectDetailsAreReadWithoutWritingToTheProject() async throws {
        let envID = "env-b26-projects"
        let (client, bridge) = await liveClient(envID)
        let service = LiveSettingsProjectEditing(client: client)
        let read = Task { try await service.loadRecords(environmentID: envID) }
        let subID = await answerProjectsRead(client, bridge, envID, [Self.project()])
        let records = try await read.value
        XCTAssertEqual(records.map(\.projectID), ["proj-1"])
        XCTAssertEqual(records.first?.scripts.first?.icon, "configure")
        XCTAssertFalse(bridge.recordedRPCs.contains { $0.method == "update_project" })
        let ended = bridge.rawFramesSent.compactMap { LiveGoatCoreClientProjections.parseJSONObject($0.text) }
            .contains { $0["type"] as? String == "unsubscribe" && $0["subId"] as? String == subID }
        XCTAssertTrue(ended, "The read must not stay subscribed")
    }

    func testASavedProjectEditIsTheComputersAnswerAndReachesTheOverview() async throws {
        let envID = "env-b26-project-save"
        let (client, bridge) = await liveClient(envID)
        await Build23SchedMemSettingsTests.emit(bridge, client, envID, ["type": "projects", "projects": [Self.project()]])
        let saved = Self.project(["autoPull": false, "workspaceRoot": "/work/moved", "scripts": [Self.setupScript]])
        let savedJSON = LiveGoatCoreClientProjections.encodeJSON(["project": saved])
        bridge.rpcResponder = { method, _ in
            method == "update_project" ? (true, savedJSON, nil) : (true, "{}", nil)
        }
        let record = try await LiveSettingsProjectEditing(client: client).save(environmentID: envID, projectID: "proj-1", patch: .autoPull(false))
        XCTAssertFalse(record.autoPull)
        let sent = try XCTUnwrap(bridge.recordedRPCs.last { $0.method == "update_project" })
        XCTAssertEqual(json(LiveGoatCoreClientProjections.parseJSONObject(sent.paramsJSON)), json(["projectId": "proj-1", "autoPull": false]))
        let member = try await client.loadProjectOverviewSnapshot().groups.first?.members.first
        XCTAssertEqual(member?.workspaceRoot, "/work/moved")
        XCTAssertEqual(member?.storedScripts.map(\.id), ["setup"])
    }

    func testAProjectsOwnActionsShowEvenWithRepositoryActionsOff() async throws {
        let envID = "env-b26-project-actions"
        let (client, bridge) = await liveClient(envID)
        await Build23SchedMemSettingsTests.emit(bridge, client, envID, ["type": "projects", "projects": [Self.project(["repositoryActionsEnabled": false])]])
        let member = try await client.loadProjectOverviewSnapshot().groups.first?.members.first
        guard case .override(let scripts)? = member?.scriptOverride else { return XCTFail("Expected the project's own actions") }
        XCTAssertEqual(scripts.map(\.id), ["setup", "check"], "The switch covers goat.json, never the project's own list")
    }

    // MARK: Memory

    private static func memoryFile(_ path: String) -> SettingsMemoryV2FileItem {
        SettingsMemoryV2FileItem(path: path, title: path, group: .core, bytes: 1, updatedAt: "2026-12-22T00:00:00Z", synced: true, kind: "l1")
    }

    static func memorySnapshot(_ files: [SettingsMemoryV2FileItem]) -> SettingsMemoryV2Snapshot {
        SettingsMemoryV2Snapshot(
            deviceID: "device-1", deviceLabel: "Mac", memoryEnabled: true, hasGitDir: false, syncedDeviceCount: 1, totalDeviceCount: 1,
            episodicRetention: "90d", dreamEnabled: true, dreamRequireL1Approval: true, dreamLeaderDevice: "Mac", isDreamLeader: true,
            dreamLastRunAt: nil, dreamPendingSessions: 0, dreamStage: nil,
            semantic: .init(enabled: false, state: .disabled, modelLabel: "", downloadPercent: nil, indexedSections: 0, ramBytes: 0, error: nil),
            sync: .init(enabled: false, pendingRemovals: 0, peers: []),
            storage: .init(filesBytes: 128, historyBytes: 0, searchIndexBytes: 0, syncQueueBytes: 0, quotaBytes: 4096),
            externalSources: .ready([]), files: files, historyRuns: [], bots: [], botConfigurationAvailable: false, effectivePromptSlots: []
        )
    }

    func testANewMemoryPageGetsAPathTheHostAccepts() {
        XCTAssertEqual(SettingsMemoryNewPage.path(folder: .projects, name: " Goat  Mobile "), "projects/goat-mobile.md")
        XCTAssertEqual(SettingsMemoryNewPage.path(folder: .people, name: "김준"), "people/김준.md")
        XCTAssertEqual(SettingsMemoryNewPage.path(folder: .concepts, name: "Notes.md"), "concepts/notes.md")
        XCTAssertEqual(SettingsMemoryNewPage.path(folder: .bots, name: "ops"), "bots/ops/MEMORY.md")
        XCTAssertEqual(SettingsMemoryNewPage.path(folder: .work, name: "a/../b"), "work/a-b.md")
        for name in ["", "   ", "..", "///", "CON", String(repeating: "a", count: 200)] {
            XCTAssertNil(SettingsMemoryNewPage.path(folder: .sites, name: name), name)
        }
        let text = SettingsMemoryNewPage.template(path: "projects/goat.md", title: "Goat", now: Date(timeIntervalSince1970: 1_798_000_000))
        XCTAssertTrue(text.hasPrefix("---\nkind: project\ntitle: Goat\nupdated: 2026-12-23T"), text)
        XCTAssertTrue(text.contains("\n# Goat\n\n## Current\n\n## History\n- [2026-12-23] Page created.\n"))
    }

    func testAnEmptyMemoryOffersUserFileAndCreatesItWithoutOverwriting() async throws {
        var saved: [(path: String, base: String)] = []
        var actions = SettingsMemoryV2Actions(onRemoveFile: { _ in "old" }, onUndoRemove: { _, _ in .restored })
        actions.onReadFileText = { _ in SettingsMemoryFileText(kind: "l1", content: "", revision: "r") }
        actions.onSaveFileText = { path, _, base, _ in saved.append((path, base)); return .saved }
        let model = SettingsMemoryV2ViewModel(environmentID: "mac", snapshot: Self.memorySnapshot([Self.memoryFile("USER.md")]), actions: actions)
        XCTAssertFalse(model.showsCreateUserFile, "The file is there")
        await model.confirmRemove(path: "USER.md")
        XCTAssertTrue(model.showsCreateUserFile)
        model.beginCreatingUserFile()
        let editor = try XCTUnwrap(model.fileEditor)
        await editor.load()
        XCTAssertEqual(editor.path, "USER.md")
        XCTAssertTrue(editor.draft.contains("## Current"))
        XCTAssertTrue(editor.canSave)
        await editor.save()
        XCTAssertTrue(editor.isFinished)
        XCTAssertEqual(saved.map(\.path), ["USER.md"])
        XCTAssertEqual(saved.map(\.base), [""], "An empty base revision never overwrites a file someone else made")
        XCTAssertEqual(model.visibleFiles.map(\.path), ["USER.md"], "A file made again after a removal shows again")
        XCTAssertEqual(model.selectedPath, "USER.md")
        XCTAssertFalse(model.showsCreateUserFile)
    }

    func testAPageThatExistsIsOpenedAndReadOnlyMemoryOffersNothing() {
        var actions = SettingsMemoryV2Actions()
        actions.onReadFileText = { _ in SettingsMemoryFileText(kind: "page", content: "x", revision: "r") }
        actions.onSaveFileText = { _, _, _, _ in .saved }
        let model = SettingsMemoryV2ViewModel(environmentID: "mac", snapshot: Self.memorySnapshot([Self.memoryFile("projects/goat.md")]), actions: actions)
        XCTAssertTrue(model.canCreatePages)
        XCTAssertFalse(model.beginCreatingPage(folder: .projects, name: "goat"), "That page exists")
        XCTAssertNil(model.fileEditor)
        let cased = SettingsMemoryV2ViewModel(environmentID: "mac", snapshot: Self.memorySnapshot([Self.memoryFile("projects/GOAT.md")]), actions: actions)
        XCTAssertFalse(cased.beginCreatingPage(folder: .projects, name: "goat"), "A Mac does not tell the two names apart")
        XCTAssertTrue(model.beginCreatingPage(folder: .projects, name: "web"))
        XCTAssertEqual(model.fileEditor?.path, "projects/web.md")
        let readOnly = SettingsMemoryV2ViewModel(environmentID: "mac", snapshot: Self.memorySnapshot([]))
        XCTAssertFalse(readOnly.canCreatePages)
        XCTAssertFalse(readOnly.showsCreateUserFile)
        readOnly.beginCreatingUserFile()
        XCTAssertNil(readOnly.fileEditor)
    }

    // MARK: Routines

    private static let target = SettingsScheduledTasksTarget(id: "env-b26-routines", label: "Mac Studio")

    private func routines(_ rows: [[String: Any]], envID: String = "env-b26-routines") async throws -> (LiveGoatCoreClient, FakeNativeClientBridge, GoatScheduledTasksResult) {
        let (client, bridge) = await liveClient(envID)
        let rowsJSON = LiveGoatCoreClientProjections.encodeJSON(["scheduledTasks": rows])
        bridge.rpcResponder = { method, paramsJSON in
            let rows = LiveGoatCoreClientProjections.parseJSONObject(rowsJSON)?["scheduledTasks"] as? [[String: Any]] ?? []
            let params = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON) ?? [:]
            switch method {
            case "create_scheduled_task", "update_scheduled_task":
                var row = rows.first { $0["scheduledTaskId"] as? String == params["scheduledTaskId"] as? String } ?? Build23SchedMemSettingsTests.taskRow(["boundThreadId": NSNull()])
                for (key, value) in params where key != "reqId" && key != "clientRequestId" { row[key] = value }
                return (true, LiveGoatCoreClientProjections.encodeJSON(["scheduledTask": row]), nil)
            case "run_scheduled_task": return (true, #"{"scheduledTaskRun":{"scheduledTaskId":"x"}}"#, nil)
            default: return (true, rowsJSON, nil)
            }
        }
        return (client, bridge, try await client.loadScheduledTasks(environmentID: envID))
    }

    private func sentFields(_ bridge: FakeNativeClientBridge, _ method: String) throws -> [String: Any] {
        let sent = try XCTUnwrap(bridge.recordedRPCs.last { $0.method == method })
        return try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(sent.paramsJSON))
    }

    private func editor(_ client: LiveGoatCoreClient, _ result: GoatScheduledTasksResult, task: GoatScheduledTask? = nil) -> SettingsScheduledTaskEditorModel {
        SettingsScheduledTaskEditorModel(
            session: SettingsScheduledTaskEditorSession(
                environmentID: Self.target.id, environmentLabel: "Mac Studio", task: task,
                projects: [GoatScheduledTaskProject(id: "proj-1", title: "GOAT"), GoatScheduledTaskProject(id: "proj-2", title: "Web")],
                bots: result.bots, conversations: result.conversations
            ),
            createTask: { try await client.createScheduledTask(environmentID: $0, input: $1) },
            updateTask: { try await client.updateScheduledTask(environmentID: $0, input: $1) },
            rotateWebhookSecret: { try await client.rotateScheduledTaskWebhookSecret(environmentID: $0, taskID: $1) }
        )
    }

    func testTheLastRunOpensItsThreadOnTheComputerThatRanIt() async throws {
        let ran = Build23SchedMemSettingsTests.taskRow(["lastRun": ["firingId": "f", "threadId": "thr-run", "status": "completed", "dispatchStatus": "dispatched"]])
        let never = Build23SchedMemSettingsTests.taskRow(["scheduledTaskId": "sched-2", "lastRun": ["firingId": "f", "threadId": NSNull(), "status": "failed", "dispatchStatus": "failed"]])
        let (_, _, result) = try await routines([ran, never])
        XCTAssertEqual(result.tasks.map { $0.lastRun?.threadID }, ["thr-run", nil])
        let model = SettingsScheduledTasksModel(
            targets: [Self.target], hasAvailableTargets: true, load: { _ in result }, setEnabled: { _, _, _ in }, runNow: { _, _ in }
        )
        await model.refresh(Self.target)
        XCTAssertEqual(model.lastRunThread(target: Self.target, task: result.tasks[0]), GoatThreadRef(environmentId: Self.target.id, threadId: "thr-run"))
        XCTAssertNil(model.lastRunThread(target: Self.target, task: result.tasks[1]))
    }

    func testANewRoutineSendsWhereItsRunsGo() async throws {
        let (client, bridge, loaded) = try await routines([])
        var result = loaded
        result.conversations = [
            GoatScheduledTaskConversation(id: "thr-a", title: "Release", projectID: "proj-1"),
            GoatScheduledTaskConversation(id: "thr-b", title: "Web work", projectID: "proj-2"),
        ]
        for (mode, thread, fresh) in [(GoatScheduledTaskThreadMode.newThread, nil, nil), (.freshSession, nil, true), (.sameConversation, "thr-a", nil)] as [(GoatScheduledTaskThreadMode, String?, Bool?)] {
            let model = editor(client, result)
            model.draft.title = "Report"
            model.draft.prompt = "Write it"
            XCTAssertTrue(model.canSelect(mode))
            model.selectThreadMode(mode)
            XCTAssertEqual(model.draft.threadMode, mode)
            if mode == .sameConversation {
                XCTAssertEqual(model.projectConversations.map(\.id), ["thr-a"], "Only threads of the chosen project")
                await model.save {}
                XCTAssertNotNil(model.alertError, "A conversation has to be chosen first")
                model.alertError = nil
                model.draft.conversationID = "thr-a"
            }
            var saved = false
            await model.save { saved = true }
            XCTAssertTrue(saved, "\(mode): \(model.alertError?.message ?? "")")
            let fields = try sentFields(bridge, "create_scheduled_task")
            XCTAssertEqual(fields["boundThreadId"] as? String, thread, "\(mode)")
            XCTAssertEqual(fields["freshSession"] as? Bool, fresh, "\(mode)")
        }
    }

    func testAnExistingRoutineChangesOnlyWhatThePhoneMayChange() async throws {
        let bound = Build23SchedMemSettingsTests.taskRow()
        let unbound = Build23SchedMemSettingsTests.taskRow(["scheduledTaskId": "sched-2", "boundThreadId": NSNull(), "freshSession": true])
        let (client, bridge, result) = try await routines([bound, unbound])
        XCTAssertEqual(result.tasks.map(\.threadMode), [.sameConversation, .freshSession])

        let continues = editor(client, result, task: result.tasks[0])
        XCTAssertEqual(continues.draft.threadMode, .sameConversation)
        XCTAssertFalse(continues.canSelect(.newThread), "The host keeps unbinding on the computer")
        continues.selectThreadMode(.newThread)
        XCTAssertEqual(continues.draft.threadMode, .sameConversation)
        continues.selectThreadMode(.freshSession)
        XCTAssertTrue(continues.hasChanges)
        await continues.save {}
        XCTAssertNil(continues.alertError)
        XCTAssertEqual(json(try sentFields(bridge, "update_scheduled_task")), json(["scheduledTaskId": "sched-1", "freshSession": true]))

        let fresh = editor(client, result, task: result.tasks[1])
        XCTAssertFalse(fresh.canSelect(.sameConversation), "It has no thread yet, and binding one stays on the computer")
        XCTAssertTrue(fresh.availableNotificationPolicies.contains(.importantUpdates))
        fresh.selectThreadMode(.newThread)
        XCTAssertFalse(fresh.availableNotificationPolicies.contains(.importantUpdates))
        await fresh.save {}
        XCTAssertNil(fresh.alertError)
        let fields = try sentFields(bridge, "update_scheduled_task")
        XCTAssertEqual(fields["freshSession"] as? Bool, false)
        XCTAssertEqual(fields["notificationPolicy"] as? String, "all_runs", "Important updates need a thread that stays")
        XCTAssertNil(fields["boundThreadId"])
    }

    func testANewRoutineCanBeGivenToABotOfThatComputer() async throws {
        let envID = Self.target.id
        let (client, bridge) = await liveClient(envID)
        for bot in [["botId": "goat", "name": "GOAT", "role": "main", "sessionThreadId": "thr-main"], ["botId": "ops", "name": "Ops", "sessionThreadId": "thr-ops"],
                    ["botId": "old", "name": "Old", "sessionThreadId": "thr-old", "archivedAt": "2026-12-01T00:00:00Z"]] {
            client.frames.botSettings.upsertBotProfileObject(environmentID: envID, botObject: bot)
        }
        bridge.rpcResponder = { method, _ in
            method == "create_scheduled_task"
                ? (true, LiveGoatCoreClientProjections.encodeJSON(["scheduledTask": Build23SchedMemSettingsTests.taskRow(["boundThreadId": "thr-ops"])]), nil)
                : (true, #"{"scheduledTasks":[]}"#, nil)
        }
        let result = try await client.loadScheduledTasks(environmentID: envID)
        XCTAssertEqual(result.bots, [GoatScheduledTaskBot(threadID: "thr-main", name: "GOAT"), GoatScheduledTaskBot(threadID: "thr-ops", name: "Ops")])
        let model = editor(client, result)
        model.draft.title = "Report"
        model.draft.prompt = "Write it"
        model.selectBot("thr-ops")
        XCTAssertEqual(model.draft.threadMode, .sameConversation, "A bot keeps its one chat")
        XCTAssertFalse(model.canSelect(.newThread))
        XCTAssertTrue(model.availableNotificationPolicies.contains(.importantUpdates))
        model.draft.notificationPolicy = "important_updates"
        await model.save {}
        XCTAssertNil(model.alertError)
        XCTAssertEqual(try sentFields(bridge, "create_scheduled_task")["boundThreadId"] as? String, "thr-ops")
        let other = editor(client, result)
        other.selectBot("thr-ops")
        other.draft.notificationPolicy = "important_updates"
        other.selectBot(nil)
        XCTAssertEqual(other.draft.threadMode, .newThread)
        XCTAssertEqual(other.draft.notificationPolicy, "all_runs")
        other.selectBot("thr-elsewhere")
        XCTAssertNil(other.draft.botThreadID, "Only a bot of this computer")
    }

    func testAnAppEventRoutineCanPauseButNotRunOrBeEdited() async throws {
        let event = Build23SchedMemSettingsTests.taskRow(["schedule": ["type": "app_event", "provider": "github", "connectionId": "c", "eventType": "pull_request"]])
        let hostOnly = Build23SchedMemSettingsTests.taskRow(["scheduledTaskId": "sched-mcp", "schedule": ["type": "mcp_event", "server": "s", "eventKind": "notification"]])
        let (client, _, result) = try await routines([event, hostOnly])
        XCTAssertEqual(result.tasks.map(\.id), ["sched-1"], "A trigger the phone does not know must not hide the other routines")
        let task = try XCTUnwrap(result.tasks.first)
        XCTAssertEqual(task.appEvent, GoatScheduledTaskAppEvent(provider: "github", eventType: "pull_request"))
        XCTAssertFalse(task.canStartNow, "The host refuses to run one by hand (service.rs load_manual_task)")
        var ran: [String] = [], toggled: [Bool] = [], deleted: [String] = [], opened: [SettingsRouteRequest] = []
        let store = SettingsScheduledTaskEditorStore()
        var crud = result
        crud.mobileRoutineCrud = true
        crud.canWrite = true
        let loaded = crud
        let model = SettingsScheduledTasksModel(
            targets: [Self.target], hasAvailableTargets: true, load: { _ in loaded },
            setEnabled: { _, _, on in toggled.append(on) }, runNow: { _, id in ran.append(id) }, deleteTask: { _, id in deleted.append(id) },
            editorStore: store, onOpen: { opened.append($0) }
        )
        await model.refresh(Self.target)
        XCTAssertTrue(model.isCrudMode(Self.target))
        await model.runNow(target: Self.target, task: task)
        await model.setEnabled(false, target: Self.target, task: task)
        model.startEditTask(target: Self.target, task: task)
        model.requestDelete(target: Self.target, task: task)
        await model.confirmDelete()
        XCTAssertTrue(ran.isEmpty)
        XCTAssertEqual(toggled, [false])
        XCTAssertTrue(opened.isEmpty)
        XCTAssertNil(store.session)
        XCTAssertTrue(deleted.isEmpty)
        let botRows = try await client.routineRows(Self.target.id)
        XCTAssertTrue(botRows.isEmpty, "Bot pages edit their rows, so event routines stay out of them")
    }

    // MARK: Add route

    private static let otherNodeID = "zz23cd45ef67gh23ij45kl67mn"
    private let penLink = "goat2://pair?pen=" + String(repeating: "B", count: 120)

    private func addRoute(_ target: String, invite: String, paired: [PenPairedMachine]) async -> (PairingViewModel, SpyPenPairingService) {
        let pen = SpyPenPairingService(final: .paired(machineNodeId: invite))
        pen.paired = paired
        let model = PairingViewModel(
            client: SpyPairingClient(machines: [.fixture(target)]), identity: .preview, route: AddEnvironmentRoute(routeFor: target),
            services: PairingServices(
                pen: pen, approvalScan: { _ in .notApprovalQR }, camera: SpyCameraAccess(), clipboard: SpyClipboard(),
                hubStore: SpyHubStore(), isNetworkOffline: { false }, inviteNodeID: { _ in invite }
            )
        )
        await model.load()
        return (model, pen)
    }

    func testAddRouteRefusesAnotherComputersCodeBeforeDialling() async {
        let studio = PenPairedMachine(nodeId: Self.nodeID, label: "Mac Studio", environmentId: "env-studio", relayCount: 1)
        let (model, pen) = await addRoute("env-studio", invite: Self.otherNodeID, paired: [studio])
        await model.handleScan(penLink)
        await model.activePenTask?.value
        XCTAssertEqual(pen.pairCalls, [], "Nothing may be dialled for another computer")
        XCTAssertEqual(model.penError, "This QR code is for a different machine. Scan the code shown on Mac Studio.")
        XCTAssertNil(model.penView)
        XCTAssertFalse(model.penPairingActive)
        model.startPenPairing(.resume(nodeId: Self.otherNodeID))
        await model.activePenTask?.value
        XCTAssertEqual(pen.resumeCalls, [], "An attempt left over from another computer is no way around it")
    }

    func testAddRouteTakesTheComputersOwnCode() async {
        let studio = PenPairedMachine(nodeId: Self.nodeID, label: "Mac Studio", environmentId: "env-studio", relayCount: 1)
        let (model, pen) = await addRoute("env-studio", invite: Self.nodeID, paired: [studio])
        await model.handleScan(penLink)
        await model.activePenTask?.value
        XCTAssertEqual(pen.pairCalls, [penLink])
        XCTAssertNil(model.penError)
    }

    func testAddRouteForAComputerItCannotCheckIsRefused() async {
        let (unknown, unknownPen) = await addRoute("env-gone", invite: Self.nodeID, paired: [])
        await unknown.handleScan(penLink)
        await unknown.activePenTask?.value
        XCTAssertEqual(unknownPen.pairCalls, [])
        XCTAssertNotNil(unknown.penError)
        // A computer seen only through the hub is listed under its node ID.
        let (peer, peerPen) = await addRoute(Self.nodeID, invite: Self.nodeID, paired: [])
        await peer.handleScan(penLink)
        await peer.activePenTask?.value
        XCTAssertEqual(peerPen.pairCalls, [penLink])
    }

    func testTheInviteNamesItsComputer() throws {
        let relay = Array("https://158-180-76-7.sslip.io".utf8), expiry: UInt32 = 1_900_000_000
        var bytes: [UInt8] = [2] + [UInt8](repeating: 0x11, count: 16) + [UInt8](repeating: 0x22, count: 32) + [UInt8](repeating: 0x33, count: 32)
        bytes += [24, 16, 8, 0].map { UInt8((expiry >> $0) & 0xFF) } + [1, UInt8(relay.count)] + relay + [1, 4, 100, 64, 1, 9, 0xB7, 0xAD]
        let link = "goat2://pair?pen=" + PairingLinkParser.encodeBase64URL(Data(bytes))
        XCTAssertEqual(try PairingRouteCheck.nodeID(in: link), try PairingLinkParser.decodePenQrBytes(Data(bytes)).nodeID)
        XCTAssertThrowsError(try PairingRouteCheck.nodeID(in: penLink)) { XCTAssertTrue($0 is PairingFailureReason, "\($0)") }
    }

    // MARK: Machine page

    private struct Version: SettingsMachineVersionReading {
        let value: String?
        func goatVersion(environmentID: String) async throws -> String? { value }
    }

    private final class Machines: SettingsMachinesClienting {
        let record: SettingsMachineRecord
        init(_ record: SettingsMachineRecord) { self.record = record }
        func loadMachines() async throws -> [SettingsMachineRecord] { [record] }
        func removeMachine(id: String) async throws {}
        func reconnectMachine(id: String) async throws -> SettingsMachineRecord { record }
    }

    func testTheMachinePageShowsTheVersionAndOpensWorktreesOfAPairedComputer() async throws {
        let (client, _) = await liveClient("env-b26-machine")
        for (status, paired) in [(MachineConnectionStatus.online, true), (.online, false), (.offline, true)] {
            var record = SettingsMachineRecord(id: "env-b26-machine", label: "Mac Studio", status: status)
            if paired { record.directConnection = SettingsDirectConnectionInfo(symbol: "wifi", title: "", detail: "", activePathLabel: "") }
            let model = SettingsMachineDetailViewModel(
                environmentID: record.id, client: Machines(record), providerClient: client, versionService: Version(value: "2.0.1-nightly.7")
            )
            await model.load()
            let shown = status == .online && paired
            XCTAssertEqual(model.showsGoatVersion, shown)
            XCTAssertEqual(model.goatVersion, shown ? "2.0.1-nightly.7" : nil)
            XCTAssertEqual(model.showsWorktrees, shown)
            XCTAssertEqual(model.makeWorktreeInventory()?.environmentID, shown ? "env-b26-machine" : nil)
        }
    }

    func testTheVersionIsTheOneOfTheComputerItself() async throws {
        let envID = "env-b26-version"
        let (client, bridge) = await liveClient(envID)
        bridge.rpcResponder = { method, _ in
            guard method == "fleet_update_check" else { return (true, "{}", nil) }
            return (true, LiveGoatCoreClientProjections.encodeJSON(["fleetUpdateCheck": ["appAndServers": [
                ["id": "a", "host": "peer", "isLocal": false, "currentVersion": "1.0.0"], ["id": "b", "host": "local", "isLocal": true, "currentVersion": " 2.0.1 "],
            ]]]), nil)
        }
        let version = try await LiveSettingsMachineVersion(client: client).goatVersion(environmentID: envID)
        XCTAssertEqual(version, "2.0.1")
        let params = try sentFields(bridge, "fleet_update_check")
        XCTAssertEqual(params["hosts"] as? [String], ["local"], "A phone may only ask the computer about itself")
        XCTAssertNotEqual(params["force"] as? Bool, true, "Opening a page must not force an update check")
    }

    // MARK: Text

    func testEveryNewLineOfThisLaneIsTranslatedIntoNineLanguages() throws {
        let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        let catalog = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(contentsOf: root.appendingPathComponent("Resources/Localizable.xcstrings"))) as? [String: Any])
        let strings = try XCTUnwrap(catalog["strings"] as? [String: [String: Any]])
        let files = [
            "Settings/ProjectOverview/SettingsProjectEditL10n.swift", "Settings/Memory/SettingsMemoryNewPageL10n.swift",
            "Settings/ScheduledTasks/SettingsScheduledTaskL10n.swift", "Settings/Machines/SettingsMachineVersion.swift", "Pairing/PairingRouteCheck.swift",
        ]
        let call = try NSRegularExpression(pattern: #"en: "((?:[^"\\]|\\.)*)""#)
        let value = try NSRegularExpression(pattern: #"\\\([^)]*\)"#)
        var checked = 0
        for file in files {
            let source = try String(contentsOf: root.appendingPathComponent("Sources/Features/" + file), encoding: .utf8)
            for match in call.matches(in: source, range: NSRange(source.startIndex..., in: source)) {
                var english = String(source[Range(match.range(at: 1), in: source)!])
                var index = 1
                while let found = value.firstMatch(in: english, range: NSRange(english.startIndex..., in: english)) {
                    english.replaceSubrange(Range(found.range, in: english)!, with: "%\(index)$@")
                    index += 1
                }
                let entry = strings["source:" + english]?["localizations"] as? [String: Any]
                XCTAssertEqual(Set((entry ?? [:]).keys), ["de", "en", "es", "fr", "ja", "ko", "pt-BR", "ru", "zh"], "\(file): \(english)")
                checked += 1
            }
        }
        XCTAssertGreaterThan(checked, 40)
    }
}
