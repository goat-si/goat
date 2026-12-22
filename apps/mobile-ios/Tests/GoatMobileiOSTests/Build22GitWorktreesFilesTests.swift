import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Build 22 lane B22-D: worktree inventory and removal, Git init, hunk actions, live Files refresh,
/// the hidden Delete Branch action, and thread diff context expansion.
final class Build22GitWorktreesFilesTests: XCTestCase {
    // MARK: - Fixtures

    static func makeClient() async throws -> (client: LiveGoatCoreClient, bridge: FakeNativeClientBridge, socketID: String) {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: "env-1",
                nodeID: "node-1",
                displayName: "Studio",
                remoteNoisePubB64: Data(repeating: 0x42, count: 32).base64EncodedString(),
                relays: [],
                direct: [],
                hostAddress: "",
                routeKindRaw: "tailscale_direct"
            ),
        ])
        let client = LiveGoatCoreClient(bridge: bridge, identity: .preview, machineStore: store, enableNetworkMonitor: false)
        _ = try await client.loadWorkspaceSnapshot()
        let socketID = try XCTUnwrap(bridge.openedSockets.last?.socketID)
        emitHello(bridge, socketID: socketID)
        return (client, bridge, socketID)
    }

    static func emitHello(_ bridge: FakeNativeClientBridge, socketID: String) {
        bridge.emitInboundFrame(
            environmentID: "env-1",
            socketID: socketID,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "phone_hello",
                "environmentId": "env-1",
                "nodeId": "node-1",
                "label": "Studio",
                "platform": "darwin",
                "scopes": [
                    "orchestration:read", "orchestration:operate", "source-control:write",
                    "filesystem:read", "filesystem:write",
                ],
            ])
        )
    }

    static func frames(_ bridge: FakeNativeClientBridge, type: String) -> [[String: Any]] {
        bridge.rawFramesSent
            .compactMap { LiveGoatCoreClientProjections.parseJSONObject($0.text) }
            .filter { $0["type"] as? String == type }
    }

    static func params(_ bridge: FakeNativeClientBridge, method: String) throws -> [String: Any] {
        let call = try XCTUnwrap(bridge.recordedRPCs.last { $0.method == method }, "expected \(method)")
        return try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(call.paramsJSON))
    }

    static func source(_ relativePath: String) throws -> String {
        let root = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        return try String(contentsOf: root.appendingPathComponent("Sources/\(relativePath)"), encoding: .utf8)
    }

    static let thread = GoatThreadRef(environmentId: "env-1", threadId: "thr-1")

    @MainActor
    static func makeReviewModel(client: any GoatCoreClientProtocol) -> ThreadReviewViewModel {
        ThreadReviewViewModel(
            thread: thread,
            client: client,
            preferences: SettingsPreferences(storage: MemoryPreferenceStorage()),
            reviewSelection: ThreadReviewSelection(),
            selectionStore: ThreadReviewSelectionStore(),
            commentStore: ThreadReviewCommentSelectionStore(),
            feedbackStore: ThreadGitActionFeedbackStore()
        )
    }

    static func listing(_ names: [String]) -> String {
        LiveGoatCoreClientProjections.encodeJSON([
            "workspaceListing": ["entries": names.map { ["path": $0, "name": $0, "kind": "file"] }],
        ])
    }

    // MARK: - I-11 Files follow workspace_changed

    @MainActor
    func testFilesBrowserReloadsWhenTheHostReportsAWorkspaceChange() async throws {
        let (client, bridge, socketID) = try await Self.makeClient()
        bridge.rpcResponder = { method, _ in
            method == "workspace_list_entries" ? (true, Self.listing(["a.txt"]), nil) : (true, "{}", nil)
        }
        let model = FilesBrowserViewModel(
            context: GoatFilesContext(environmentId: "env-1", threadId: "env-1::thr-1", cwd: "/work/repo"),
            client: client
        )
        await model.load()
        XCTAssertEqual(model.snapshot?.visibleEntries.map(\.path), ["a.txt"])

        guard await waitUntilPolled("subscribe_workspace", timeout: .seconds(3), {
            !Self.frames(bridge, type: "subscribe_workspace").isEmpty
        }) else { return }
        let subscribe = try XCTUnwrap(Self.frames(bridge, type: "subscribe_workspace").last)
        XCTAssertEqual(subscribe["cwd"] as? String, "/work/repo")
        XCTAssertEqual(subscribe["directories"] as? [String], [""])
        XCTAssertEqual(subscribe["threadId"] as? String, "thr-1")
        let subID = try XCTUnwrap(subscribe["subId"] as? String)

        bridge.rpcResponder = { method, _ in
            method == "workspace_list_entries" ? (true, Self.listing(["a.txt", "b.txt"]), nil) : (true, "{}", nil)
        }
        bridge.emitInboundFrame(
            environmentID: "env-1",
            socketID: socketID,
            rawJSON: #"{"type":"workspace_changed","subId":"\#(subID)","directories":[""],"overflow":false}"#
        )
        await waitUntilPolled("the new file to appear", timeout: .seconds(3)) {
            model.snapshot?.visibleEntries.map(\.path) == ["a.txt", "b.txt"]
        }
    }

    // MARK: - I-6 Staged changes are reviewable

    @MainActor
    func testThreadReviewOffersTheStagedDiffAsItsOwnSection() async throws {
        let (client, bridge, _) = try await Self.makeClient()
        bridge.rpcResponder = { method, params in
            switch method {
            case "vcs_diff":
                let file = #"{"path":"a.txt","additions":1,"deletions":1,"changeType":"change"}"#
                let to = params.contains("\"staged\"") ? "INDEX" : "WORKTREE"
                return (true, #"{"diff":{"from":"HEAD","to":"\#(to)","files":[\#(file)]}}"#, nil)
            case "vcs_patch":
                let patch = "diff --git a/a.txt b/a.txt\n--- a/a.txt\n+++ b/a.txt\n@@ -1 +1 @@\n-old\n+new\n"
                return (true, LiveGoatCoreClientProjections.encodeJSON(["patch": ["patch": patch, "truncated": false]]), nil)
            default:
                return (true, "{}", nil)
            }
        }
        let model = Self.makeReviewModel(client: client)
        await model.load()
        XCTAssertEqual(model.sections.map(\.kind), [.workingTree, .staged])
        XCTAssertEqual(model.sections.last?.headRef, "INDEX")
        XCTAssertEqual(model.selectedSection?.kind, .workingTree, "Uncommitted stays the default section")
    }

    // MARK: - I-12 Delete Branch is refused for phones, so it is not offered

    func testBranchesSheetDoesNotOfferDeleteBranch() throws {
        let sheet = try Self.source("Features/Git/GitBranchesSheetView.swift")
        XCTAssertFalse(sheet.contains("deleteBranch"), "git_delete_branch is LocalUiOnly in phone_policy.rs")
        XCTAssertFalse(sheet.contains("systemImage: \"trash\""))
        XCTAssertFalse(sheet.contains("Image(systemName: \"trash\")"))
    }

    // MARK: - Mounts

    func testNewSurfacesAreMountedInLiveScreens() throws {
        let destinations = try Self.source("App/Navigation/GoatAppDestinations.swift")
        XCTAssertTrue(destinations.contains("WorktreeInventoryViewModel("), "gitOverview must build the worktree model")
        let overview = try Self.source("Features/Git/GitOverviewSheetView.swift")
        XCTAssertTrue(overview.contains("WorktreeInventorySheetView("))
        XCTAssertTrue(overview.contains("GitInitBanner("))
        let diff = try Self.source("Features/DevTools/Diff/ThreadReviewDiffContent.swift")
        XCTAssertTrue(diff.contains("ReviewHunkActionsMenu("))
        XCTAssertTrue(diff.contains("ReviewContextGapRow("))
    }

    // MARK: - More fixtures

    /// Tells the phone which folder a thread works in.
    static func emitCard(
        _ bridge: FakeNativeClientBridge, client: LiveGoatCoreClient, socketID: String, threadID: String, root: String
    ) async {
        bridge.emitInboundFrame(
            environmentID: "env-1",
            socketID: socketID,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "card_changed",
                "card": [
                    "id": threadID, "title": "Work", "projectId": "proj-1", "appliedSeq": 3,
                    "updatedAt": "2026-12-21T15:00:00Z", "workspace": ["root": root],
                ],
            ])
        )
        await waitUntilPolled("the thread card") {
            client.frames.threadCardMetadata(environmentID: "env-1", rawThreadID: threadID)?.workspaceRoot == root
        }
    }

    static func gated(_ client: LiveGoatCoreClient) async -> CutoverGatedGoatCoreClient {
        let pdGate = ProtectedDataGate(provider: FakeProtectedDataProvider(available: true))
        let gate = BootstrapCutoverGate(
            migrator: LegacyExpoSecureStoreMigrator(
                reader: LegacyExpoSecureStoreReader(backend: InMemoryKeychainBackend(), protectedDataGate: pdGate),
                protectedDataGate: pdGate,
                localCatalogMetadataProvider: SQLiteHotShellCatalogMetadataProvider(databasePath: "/nonexistent/b22d.db")
            )
        )
        _ = await gate.awaitMigration(waitForUnlock: false)
        return CutoverGatedGoatCoreClient(underlying: client, cutoverGate: gate)
    }

    static func worktree(
        _ path: String, main: Bool = false, busy: Bool = false, missing: Bool = false, dirty: UInt64? = 0, linked: Bool = true
    ) -> WorktreeInventoryItem {
        WorktreeInventoryItem(
            path: path, repository: "/work/repo", branch: "feat/a", isMain: main, isMissing: missing, isManaged: true,
            threads: linked
                ? [WorktreeInventoryThreadRef(threadID: "thr-1", title: "Work", status: "idle", archived: false, busy: busy)] : [],
            dirtyCount: dirty, aheadCount: 0, projectID: nil, sizeBytes: nil, lastUsedAt: nil, cleanup: nil, buildArtifacts: nil
        )
    }

    // MARK: - I-4 Removing a worktree

    func testRemoveWorktreeSendsOneTargetAndKeepsTheHostsReason() async throws {
        let (client, bridge, _) = try await Self.makeClient()
        let gated = await Self.gated(client)
        bridge.rpcResponder = { _, _ in
            (true, #"{"worktreeRemoval":{"removed":true,"branch":"feat/a","branchDeleted":false,"notes":[],"recoverablePath":null}}"#, nil)
        }
        let outcome = try await gated.removeWorktree(environmentID: "env-1", target: .path("/work/wt-a"), force: false)
        XCTAssertTrue(outcome.removed)
        var sent = try Self.params(bridge, method: "remove_worktree")
        XCTAssertEqual(sent["path"] as? String, "/work/wt-a")
        XCTAssertEqual(Set(sent.keys), ["path"], "no thread, machine, force or branch deletion")

        _ = try await gated.removeWorktree(environmentID: "env-1", target: .thread("env-1::thr-1"), force: true)
        sent = try Self.params(bridge, method: "remove_worktree")
        XCTAssertEqual(sent["threadId"] as? String, "thr-1")
        XCTAssertEqual(sent["force"] as? Bool, true)
        XCTAssertNil(sent["path"])

        bridge.rpcStructuredResponder = { _, _ in (false, nil, "unsaved_work", "2 uncommitted files") }
        do {
            _ = try await gated.removeWorktree(environmentID: "env-1", target: .path("/work/wt-a"), force: false)
            XCTFail("the refusal must reach the caller")
        } catch let refusal as WorktreeRemovalRefusal {
            XCTAssertEqual(refusal, WorktreeRemovalRefusal(reason: .unsavedWork, message: "2 uncommitted files"))
        }

        let before = bridge.recordedRPCs.count
        do {
            _ = try await gated.removeWorktree(environmentID: nil, target: .path("/work/wt-a"), force: false)
            XCTFail("a path without its machine must not go to the active one")
        } catch {}
        XCTAssertEqual(bridge.recordedRPCs.count, before)
    }

    @MainActor
    func testRelayedThreadNeverListsOrRemovesByPathOnTheHub() async throws {
        let (client, bridge, _) = try await Self.makeClient()
        bridge.rpcResponder = { method, _ in
            method == "get_thread_workspace_status"
                ? (true, #"{"threadWorkspaceStatus":{"threadId":"thr-9","state":"present","worktreePath":"/peer/wt","branch":"x"}}"#, nil)
                : (true, "{}", nil)
        }
        let model = WorktreeInventoryViewModel(
            client: client, environmentID: "env-1", threadID: "env-1::goat2-remote:peer-9:thr-9", removalClient: client
        )
        await model.load()
        XCTAssertEqual(model.loadState, .loaded)
        XCTAssertNotNil(model.relayedMachineName)
        XCTAssertFalse(bridge.recordedRPCs.contains { $0.method == "list_worktrees" }, "the hub would list its own worktrees")
        XCTAssertFalse(model.canRemove(Self.worktree("/peer/wt")))
        XCTAssertTrue(model.canRemoveThreadWorkspace)

        model.requestThreadWorkspaceRemoval()
        let pending = try XCTUnwrap(model.pendingRemoval)
        XCTAssertEqual(pending.target, .thread("env-1::goat2-remote:peer-9:thr-9"))
        await model.confirmRemoval(pending)
        let sent = try Self.params(bridge, method: "remove_worktree")
        XCTAssertNil(sent["path"])
        XCTAssertEqual(sent["threadId"] as? String, "thr-9")
        XCTAssertEqual((sent["machine"] as? [String: Any])?["nodeId"] as? String, "peer-9")
    }

    @MainActor
    func testUnsavedWorkIsForcedOnlyAfterASecondConfirmation() async throws {
        let client = FakeWorktreeClient(rows: [Self.worktree("/work/wt-a", dirty: 2)])
        client.refusal = WorktreeRemovalRefusal(reason: .unsavedWork, message: "unsaved")
        let model = WorktreeInventoryViewModel(client: client, environmentID: "env-7", threadID: nil, removalClient: client)
        await model.load()
        let row = try XCTUnwrap(model.filteredWorktrees.first)

        model.requestRemoval(row)
        XCTAssertTrue(client.removals.isEmpty, "asking is not removing")
        model.cancelRemoval()
        XCTAssertNil(model.pendingRemoval)

        model.requestRemoval(row)
        await model.confirmRemoval(try XCTUnwrap(model.pendingRemoval))
        XCTAssertEqual(client.removals.map(\.force), [false])
        let second = try XCTUnwrap(model.pendingRemoval)
        XCTAssertTrue(second.force)
        XCTAssertTrue(WorktreeInventoryL10n.confirmMessage(second, locale: Locale(identifier: "en_US")).contains("2 uncommitted changes"))
        XCTAssertTrue(WorktreeInventoryL10n.confirmMessage(second, locale: Locale(identifier: "ko_KR")).contains("2개"))

        client.refusal = nil
        client.rows = []
        await model.confirmRemoval(second)
        XCTAssertEqual(client.removals.map(\.force), [false, true])
        XCTAssertEqual(client.removals.map(\.environmentID), ["env-7", "env-7"])
        XCTAssertNil(model.pendingRemoval)
        XCTAssertTrue(model.filteredWorktrees.isEmpty, "the list is read again")
    }

    @MainActor
    func testRemovalIsNotOfferedForMainOrBusyCheckoutsAndNamesRefusals() async throws {
        let client = FakeWorktreeClient(rows: [
            Self.worktree("/work/repo", main: true), Self.worktree("/work/busy", busy: true), Self.worktree("/work/ok"),
        ])
        let model = WorktreeInventoryViewModel(client: client, environmentID: "env-7", threadID: nil, removalClient: client)
        await model.load()
        XCTAssertEqual(model.filteredWorktrees.filter(model.canRemove).map(\.path), ["/work/ok"])

        client.refusal = WorktreeRemovalRefusal(reason: .inUse, message: "host text")
        model.requestRemoval(model.filteredWorktrees[2])
        await model.confirmRemoval(try XCTUnwrap(model.pendingRemoval))
        XCTAssertEqual(model.removalErrors["/work/ok"], WorktreeInventoryL10n.refusal(.inUse))
        XCTAssertNil(model.pendingRemoval, "only unsaved work can be forced")

        client.refusal = WorktreeRemovalRefusal(reason: .unavailable, message: "old host")
        model.requestRemoval(model.filteredWorktrees[2])
        await model.confirmRemoval(try XCTUnwrap(model.pendingRemoval))
        XCTAssertTrue(model.isRemovalUnavailable)
        XCTAssertFalse(model.canRemove(model.filteredWorktrees[2]))

        let unlinked = WorktreePendingRemoval(
            target: .path("/w"), environmentID: "env-7", path: "/w", item: Self.worktree("/w", linked: false)
        )
        XCTAssertTrue(WorktreeInventoryL10n.confirmMessage(unlinked, locale: Locale(identifier: "en_US")).contains("cannot be restored"))
    }

    // MARK: - I-5 Git init

    @MainActor
    func testGitInitRunsInTheThreadsFolderAndRefusesAnUnknownOne() async throws {
        let (client, bridge, socketID) = try await Self.makeClient()
        let gated = await Self.gated(client)
        bridge.rpcResponder = { _, _ in (true, #"{"gitInit":{"cwd":"/work/new"}}"#, nil) }
        let model = GitInitViewModel(thread: Self.thread, client: gated)
        let unknown = await model.run()
        XCTAssertFalse(unknown)
        XCTAssertNotNil(model.errorMessage)
        XCTAssertFalse(bridge.recordedRPCs.contains { $0.method == "git_init" })

        await Self.emitCard(bridge, client: client, socketID: socketID, threadID: "thr-1", root: "/work/new")
        let done = await model.run()
        XCTAssertTrue(done)
        XCTAssertNil(model.errorMessage)
        let sent = try Self.params(bridge, method: "git_init")
        XCTAssertEqual(sent["cwd"] as? String, "/work/new")
        XCTAssertEqual(sent["threadId"] as? String, "thr-1")
    }

    // MARK: - I-6 Hunk patches

    private static func rawFile(_ diff: String) throws -> ThreadReviewRawFile {
        try XCTUnwrap(ThreadReviewPatchIndex(diff: diff).files.first)
    }

    func testHunkPatchKeepsCarriageReturnsAndTheMissingNewlineMarker() throws {
        let body = " keep\r\n-old\r\n\\ No newline at end of file\n+new\r\n\\ No newline at end of file"
        let file = try Self.rawFile("diff --git a/a b.txt b/a b.txt\nindex 1..2 100644\n--- a/a b.txt\t\n+++ b/a b.txt\t\n@@ -4,2 +9,2 @@ fn x()\n\(body)\n")
        let hunk = try XCTUnwrap(file.hunks.first)
        XCTAssertEqual(
            ThreadReviewHunkPatch.make(file: file, hunk: hunk, action: .revert),
            "diff --git a/a b.txt b/a b.txt\n--- a/a b.txt\t\n+++ b/a b.txt\t\n@@ -9,2 +9,2 @@ fn x()\n\(body)\n"
        )
    }

    func testOnlyEditedTextFilesOfferHunkPatches() throws {
        let edit = "@@ -1 +1 @@\n-a\n+b\n"
        func file(_ headers: String) throws -> ThreadReviewRawFile {
            try Self.rawFile("diff --git a/x b/x\n\(headers)\(edit)")
        }
        XCTAssertTrue(try file("--- a/x\n+++ b/x\n").allowsHunkPatches)
        XCTAssertFalse(try file("new file mode 100644\n--- /dev/null\n+++ b/x\n").allowsHunkPatches)
        XCTAssertFalse(try file("deleted file mode 100644\n--- a/x\n+++ /dev/null\n").allowsHunkPatches)
        XCTAssertFalse(try file("rename from w\nrename to x\n--- a/w\n+++ b/x\n").allowsHunkPatches)
        XCTAssertFalse(try file("index 1..2 120000\n--- a/x\n+++ b/x\n").allowsHunkPatches)
        XCTAssertFalse(try file("--- a/.git/config\n+++ b/.git/config\n").allowsHunkPatches)

        let korean = try file("--- \"a/\\355\\225\\234.txt\"\n+++ \"b/\\355\\225\\234.txt\"\n")
        XCTAssertEqual(korean.path, "한.txt")
        XCTAssertTrue(korean.allowsHunkPatches)

        let lossy = try Self.rawFile("diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1 +1 @@\n-a\u{FFFD}\n+b\n")
        XCTAssertNil(ThreadReviewHunkPatch.make(file: lossy, hunk: lossy.hunks[0], action: .stage))
        XCTAssertTrue(try Self.rawFile("diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1,3 +1,3 @@\n-a\n+b\n c\n").hunks.isEmpty, "cut short")
    }

    func testStagedLinesShiftOrBlockStaging() {
        func hunk(_ old: Int, _ oldCount: Int, _ new: Int, _ newCount: Int) -> ThreadReviewRawHunk {
            ThreadReviewRawHunk(oldStart: old, oldCount: oldCount, newStart: new, newCount: newCount, heading: "", body: [])
        }
        let target = hunk(20, 6, 25, 7)
        XCTAssertEqual(ThreadReviewHunkPatch.indexShift(for: target, stagedHunks: []), 0)
        XCTAssertEqual(ThreadReviewHunkPatch.indexShift(for: target, stagedHunks: [hunk(1, 3, 1, 8), hunk(40, 2, 45, 9)]), 5)
        XCTAssertNil(ThreadReviewHunkPatch.indexShift(for: target, stagedHunks: [hunk(20, 6, 20, 7)]))
        XCTAssertNil(ThreadReviewHunkPatch.indexShift(for: target, stagedHunks: [hunk(24, 3, 24, 3)]))
    }

    #if os(macOS)
    /// Real git: two identical blocks, with an earlier change that moves the numbers onto the wrong one.
    func testGitAppliesASingleHunkToTheRightOneOfTwoIdenticalBlocks() throws {
        let repo = FileManager.default.temporaryDirectory.appendingPathComponent("b22d-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: repo, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: repo) }
        @discardableResult
        func git(_ arguments: [String], input: String? = nil) throws -> String {
            let process = Process()
            process.executableURL = URL(fileURLWithPath: "/usr/bin/git")
            process.arguments = ["-C", repo.path, "-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "core.autocrlf=false"] + arguments
            process.environment = ["GIT_CONFIG_GLOBAL": "/dev/null", "GIT_CONFIG_SYSTEM": "/dev/null", "HOME": repo.path]
            let output = Pipe(), inputPipe = Pipe()
            process.standardOutput = output
            process.standardInput = inputPipe
            try process.run()
            if let input { inputPipe.fileHandleForWriting.write(Data(input.utf8)) }
            try inputPipe.fileHandleForWriting.close()
            let data = output.fileHandleForReading.readDataToEndOfFile()
            process.waitUntilExit()
            XCTAssertEqual(process.terminationStatus, 0, "git \(arguments.joined(separator: " "))")
            return String(decoding: data, as: UTF8.self)
        }
        let url = repo.appendingPathComponent("f.txt")
        let filler = (1...12).map { "line \($0)" }
        func block(_ middle: String) -> [String] { ["a", "b", "c", middle, "d", "e", "f"] }
        func text(_ lines: [String]) -> String { lines.joined(separator: "\n") + "\n" }
        func write(_ lines: [String]) throws { try Data(text(lines).utf8).write(to: url) }
        /// The hunk as git numbered it inside the whole diff.
        func unadjusted(_ file: ThreadReviewRawFile, _ hunk: ThreadReviewRawHunk) -> String {
            "diff --git a/f.txt b/f.txt\n--- a/f.txt\n+++ b/f.txt\n\(ThreadReviewPatchIndex.renderedHeader(hunk))\n"
                + String(decoding: hunk.body, as: UTF8.self) + "\n"
        }

        // Stage: 13 lines leave the top, so the edited second block is numbered close to the untouched first one.
        let base = ["top"] + filler + block("x") + filler + block("x") + filler
        try git(["init", "-q"])
        try write(base)
        try git(["add", "f.txt"])
        try git(["commit", "-q", "-m", "base"])
        try write(block("x") + filler + block("y") + filler)
        var file = try Self.rawFile(try git(["diff", "HEAD", "--", "f.txt"]))
        var hunk = try XCTUnwrap(file.hunks.last)
        XCTAssertEqual(file.hunks.count, 2)
        try git(["apply", "--cached", "--recount"], input: unadjusted(file, hunk))
        XCTAssertEqual(
            try git(["show", ":f.txt"]), text(["top"] + filler + block("y") + filler + block("x") + filler),
            "git's own numbers stage the wrong block, which is what the patch must avoid"
        )
        try git(["read-tree", "HEAD"])
        let stage = try XCTUnwrap(ThreadReviewHunkPatch.make(file: file, hunk: hunk, action: .stage))
        try git(["apply", "--cached", "--recount"], input: stage)
        XCTAssertEqual(try git(["show", ":f.txt"]), text(["top"] + filler + block("x") + filler + block("y") + filler))
        try git(["apply", "--cached", "--reverse", "--recount"], input: stage)
        XCTAssertEqual(try git(["show", ":f.txt"]), text(base), "undo restores the index")

        // Revert: 19 new lines on top move an identical first block to where the second one was.
        let twin = ["top"] + filler + block("y") + filler + block("x") + filler
        let added = (1...19).map { "new \($0)" }
        let edited = added + ["top"] + filler + block("y") + filler + block("y") + filler
        try write(twin)
        try git(["commit", "-q", "-am", "twin"])
        try write(edited)
        file = try Self.rawFile(try git(["diff", "HEAD", "--", "f.txt"]))
        hunk = try XCTUnwrap(file.hunks.last)
        try git(["apply", "--reverse", "--recount"], input: unadjusted(file, hunk))
        XCTAssertNotEqual(try String(contentsOf: url, encoding: .utf8), text(added + twin), "git's own numbers revert the twin")
        try write(edited)
        let revert = try XCTUnwrap(ThreadReviewHunkPatch.make(file: file, hunk: hunk, action: .revert))
        try git(["apply", "--reverse", "--recount"], input: revert)
        XCTAssertEqual(try String(contentsOf: url, encoding: .utf8), text(added + twin))
        try git(["apply", "--recount"], input: revert)
        XCTAssertEqual(try String(contentsOf: url, encoding: .utf8), text(edited))
    }
    #endif

    private static let editPatch = "diff --git a/a.txt b/a.txt\n--- a/a.txt\n+++ b/a.txt\n@@ -10,3 +10,3 @@\n k\n-old\n+new\n l\n"

    private static func reviewResponder(
        staged: String?, stagedList: String? = nil, applyError: String? = nil
    ) -> @Sendable (String, String) -> (ok: Bool, resultJSON: String?, errorCode: String?, error: String?) {
        { method, params in
            let isStaged = params.contains("\"staged\"") || params.contains("\"INDEX\"")
            switch method {
            case "vcs_diff":
                if isStaged, let stagedList { return (true, stagedList, nil, nil) }
                let files = isStaged && staged == nil ? "" : #"{"path":"a.txt","additions":1,"deletions":1}"#
                return (true, #"{"diff":{"from":"HEAD","to":"\#(isStaged ? "INDEX" : "WORKTREE")","files":[\#(files)]}}"#, nil, nil)
            case "vcs_patch":
                let text = isStaged ? (staged ?? "") : editPatch
                return (true, LiveGoatCoreClientProjections.encodeJSON(["patch": ["patch": text, "truncated": false]]), nil, nil)
            case "git_apply_patch":
                if let applyError { return (false, nil, applyError, "host text") }
                return (true, #"{"gitApplyPatch":{"action":"stage","files":["a.txt"]}}"#, nil, nil)
            case "git_status":
                return (true, #"{"gitStatus":{"isRepo":true,"refName":"main"}}"#, nil, nil)
            case "vcs_diff_file_contents":
                let lines = (1...60).map { $0 == 11 ? "new" : $0 == 10 ? "k" : $0 == 12 ? "l" : "line \($0)" }
                let text = lines.joined(separator: "\n") + "\n"
                return (true, LiveGoatCoreClientProjections.encodeJSON(["contents": ["oldContents": text, "newContents": text]]), nil, nil)
            default:
                return (true, "{}", nil, nil)
            }
        }
    }

    @MainActor
    func makeLoadedReview(
        staged: String?, stagedList: String? = nil, applyError: String? = nil
    ) async throws -> (model: ThreadReviewViewModel, bridge: FakeNativeClientBridge, file: ReviewRenderableFile) {
        let (client, bridge, socketID) = try await Self.makeClient()
        await Self.emitCard(bridge, client: client, socketID: socketID, threadID: "thr-1", root: "/work/repo")
        bridge.rpcStructuredResponder = Self.reviewResponder(
            staged: staged, stagedList: stagedList, applyError: applyError
        )
        let model = Self.makeReviewModel(client: await Self.gated(client))
        await model.load()
        XCTAssertNil(model.errorMessage)
        return (model, bridge, try XCTUnwrap(model.visibleFiles.first))
    }

    private static func applied(_ bridge: FakeNativeClientBridge) -> [(action: String, patch: String)] {
        bridge.recordedRPCs.filter { $0.method == "git_apply_patch" }.compactMap { call in
            guard let sent = LiveGoatCoreClientProjections.parseJSONObject(call.paramsJSON),
                  let action = sent["action"] as? String, let patch = sent["patch"] as? String else { return nil }
            return (action, patch)
        }
    }

    @MainActor
    func testStageRunsAtOnceRevertAsksFirstAndBothCanBeUndone() async throws {
        let (model, bridge, file) = try await makeLoadedReview(staged: nil)
        let requests = try XCTUnwrap(model.hunkRequests(for: file).values.first)
        XCTAssertEqual(requests.map(\.action), [.stage, .revert])

        await model.chooseHunkAction(requests[0])
        XCTAssertEqual(Self.applied(bridge).map(\.action), ["stage"])
        XCTAssertEqual(Self.applied(bridge).first?.patch, Self.editPatch)
        await model.undoHunkAction()
        XCTAssertEqual(Self.applied(bridge).map(\.action), ["stage", "unstage"])
        XCTAssertNil(model.hunkActions.notice)

        await model.chooseHunkAction(requests[1])
        XCTAssertEqual(Self.applied(bridge).count, 2, "revert waits for the confirmation")
        await model.confirmRevert(try XCTUnwrap(model.hunkActions.pendingRevert))
        await model.undoHunkAction()
        XCTAssertEqual(Self.applied(bridge).map(\.action), ["stage", "unstage", "revert", "reapply"])
    }

    @MainActor
    func testStagedSectionOffersUnstageAndStagingTwiceIsRefused() async throws {
        let (model, bridge, file) = try await makeLoadedReview(staged: Self.editPatch)
        let stage = try XCTUnwrap(model.hunkRequests(for: file).values.first?.first)
        await model.chooseHunkAction(stage)
        XCTAssertTrue(Self.applied(bridge).isEmpty)
        XCTAssertEqual(model.hunkActions.notice, .failed(ThreadReviewHunkL10n.alreadyStaged()))

        model.selectSection(try XCTUnwrap(model.stagedSection).id)
        let stagedFile = try XCTUnwrap(model.visibleFiles.first)
        let requests = try XCTUnwrap(model.hunkRequests(for: stagedFile).values.first)
        XCTAssertEqual(requests.map(\.action), [.unstage])
        await model.chooseHunkAction(requests[0])
        XCTAssertEqual(Self.applied(bridge).map(\.action), ["unstage"])
    }

    @MainActor
    func testStageIsRefusedWhenTheStagedChangesCannotBeRead() async throws {
        let unavailable = #"{"diff":{"state":"unavailable","message":"git timed out","files":[]}}"#
        let (model, bridge, file) = try await makeLoadedReview(staged: nil, stagedList: unavailable)
        XCTAssertEqual(model.stagedErrorMessage?.contains("git timed out"), true)
        await model.chooseHunkAction(try XCTUnwrap(model.hunkRequests(for: file).values.first?.first))
        XCTAssertTrue(Self.applied(bridge).isEmpty, "an unread index is not an empty one")
        XCTAssertEqual(model.hunkActions.notice, .failed("git timed out"))
    }

    @MainActor
    func testStageReadsOnlyItsOwnFileHoweverManyAreStaged() async throws {
        let others = (1...60).map { #"{"path":"f\#($0).txt","additions":1,"deletions":0}"# } + [#"{"path":"a.txt","additions":1,"deletions":0}"#]
        let list = #"{"diff":{"state":"ready","from":"HEAD","to":"INDEX","files":[\#(others.joined(separator: ","))]}}"#
        let above = "diff --git a/a.txt b/a.txt\n--- a/a.txt\n+++ b/a.txt\n@@ -1,0 +2,2 @@\n+x\n+y\n"
        let (model, bridge, file) = try await makeLoadedReview(staged: above, stagedList: list)
        await model.chooseHunkAction(try XCTUnwrap(model.hunkRequests(for: file).values.first?.first))
        XCTAssertEqual(Self.applied(bridge).first?.patch.contains("@@ -12,3 +12,3 @@"), true)
    }

    func testTheTruncationMarkerDoesNotCompleteACutHunk() {
        let head = "diff --git a/a.txt b/a.txt\n--- a/a.txt\n+++ b/a.txt\n@@ -10,3 +10,3 @@\n k\n-old\n+new\n"
        for cut in ["", " half a li"] {
            let files = ThreadReviewPatchIndex(diff: head + cut + "\n\n[truncated]").files
            XCTAssertEqual(files.map(\.hunks.count), [0], "cut after \(cut.debugDescription)")
        }
    }

    @MainActor
    func testAnOlderRefreshDoesNotReplaceANewerOne() async throws {
        let (model, bridge, _) = try await makeLoadedReview(staged: nil)
        func answers(_ line: String) -> String {
            let patch = Self.editPatch.replacingOccurrences(of: "+new", with: line)
            return LiveGoatCoreClientProjections.encodeJSON(["patch": ["patch": patch, "truncated": false]])
        }
        // The older refresh gets its file list, and then its patch request stays open.
        let base = Self.reviewResponder(staged: nil)
        bridge.rpcStructuredResponder = { [weak bridge] method, params in
            if method == "vcs_diff" { bridge?.rpcStructuredResponder = nil }
            return base(method, params)
        }
        let before = bridge.recordedRPCs.count
        let older = Task { await model.refresh() }
        await waitUntilPolled("the older patch request") {
            bridge.recordedRPCs.dropFirst(before).last?.method == "vcs_patch"
        }
        let heldID = "req-\(bridge.recordedRPCs.count)"

        // Another file changed meanwhile, so the newer refresh asks for a different patch.
        let newerList = #"{"diff":{"from":"HEAD","to":"WORKTREE","files":[{"path":"a.txt"},{"path":"b.txt"}]}}"#
        let newerPatch = answers("+newer")
        bridge.rpcStructuredResponder = { method, params in
            if params.contains("\"staged\"") { return base(method, params) }
            return switch method {
            case "vcs_diff": (true, newerList, nil, nil)
            case "vcs_patch": (true, newerPatch, nil, nil)
            default: base(method, params)
            }
        }
        await model.refresh()
        XCTAssertEqual(model.sections.first?.diff?.contains("+newer"), true)

        bridge.triggerWake(with: NativeChangeBatch(
            changes: [.rpcResponseReceived(
                environmentID: "env-1", requestID: heldID, ok: true, resultJSON: answers("+older"), errorCode: nil, errorMessage: nil
            )],
            hasMore: false
        ))
        await older.value
        XCTAssertEqual(model.sections.first?.diff?.contains("+newer"), true)
    }

    private static func requests(_ bridge: FakeNativeClientBridge, _ method: String, _ text: String) -> Int {
        bridge.recordedRPCs.filter { $0.method == method && $0.paramsJSON.contains(text) }.count
    }

    /// The client lets equal reads share one request. A read of the index must be newer than the last change to it.
    @MainActor
    func testReadsAroundAHunkActionNeverJoinAnEarlierOne() async throws {
        let (model, bridge, file) = try await makeLoadedReview(staged: nil)
        let stage = try XCTUnwrap(model.hunkRequests(for: file).values.first?.first)
        let base = Self.reviewResponder(staged: nil)
        func hold(after method: String) {
            bridge.rpcStructuredResponder = { [weak bridge] sent, params in
                if sent == method { bridge?.rpcStructuredResponder = nil }
                return base(sent, params)
            }
        }
        func answer(_ id: String, _ scope: String) {
            bridge.triggerWake(with: NativeChangeBatch(
                changes: [.rpcResponseReceived(
                    environmentID: "env-1", requestID: id, ok: true,
                    resultJSON: base("vcs_diff", "{\"scope\":\"\(scope)\"}").resultJSON, errorCode: nil, errorMessage: nil
                )],
                hasMore: false
            ))
        }

        // A refresh waits for its staged list while the hunk is staged.
        let stagedBefore = Self.requests(bridge, "vcs_diff", "\"staged\"")
        hold(after: "vcs_patch")
        let first = Task { await model.refresh() }
        await waitUntilPolled("the held staged read") { Self.requests(bridge, "vcs_diff", "\"staged\"") == stagedBefore + 1 }
        let heldStaged = "req-\(bridge.recordedRPCs.count)"
        bridge.rpcStructuredResponder = base
        let staging = Task { await model.chooseHunkAction(stage) }
        await waitUntilPolled("the hunk to be staged") { Self.applied(bridge).count == 1 }
        answer(heldStaged, "staged")
        await staging.value
        await first.value

        // A refresh waits for its file list while the hunk is unstaged again.
        let listsBefore = Self.requests(bridge, "vcs_diff", "\"uncommitted\"")
        hold(after: "git_status")
        let second = Task { await model.refresh() }
        await waitUntilPolled("the held file list") { Self.requests(bridge, "vcs_diff", "\"uncommitted\"") == listsBefore + 1 }
        let heldList = "req-\(bridge.recordedRPCs.count)"
        bridge.rpcStructuredResponder = base
        let undoing = Task { await model.undoHunkAction() }
        await waitUntilPolled("the undo") { Self.applied(bridge).count == 2 }
        answer(heldList, "uncommitted")
        await undoing.value
        await second.value
        XCTAssertEqual(Self.requests(bridge, "vcs_diff", "\"uncommitted\""), listsBefore + 2, "read again after the change")
    }

    @MainActor
    func testAStalePatchSaysToRefresh() async throws {
        let (model, _, file) = try await makeLoadedReview(staged: nil, applyError: "patch_does_not_apply")
        await model.chooseHunkAction(try XCTUnwrap(model.hunkRequests(for: file).values.first?.first))
        XCTAssertEqual(model.hunkActions.notice, .failed(GitInitPatchL10n.patchStale()))
    }

    // MARK: - I-23 Context expansion

    @MainActor
    func testContextExpandsAroundAHunkWithoutTouchingTheReviewRows() async throws {
        let (model, bridge, file) = try await makeLoadedReview(staged: nil)
        var gaps = model.contextGaps(for: file)
        XCTAssertEqual(gaps.map(\.hidden), [9], "one trailing line means the end of the file is near")

        await model.expandContext(gaps[0], edge: .bottom, file: file)
        gaps = model.contextGaps(for: file)
        XCTAssertEqual(gaps.map(\.id), [0, 1])
        XCTAssertEqual(gaps[0].below.map(\.newLineNumber), Array(1...9))
        XCTAssertEqual(gaps[0].below.first?.content, "line 1")
        XCTAssertEqual(gaps[1].hidden, 48)

        await model.expandContext(gaps[1], edge: .top, file: file)
        gaps = model.contextGaps(for: file)
        XCTAssertEqual(gaps[1].above.map(\.newLineNumber), Array(13...32))
        XCTAssertEqual(gaps[1].hidden, 28)
        XCTAssertEqual(bridge.recordedRPCs.filter { $0.method == "vcs_diff_file_contents" }.count, 1, "the file is read once")
        let sent = try Self.params(bridge, method: "vcs_diff_file_contents")
        XCTAssertEqual(sent["from"] as? String, "HEAD")
        XCTAssertEqual(sent["to"] as? String, "WORKTREE")
        XCTAssertEqual(sent["changeType"] as? String, "change")
        XCTAssertEqual(model.visibleFiles.first, file)
    }

    func testContextIsRefusedWhenTheFileMovedOn() throws {
        let file = try XCTUnwrap(ReviewDiffParser.parse(diff: Self.editPatch).files.first)
        var lines = (1...12).map { "line \($0)" }
        lines[9...11] = ["k", "new", "l"]
        XCTAssertTrue(ThreadReviewContextModel.matches(file: file, lines: lines))
        lines.insert("shift", at: 0)
        XCTAssertFalse(ThreadReviewContextModel.matches(file: file, lines: lines))
    }

    // MARK: - I-11 Watching without a given folder

    @MainActor
    func testFilesWatchFindsTheThreadsFolderFollowsTheSocketAndStops() async throws {
        let (client, bridge, socketID) = try await Self.makeClient()
        await Self.emitCard(bridge, client: client, socketID: socketID, threadID: "thr-1", root: "/work/tree")
        bridge.rpcResponder = { method, _ in
            method == "workspace_list_entries" ? (true, Self.listing(["a.txt"]), nil) : (true, "{}", nil)
        }
        var model: FilesBrowserViewModel? = FilesBrowserViewModel(
            context: GoatFilesContext(Self.thread), client: await Self.gated(client)
        )
        await model?.load()
        await waitUntilPolled("the first watch") { Self.frames(bridge, type: "subscribe_workspace").count == 1 }
        XCTAssertEqual(Self.frames(bridge, type: "subscribe_workspace").last?["cwd"] as? String, "/work/tree")

        client.notifyWorkspaceChanged()
        client.lock.withLock { client.socketIDByEnv["env-1"] = "sock-next" }
        client.notifyWorkspaceChangedCoalesced(urgent: true)
        await waitUntilPolled("the watch to follow the new socket") {
            Self.frames(bridge, type: "subscribe_workspace").count == 2
        }
        XCTAssertEqual(bridge.rawFramesSent.last { $0.text.contains("subscribe_workspace") }?.socketID, "sock-next")

        model = nil
        await waitUntilPolled("the watch to stop") {
            Self.frames(bridge, type: "unsubscribe").contains { ($0["subId"] as? String)?.hasPrefix("sub-files") == true }
        }
    }
}

private final class FakeWorktreeClient: GoatWorktreeInventoryClientProtocol, GoatWorktreeRemovalClientProtocol, @unchecked Sendable {
    struct Removal: Equatable {
        let environmentID: String?
        let target: WorktreeRemovalTarget
        let force: Bool
    }

    private let lock = NSLock()
    private var storedRows: [WorktreeInventoryItem]
    private var storedRefusal: WorktreeRemovalRefusal?
    private var storedRemovals: [Removal] = []

    init(rows: [WorktreeInventoryItem]) { storedRows = rows }

    var rows: [WorktreeInventoryItem] {
        get { lock.withLock { storedRows } }
        set { lock.withLock { storedRows = newValue } }
    }
    var refusal: WorktreeRemovalRefusal? {
        get { lock.withLock { storedRefusal } }
        set { lock.withLock { storedRefusal = newValue } }
    }
    var removals: [Removal] { lock.withLock { storedRemovals } }

    func listWorktrees(environmentID: String?, repo: String?) async throws -> WorktreeInventorySnapshot {
        WorktreeInventorySnapshot(worktrees: rows, snapshots: [], truncated: false)
    }

    func getThreadWorkspaceStatus(threadID: String) async throws -> ThreadWorkspaceStatusSnapshot {
        ThreadWorkspaceStatusSnapshot(threadID: threadID, state: .none, worktreePath: nil, branch: nil, snapshot: nil)
    }

    func worktreeHost(environmentID: String?, threadID: String?) async throws -> WorktreeHost {
        .direct(environmentID: environmentID ?? "")
    }

    func removeWorktree(environmentID: String?, target: WorktreeRemovalTarget, force: Bool) async throws -> WorktreeRemovalOutcome {
        lock.withLock { storedRemovals.append(Removal(environmentID: environmentID, target: target, force: force)) }
        if let refusal { throw refusal }
        return WorktreeRemovalOutcome(removed: true, branch: nil, notes: [], recoverablePath: nil)
    }
}
