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
}
