import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Focused TF5-F regression suite for Pull Requests V2, Git/Review, and Standalone Notes:
/// - `P0-17`: All-projects `cwd` (never `"."`), `PullRequestDiffRevision` struct (`{ baseSha, headSha }`),
///   and remote `machine` forwarding across PRs V2, Git/Review, and Notes.
/// - `P1-21`: Empty `CommandValue {}` PR mutations re-sync authoritative state (Thread Resolution
///   preserves comments/location, Label toggle preserves other applied labels, Reply avoids fake UUIDs).
/// - `P1-22`: `pull_request_capabilities` wiring, disabling unsupported Merge Stack & Review Guide stubs,
///   and `pull_request_check_log` live wiring.
/// - `P1-24`: Git Overview `canLinkPullRequests` honors write scope, `loadThreadReview` sets `truncated`
///   when files exceed patch cap or patch is truncated, and propagates `vcs_patch` errors.
/// - `P1-25`: Standalone Notes 1-level subfolder listing, `startWorkFromNote` `readNote` error propagation,
///   and honest read-only live guard.
final class LiveTF5FPrsGitNotesTests: XCTestCase {
    private static let hubEnvID = "env-tf5f-hub"
    private static let remotePeerID = "node-tf5f-remote"
    private static let remotePeerLabel = "Linux Build Box"
    private static let hubThreadID = "thr-tf5f-hub-1"
    private static let remoteThreadID = "thr-tf5f-remote-1"

    private final class Box<T>: @unchecked Sendable {
        private let lock = NSLock()
        private var _value: T
        init(_ value: T) { _value = value }
        var value: T {
            get { lock.withLock { _value } }
            set { lock.withLock { _value = newValue } }
        }
        func mutate(_ body: (inout T) -> Void) {
            lock.withLock { body(&_value) }
        }
    }

    private struct LiveStack {
        let bootstrap: GoatAppBootstrap
        let gated: CutoverGatedGoatCoreClient
        let live: LiveGoatCoreClient
        let bridge: FakeNativeClientBridge
        let tempDir: URL
    }

    private static func makeLiveStack(
        registerProjects: Bool = true,
        scopes: [String] = ["orchestration:read", "orchestration:operate", "source-control:write", "filesystem:read"]
    ) async throws -> LiveStack {
        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("tf5f-prs-git-notes-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)

        let bridge = FakeNativeClientBridge()
        let keychain = InMemoryKeychainForRealHub()
        let identity = GoatAppIdentity(
            bundleIdentifier: "si.goat.mobile.tests",
            displayName: "GOAT Tests",
            urlScheme: "goat2",
            keychainAccessGroup: "group.si.goat.tests",
            appGroupIdentifier: "group.si.goat.tests",
            penChannel: .dev
        )
        let store = NativePairedMachineStore(backend: keychain, accessGroup: identity.keychainAccessGroup)
        let phoneIdentity = try bridge.newPhoneIdentity()
        let keyRef = "goat.native.phone.identity.\(hubEnvID)"
        _ = keychain.upsert(NativeKeychainWriteItem(
            service: LegacyExpoSecureStoreReader.defaultNativeService,
            logicalKey: keyRef,
            valueData: Data(phoneIdentity.noiseKeyB64.utf8),
            accessGroup: identity.keychainAccessGroup,
            accessibility: .whenUnlockedThisDeviceOnly
        ))
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: hubEnvID,
                nodeID: "node-tf5f-hub",
                displayName: "TF5-F Hub Mac",
                remoteNoisePubB64: "remote-pub-b64",
                relays: ["https://relay.goat.test"],
                direct: [],
                hostAddress: "https://relay.goat.test",
                routeKindRaw: ConnectionRouteKind.penRelay.rawValue,
                phoneKeyRef: keyRef
            ),
        ])

        let protectedData = MutableProtectedDataProvider(initial: true)
        let gate = ProtectedDataGate(provider: protectedData)
        let bootstrap = GoatAppBootstrap(
            identity: identity,
            protectedDataGate: gate,
            taskRunner: NoOpBgTaskRunner(),
            keychainBackend: keychain,
            cacheDirectoryOverride: tempDir,
            bridgeFactory: { _, _, _ in bridge }
        )
        let cutoverState = await bootstrap.awaitCutoverMigration(waitForUnlock: false)
        XCTAssertTrue(cutoverState.allowsClientStartup)

        let gated = try XCTUnwrap(bootstrap.coreClient as? CutoverGatedGoatCoreClient)
        let deferred = try XCTUnwrap(gated.underlying as? DeferredLiveGoatCoreClient)
        _ = try await gated.loadWorkspaceSnapshot()
        let live = try XCTUnwrap(deferred.resolveForPenPairing() as? LiveGoatCoreClient)
        let activeSocketID = bridge.openedSockets.last?.socketID ?? "sock-tf5f-1"

        let phoneHello = LiveGoatCoreClientProjections.encodeJSON([
            "type": "phone_hello",
            "environmentId": hubEnvID,
            "label": "TF5-F Hub Mac",
            "trustLevel": "owner",
            "platform": "darwin",
            "scopes": scopes,
        ])
        bridge.emitInboundFrame(environmentID: hubEnvID, socketID: activeSocketID, rawJSON: phoneHello)

        let fleetFrame = LiveGoatCoreClientProjections.encodeJSON([
            "type": "fleet",
            "snapshot": [
                "machines": [
                    [
                        "penNodeId": remotePeerID,
                        "status": [
                            "machine": ["nodeId": remotePeerID, "name": remotePeerLabel],
                            "state": "online",
                            "enabled": true,
                            "link": ["connected": true],
                        ],
                    ],
                ],
            ],
        ])
        bridge.emitInboundFrame(environmentID: hubEnvID, socketID: activeSocketID, rawJSON: fleetFrame)

        if registerProjects {
            let projectsFrame = LiveGoatCoreClientProjections.encodeJSON([
                "type": "projects",
                "projects": [
                    [
                        "id": "proj-goat",
                        "title": "goat",
                        "workspaceRoot": "/Users/jun/Developer/goat",
                        "isGitRepository": true,
                    ],
                    [
                        "id": "proj-pen",
                        "title": "pen",
                        "workspaceRoot": "/Users/jun/Developer/pen",
                        "isGitRepository": true,
                    ],
                ],
            ])
            bridge.emitInboundFrame(environmentID: hubEnvID, socketID: activeSocketID, rawJSON: projectsFrame)

            live.frames.catalog.upsertProject(LiveProjectDetail(
                id: "proj-remote-api",
                environmentID: remotePeerID,
                title: "remote-api",
                workspaceRoot: "/srv/work/remote-api",
                repositoryIdentity: "github.com/goat-si/remote-api",
                isPinned: false,
                isArchived: false,
                isScratch: false,
                isGitRepository: true,
                defaultModelID: nil,
                threadEnvMode: .inherit,
                submoduleMode: .inherit
            ))
        }

        let hubCardFrame = LiveGoatCoreClientProjections.encodeJSON([
            "type": "card_changed",
            "card": [
                "id": hubThreadID,
                "projectId": "proj-goat",
                "title": "Hub Thread",
                "workspaceRoot": "/Users/jun/Developer/goat",
                "currentBranch": "goat2_ios_tf5_f_prs_git_notes",
                "status": "idle",
                "updatedAt": "2026-12-20T09:00:00Z",
            ],
        ])
        bridge.emitInboundFrame(environmentID: hubEnvID, socketID: activeSocketID, rawJSON: hubCardFrame)

        let remoteCardFrame = LiveGoatCoreClientProjections.encodeJSON([
            "type": "card_changed",
            "card": [
                "id": remoteThreadID,
                "projectId": "proj-remote-api",
                "title": "Remote Thread",
                "workspaceRoot": "/srv/work/remote-api",
                "currentBranch": "main",
                "status": "idle",
                "updatedAt": "2026-12-20T09:00:00Z",
            ],
        ])
        bridge.emitInboundFrame(environmentID: remotePeerID, socketID: activeSocketID, rawJSON: remoteCardFrame)

        return LiveStack(bootstrap: bootstrap, gated: gated, live: live, bridge: bridge, tempDir: tempDir)
    }

    // MARK: - P0-17: All-projects cwd, revision struct, and remote machine forwarding

    func testP0_17_AllProjectsListSearchInvalidateNeverSendDotCwd() async throws {
        let stack = try await Self.makeLiveStack()
        defer { _ = stack.bootstrap; try? FileManager.default.removeItem(at: stack.tempDir) }

        stack.bridge.rpcResponder = { method, paramsJSON in
            let params = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON) ?? [:]
            let cwd = params["cwd"] as? String ?? ""
            if method == "pull_request_list" {
                let num = cwd.contains("/pen") ? 202 : 101
                let repo = cwd.contains("/pen") ? "goat-si/pen" : "goat-si/goat"
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "pullRequestList": [
                        "items": [[
                            "repository": repo,
                            "number": num,
                            "host": "github.com",
                            "title": "PR #\(num)",
                            "url": "https://github.com/\(repo)/pull/\(num)",
                            "state": "open",
                            "headBranch": "feat-\(num)",
                            "baseBranch": "main",
                            "headSha": "sha-\(num)",
                        ]],
                    ],
                ]), nil)
            }
            if method == "pull_request_search" {
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "pullRequestSearch": [
                        "items": [["number": 101, "title": "PR #101", "author": ["login": "jun"]]],
                    ],
                ]), nil)
            }
            return (true, "{}", nil)
        }

        // All-projects list (`projectId == nil`) must fan out to absolute project roots, never `"."`.
        let page = try await stack.gated.loadPullRequestList(
            request: PullRequestListRequest(environmentId: Self.hubEnvID, controls: .defaultControls)
        )
        let listCalls = stack.bridge.recordedRPCs.filter { $0.method == "pull_request_list" }
        XCTAssertEqual(listCalls.count, 2, "Expected one pull_request_list per non-archived git project")
        let sentCwds = Set(listCalls.compactMap { LiveGoatCoreClientProjections.parseJSONObject($0.paramsJSON)?["cwd"] as? String })
        XCTAssertFalse(sentCwds.contains("."), "pull_request_list must NEVER send cwd '.'")
        XCTAssertEqual(sentCwds, Set(["/Users/jun/Developer/goat", "/Users/jun/Developer/pen"]))
        XCTAssertEqual(Set(page.items.map(\.number)), Set([101, 202]))

        // Default All-Environments list (`environmentId == nil`) must NOT fan out threadless
        // `pull_request_list` with `machine` to unpaired fleet peers (no errors in `page.errors`).
        let allEnvPage = try await stack.gated.loadPullRequestList(
            request: PullRequestListRequest(environmentId: nil, controls: .defaultControls)
        )
        XCTAssertTrue(allEnvPage.errors.isEmpty, "Default All-Environments PR list must not fail on online unpaired fleet peers")
        for call in stack.bridge.recordedRPCs where call.method == "pull_request_list" {
            let p = LiveGoatCoreClientProjections.parseJSONObject(call.paramsJSON) ?? [:]
            XCTAssertNil(p["machine"], "Threadless pull_request_list must never send machine to unpaired peer")
        }

        // Strict project filter (`projectId: "proj-goat"`) queries ONLY that project and preserves pagination.
        let filteredControls = PullRequestListControls(projectId: "proj-goat", projectEnvironmentId: Self.hubEnvID)
        let beforeFilteredCount = stack.bridge.recordedRPCs.count
        let filteredPage = try await stack.gated.loadPullRequestList(
            request: PullRequestListRequest(environmentId: nil, controls: filteredControls)
        )
        let filteredCalls = stack.bridge.recordedRPCs.dropFirst(beforeFilteredCount).filter { $0.method == "pull_request_list" }
        XCTAssertEqual(filteredCalls.count, 1)
        XCTAssertEqual(filteredPage.items.map(\.number), [101])

        // Filter for a non-existent projectId must return empty, never leak all projects.
        let missingProjectControls = PullRequestListControls(projectId: "proj-does-not-exist")
        let beforeMissingCount = stack.bridge.recordedRPCs.count
        let missingPage = try await stack.gated.loadPullRequestList(
            request: PullRequestListRequest(environmentId: nil, controls: missingProjectControls)
        )
        XCTAssertTrue(stack.bridge.recordedRPCs.dropFirst(beforeMissingCount).filter { $0.method == "pull_request_list" }.isEmpty)
        XCTAssertTrue(missingPage.items.isEmpty)

        // Filter search without projectId must also resolve an absolute project root, never `"."`.
        _ = try await stack.gated.searchPullRequestFilterOptions(
            request: PullRequestFilterOptionsRequest(kind: .authors, environmentIds: [Self.hubEnvID], projectId: nil, query: "jun")
        )
        let searchCall = try XCTUnwrap(stack.bridge.recordedRPCs.last { $0.method == "pull_request_search" })
        let searchCwd = LiveGoatCoreClientProjections.parseJSONObject(searchCall.paramsJSON)?["cwd"] as? String
        XCTAssertEqual(searchCwd?.hasPrefix("/"), true, "pull_request_search must use an absolute cwd, got \(searchCwd ?? "nil")")

        // Invalidate with nil reference must never send `"."`.
        try await stack.gated.invalidatePullRequests(environmentID: Self.hubEnvID, reference: nil)
        let invCalls = stack.bridge.recordedRPCs.suffix(2).filter { $0.method == "pull_request_list" }
        XCTAssertFalse(invCalls.isEmpty)
        for call in invCalls {
            let cwd = LiveGoatCoreClientProjections.parseJSONObject(call.paramsJSON)?["cwd"] as? String
            XCTAssertNotEqual(cwd, ".", "invalidatePullRequests(reference: nil) must never send cwd '.'")
            XCTAssertEqual(cwd?.hasPrefix("/"), true)
        }
    }

    func testP0_17_WithheldDiffSendsRevisionObjectNotString() async throws {
        let stack = try await Self.makeLiveStack()
        defer { _ = stack.bootstrap; try? FileManager.default.removeItem(at: stack.tempDir) }

        let patch = """
        diff --git a/Sources/Big.swift b/Sources/Big.swift
        --- a/Sources/Big.swift
        +++ b/Sources/Big.swift
        @@ -1,1 +1,2 @@
         let a = 1
        +let b = 2
        """
        stack.bridge.rpcResponder = { method, _ in
            guard method == "pull_request_diff" else { return (true, "{}", nil) }
            return (true, LiveGoatCoreClientProjections.encodeJSON([
                "pullRequestDiff": [
                    "patch": patch,
                    "truncated": false,
                    "nextCursor": NSNull(),
                    "revision": ["baseSha": "1111aaaa", "headSha": "2222bbbb"],
                    "omittedFileStats": [["path": "Sources/Big.swift", "additions": 100, "deletions": 2]],
                    "withheldFilesReadable": true,
                ],
            ]), nil)
        }

        let target = GoatPullRequestTarget(
            environmentId: Self.hubEnvID,
            projectId: "proj-goat",
            repository: "goat-si/goat",
            number: 42,
            host: "github.com"
        )
        let diffPage = try await stack.gated.loadPullRequestDiff(target: target, commit: nil, cursor: nil)
        let withheld = try XCTUnwrap(diffPage.withheldFiles.first)

        _ = try await stack.gated.loadPullRequestWithheldDiff(target: target, path: withheld.path, revision: withheld.revision)
        let withheldCall = try XCTUnwrap(stack.bridge.recordedRPCs.last { $0.method == "pull_request_diff" })
        let params = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(withheldCall.paramsJSON))
        XCTAssertNil(params["revision"] as? String, "pull_request_diff revision must NOT be a bare String")
        let revObj = try XCTUnwrap(params["revision"] as? [String: Any], "pull_request_diff revision must be a { baseSha, headSha } object")
        XCTAssertEqual(revObj["baseSha"] as? String, "1111aaaa")
        XCTAssertEqual(revObj["headSha"] as? String, "2222bbbb")

        // A bare SHA string (missing baseSha) must omit revision instead of sending an invalid String.
        _ = try await stack.gated.loadPullRequestWithheldDiff(target: target, path: withheld.path, revision: "only-head-sha")
        let legacyCall = try XCTUnwrap(stack.bridge.recordedRPCs.last { $0.method == "pull_request_diff" })
        let legacyParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(legacyCall.paramsJSON))
        XCTAssertNil(legacyParams["revision"], "Bare revision string without baseSha must be omitted")
    }

    func testP0_17_RemotePeerForwardsMachineRefForPRsGitAndNotes() async throws {
        let stack = try await Self.makeLiveStack()
        defer { _ = stack.bootstrap; try? FileManager.default.removeItem(at: stack.tempDir) }

        stack.bridge.rpcResponder = { method, _ in
            switch method {
            case "pull_request_get":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "pullRequestDetail": [
                        "summary": [
                            "repository": "goat-si/remote-api",
                            "number": 7,
                            "host": "github.com",
                            "title": "Remote PR",
                            "url": "https://github.com/goat-si/remote-api/pull/7",
                            "state": "open",
                            "headBranch": "fix",
                            "baseBranch": "main",
                        ],
                        "headSha": "remote-sha",
                        "body": "Remote",
                    ],
                ]), nil)
            case "git_status":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "gitStatus": ["isRepo": true, "refName": "main"],
                ]), nil)
            case "vcs_diff":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "diff": ["files": [], "from": "HEAD", "to": "WORKTREE"],
                ]), nil)
            case "workspace_list_entries":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "workspaceListing": ["entries": [["path": "remote.md", "kind": "file"]], "truncated": false],
                ]), nil)
            default:
                return (true, "{}", nil)
            }
        }

        // Thread-bound PR detail on remote fleet peer must route via hub transport with BOTH `machine` AND `threadId`.
        let remotePRTarget = GoatPullRequestTarget(
            environmentId: Self.remotePeerID,
            projectId: "proj-remote-api",
            repository: "goat-si/remote-api",
            number: 7,
            host: "github.com",
            threadId: Self.remoteThreadID
        )
        _ = try await stack.gated.loadPullRequestDetailV2(target: remotePRTarget)
        let prCall = try XCTUnwrap(stack.bridge.recordedRPCs.last { $0.method == "pull_request_get" })
        XCTAssertEqual(prCall.environmentID, Self.hubEnvID)
        let prParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(prCall.paramsJSON))
        let prMachine = try XCTUnwrap(prParams["machine"] as? [String: Any])
        XCTAssertEqual(prMachine["nodeId"] as? String, Self.remotePeerID)
        XCTAssertEqual(prMachine["name"] as? String, Self.remotePeerLabel)
        XCTAssertEqual(prParams["threadId"] as? String, Self.remoteThreadID)
        XCTAssertEqual(prParams["cwd"] as? String, "/srv/work/remote-api")

        // Threadless remote PR target must fail closed locally without sending invalid threadless `machine` frame.
        let threadlessRemoteTarget = GoatPullRequestTarget(
            environmentId: Self.remotePeerID,
            projectId: "proj-remote-api",
            repository: "goat-si/remote-api",
            number: 7,
            host: "github.com",
            threadId: nil
        )
        let beforeThreadlessCount = stack.bridge.recordedRPCs.count
        do {
            _ = try await stack.gated.loadPullRequestDetailV2(target: threadlessRemoteTarget)
            XCTFail("Expected threadless remote PR target to fail closed")
        } catch {
            XCTAssertTrue(error.localizedDescription.lowercased().contains("thread"))
        }
        XCTAssertEqual(stack.bridge.recordedRPCs.count, beforeThreadlessCount)

        // Threadless remote `forge_providers` routing probes must return nil without sending LocalUiOnly frame.
        let routingOrigin = try await stack.live.loadPullRequestRoutingOrigin(target: threadlessRemoteTarget)
        XCTAssertNil(routingOrigin)
        let routingIdentity = try await stack.live.loadPullRequestRoutingIdentity(environmentID: Self.remotePeerID, host: "github.com")
        XCTAssertNil(routingIdentity)
        XCTAssertEqual(stack.bridge.recordedRPCs.count, beforeThreadlessCount)

        // Git status & Review on remote peer thread must forward BOTH `machine` and `threadId`.
        let remoteThread = GoatThreadRef(environmentId: Self.remotePeerID, threadId: Self.remoteThreadID)
        _ = try await stack.gated.loadThreadReview(thread: remoteThread)
        let gitCall = try XCTUnwrap(stack.bridge.recordedRPCs.last { $0.method == "git_status" })
        let gitParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(gitCall.paramsJSON))
        XCTAssertEqual((gitParams["machine"] as? [String: Any])?["nodeId"] as? String, Self.remotePeerID)
        XCTAssertEqual(gitParams["threadId"] as? String, Self.remoteThreadID)
        let vcsCall = try XCTUnwrap(stack.bridge.recordedRPCs.last { $0.method == "vcs_diff" })
        let vcsParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(vcsCall.paramsJSON))
        XCTAssertEqual((vcsParams["machine"] as? [String: Any])?["nodeId"] as? String, Self.remotePeerID)
        XCTAssertEqual(vcsParams["threadId"] as? String, Self.remoteThreadID)

        // Standalone Notes on an unpaired remote peer go through the hub, and every call names the peer.
        let beforeNotesCount = stack.bridge.recordedRPCs.count
        _ = try await stack.gated.loadNotesFeed(environmentID: Self.remotePeerID)
        let notesCalls = stack.bridge.recordedRPCs.dropFirst(beforeNotesCount)
        XCTAssertEqual(notesCalls.first?.method, "notes.list")
        for call in notesCalls {
            XCTAssertEqual(call.environmentID, Self.hubEnvID, "\(call.method) must use the hub's socket")
            let params = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(call.paramsJSON))
            let machine = try XCTUnwrap(params["machine"] as? [String: Any], "\(call.method) must not read the hub's own notes")
            XCTAssertEqual(machine["nodeId"] as? String, Self.remotePeerID)
        }
    }

    // MARK: - P1-21: Empty CommandValue {} PR mutations preserve comments, labels & real comment IDs

    func testP1_21_EmptyMutationResponsesResyncThreadLabelsAndReplyId() async throws {
        let stack = try await Self.makeLiveStack()
        defer { _ = stack.bootstrap; try? FileManager.default.removeItem(at: stack.tempDir) }

        let appliedLabelsBox = Box<[(String, String)]>([("bug", "d73a4a"), ("ios", "007aff")])
        let omitSummaryLabelsBox = Box<Bool>(false)
        let threadResolvedBox = Box<Bool>(false)
        let replyAddedBox = Box<Bool>(false)

        stack.bridge.rpcResponder = { method, paramsJSON in
            let params = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON) ?? [:]
            switch method {
            case "pull_request_set_labels":
                let input = params["input"] as? [String: Any] ?? [:]
                let names = input["labels"] as? [String] ?? []
                let applied = input["applied"] as? Bool ?? false
                appliedLabelsBox.mutate { current in
                    if applied {
                        for name in names where !current.contains(where: { $0.0 == name }) {
                            current.append((name, "0e8a16"))
                        }
                    } else {
                        current.removeAll { names.contains($0.0) }
                    }
                }
                return (true, "{}", nil) // Real Rust host returns empty CommandValue {}!
            case "pull_request_get":
                var summary: [String: Any] = [
                    "repository": "goat-si/goat",
                    "number": 99,
                    "host": "github.com",
                    "title": "PR #99",
                    "url": "https://github.com/goat-si/goat/pull/99",
                    "state": "open",
                    "headBranch": "feat",
                    "baseBranch": "main",
                ]
                if !omitSummaryLabelsBox.value {
                    summary["labels"] = appliedLabelsBox.value.map { ["name": $0.0, "color": $0.1] }
                }
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "pullRequestDetail": [
                        "summary": summary,
                        "headSha": "deadbeef",
                        "body": "",
                    ],
                ]), nil)
            case "pull_request_label_candidates":
                let appliedSet = Set(appliedLabelsBox.value.map(\.0))
                let candidates: [[String: Any]] = ["bug", "ios", "docs"].map { name in
                    ["name": name, "color": "007aff", "isApplied": appliedSet.contains(name)]
                }
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "pullRequestLabelCandidates": ["candidates": candidates, "truncated": false],
                ]), nil)
            case "pull_request_set_thread_resolution":
                let input = params["input"] as? [String: Any] ?? [:]
                if let resolved = input["resolved"] as? Bool {
                    threadResolvedBox.value = resolved
                }
                return (true, "{}", nil) // Real Rust host returns {}!
            case "pull_request_reply_thread":
                replyAddedBox.value = true
                return (true, "{}", nil) // Real Rust host returns {}!
            case "pull_request_timeline":
                var comments: [[String: Any]] = [
                    ["id": "host-c1", "author": ["login": "alice"], "body": "Initial comment", "createdAt": "2026-12-20T08:00:00Z"],
                ]
                if replyAddedBox.value {
                    comments.append(["id": "host-c2", "author": ["login": "jun"], "body": "Fixed in latest push", "createdAt": "2026-12-20T09:05:00Z"])
                }
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "pullRequestTimeline": [
                        "reviewThreads": [[
                            "id": "rt-1",
                            "path": "Sources/Foo.swift",
                            "line": 42,
                            "side": "right",
                            "isResolved": threadResolvedBox.value,
                            "comments": comments,
                        ]],
                    ],
                ]), nil)
            default:
                return (true, "{}", nil)
            }
        }

        let target = GoatPullRequestTarget(environmentId: Self.hubEnvID, projectId: "proj-goat", repository: "goat-si/goat", number: 99, host: "github.com")

        // 1. Removing ONE label (`ios`) must preserve `bug`, NOT wipe all labels!
        let remaining = try await stack.gated.setPullRequestLabels(target: target, labels: ["ios"], applied: false)
        XCTAssertEqual(remaining.map(\.name), ["bug"], "Removing one label must preserve remaining applied labels from host")

        // Adding ONE label (`docs`) must preserve `bug` AND include `docs`!
        let afterAdd = try await stack.gated.setPullRequestLabels(target: target, labels: ["docs"], applied: true)
        XCTAssertEqual(Set(afterAdd.map(\.name)), Set(["bug", "docs"]))

        // When `PullRequestSummary.labels` is omitted (`skip_serializing_if = "Option::is_none"`),
        // `setPullRequestLabels` must fall back to `pull_request_label_candidates` and preserve `bug`.
        omitSummaryLabelsBox.value = true
        let afterOmittedRemove = try await stack.gated.setPullRequestLabels(target: target, labels: ["docs"], applied: false)
        XCTAssertEqual(afterOmittedRemove.map(\.name), ["bug"])

        // 2. Resolving thread when host returns {} must preserve comments, path, and line!
        let resolvedThread = try await stack.gated.setPullRequestThreadResolution(target: target, threadID: "rt-1", resolved: true)
        XCTAssertTrue(resolvedThread.isResolved)
        XCTAssertEqual(resolvedThread.path, "Sources/Foo.swift")
        XCTAssertEqual(resolvedThread.line, 42)
        XCTAssertEqual(resolvedThread.comments.map(\.id), ["host-c1"], "Resolving thread must NOT wipe existing comments")

        // 3. Replying when host returns {} must return the real host comment ID (`host-c2`), NOT a random UUID!
        let reply = try await stack.gated.replyToPullRequestThread(target: target, threadID: "rt-1", body: "Fixed in latest push")
        XCTAssertEqual(reply.id, "host-c2")
        XCTAssertEqual(reply.authorLogin, "jun")
        XCTAssertEqual(reply.body, "Fixed in latest push")
    }

    // MARK: - P1-22: pull_request_capabilities & disabling unsupported stubs

    func testP1_22_CapabilitiesFetchedFromHostAndUnsupportedStubsDisabled() async throws {
        let stack = try await Self.makeLiveStack()
        defer { _ = stack.bootstrap; try? FileManager.default.removeItem(at: stack.tempDir) }

        stack.bridge.rpcResponder = { method, _ in
            switch method {
            case "pull_request_get":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "pullRequestDetail": [
                        "summary": [
                            "repository": "goat-si/goat",
                            "number": 55,
                            "host": "github.com",
                            "title": "PR #55",
                            "url": "https://github.com/goat-si/goat/pull/55",
                            "state": "open",
                            "headBranch": "feat",
                            "baseBranch": "main",
                        ],
                        "headSha": "abc123",
                        "body": "Body",
                    ],
                ]), nil)
            case "pull_request_capabilities":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "pullRequestCapabilities": [
                        "capabilities": [
                            "diff": true,
                            "comment": true,
                            "actions": ["merge", "close", "approve-workflows"],
                            "mergeMethods": ["squash"],
                            "deleteBranch": true,
                            "updateMethods": ["rebase"],
                            "search": true,
                            "reactions": true,
                            "viewedFiles": "sync",
                            "review": [
                                "inlineComment": true,
                                "reply": true,
                                "resolve": true,
                                "verdicts": ["comment", "approve"],
                            ],
                            "reviewers": [
                                "request": true,
                                "listCandidates": true,
                                "searchCandidates": false,
                            ],
                            "edit": [
                                "changeRequest": true,
                                "comment": true,
                                "maintainerEdits": false,
                            ],
                            "stacks": true,
                            "stackActions": true,
                            "labels": true,
                            "mentions": true,
                            "referenceSigils": ["#"],
                        ],
                        "viewerPermissions": [
                            "actions": ["merge", "approve-workflows"],
                            "comment": true,
                            "resolve": false,
                            "verdicts": ["comment"],
                            "requestReviewers": false,
                            "updateMethods": ["rebase"],
                            "labels": false,
                            "editChangeRequest": false,
                            "maintainerEdits": false,
                        ],
                        "autoMergeEnabled": true,
                        "autoMergeMethod": "squash",
                        "workflowApprovalsRequired": 2,
                    ],
                ]), nil)
            default:
                return (true, "{}", nil)
            }
        }

        let target = GoatPullRequestTarget(environmentId: Self.hubEnvID, projectId: "proj-goat", repository: "goat-si/goat", number: 55, host: "github.com")
        let detail = try await stack.gated.loadPullRequestDetailV2(target: target)

        // Must actually invoke `pull_request_capabilities`!
        XCTAssertTrue(
            stack.bridge.recordedRPCs.contains(where: { $0.method == "pull_request_capabilities" }),
            "loadPullRequestDetailV2 must call pull_request_capabilities"
        )
        // Intersected host + viewer permissions:
        XCTAssertEqual(detail.capabilities.allowedMergeMethods, [.squash])
        XCTAssertEqual(detail.capabilities.allowedUpdateMethods, ["rebase"])
        XCTAssertFalse(detail.capabilities.labels, "viewerPermissions.labels = false must disable labels")
        XCTAssertFalse(detail.capabilities.requestReviewers, "viewerPermissions.requestReviewers = false must disable requestReviewers")
        XCTAssertFalse(detail.capabilities.canEditChangeRequest)
        XCTAssertFalse(detail.capabilities.reviewPermissions.canResolve)
        XCTAssertEqual(detail.capabilities.reviewPermissions.verdicts, [.comment])
        XCTAssertTrue(detail.capabilities.canApproveWorkflows)
        XCTAssertEqual(detail.capabilities.waitingWorkflowsCount, 2)
        XCTAssertEqual(detail.autoMergeMethod, .squash)

        // Unsupported mobile WS stubs MUST be disabled on live hosts even if host advertises stackActions!
        XCTAssertFalse(detail.capabilities.supportsStackActions, "Live mobile WS must disable throwing Merge Stack")
        XCTAssertFalse(detail.capabilities.reviewGuidesEnabled, "Live mobile WS must disable unsupported Review Guide tab")
        XCTAssertFalse(detail.capabilities.canGenerateReviewGuide, "Live mobile WS must disable no-op Generate Review Guide")

        // generatePullRequestReviewGuide must fail closed instead of silently no-oping.
        do {
            _ = try await stack.gated.generatePullRequestReviewGuide(target: target)
            XCTFail("Expected generatePullRequestReviewGuide to throw on live host without guide RPC")
        } catch {
            XCTAssertTrue(error.localizedDescription.lowercased().contains("not supported"))
        }
    }

    // MARK: - P1-24: Git canLinkPullRequests + loadThreadReview truncation & vcs_patch errors

    func testP1_24_GitStatusEnablesCanLinkPullRequestsAndReviewPropagatesTruncationAndPatchErrors() async throws {
        let stack = try await Self.makeLiveStack()
        defer { _ = stack.bootstrap; try? FileManager.default.removeItem(at: stack.tempDir) }

        let failPatchBox = Box<Bool>(false)

        stack.bridge.rpcResponder = { method, _ in
            switch method {
            case "git_status":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "gitStatus": ["isRepo": true, "refName": "goat2_ios_tf5_f_prs_git_notes"],
                ]), nil)
            case "vcs_diff":
                let sixtyFiles: [[String: Any]] = (1...60).map { idx in
                    ["path": "Sources/File\(idx).swift", "additions": 1, "deletions": 0]
                }
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "diff": [
                        "files": sixtyFiles,
                        "from": "abc",
                        "to": "def",
                        "truncated": false,
                    ],
                ]), nil)
            case "vcs_patch":
                if failPatchBox.value {
                    return (false, nil, "git diff failed on host")
                }
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "patch": [
                        "patch": "diff --git a/Sources/File1.swift b/Sources/File1.swift\n",
                        "truncated": false,
                    ],
                ]), nil)
            default:
                return (true, "{}", nil)
            }
        }

        let thread = GoatThreadRef(environmentId: Self.hubEnvID, threadId: Self.hubThreadID)

        // 1. Source-control & operate capabilities align with Rust `phone_policy.rs`:
        // - `source-control:write` enables `canWriteSourceControl` / branch management.
        // - `orchestration:operate` enables `canCreateWorktree` / `canWatchPullRequests`.
        // - `canLinkPullRequests` stays `false` (`LinkThreadPullRequest`/`UnlinkThreadPullRequest` are `LocalUiOnly`).
        let status = try await stack.gated.loadThreadGitStatus(thread: thread)
        XCTAssertTrue(status.capabilities.canWriteSourceControl)
        XCTAssertTrue(status.capabilities.canCreateWorktree)
        XCTAssertTrue(status.capabilities.canWatchPullRequests)
        XCTAssertFalse(status.capabilities.canLinkPullRequests, "Link/Unlink PR frames are LocalUiOnly on paired phone sockets")

        // 2. When files > 50 (capped at 50 for vcs_patch), `section.truncated` MUST be true!
        let review = try await stack.gated.loadThreadReview(thread: thread)
        let section = try XCTUnwrap(review.sections.first)
        XCTAssertTrue(section.truncated, "loadThreadReview must mark section.truncated when file count exceeds vcs_patch cap")

        // 3. `vcs_patch` error must propagate instead of being swallowed by `try?`!
        failPatchBox.value = true
        do {
            _ = try await stack.gated.loadThreadReview(thread: thread)
            XCTFail("Expected loadThreadReview to propagate vcs_patch failure")
        } catch {
            XCTAssertTrue(error.localizedDescription.contains("git diff failed"))
        }
    }

    // MARK: - P1-25: Standalone Notes subfolder listing + startWorkFromNote readNote error propagation

    func testP1_25_NotesFeedListsSubfoldersAndStartWorkPropagatesReadNoteError() async throws {
        let stack = try await Self.makeLiveStack()
        defer { _ = stack.bootstrap; try? FileManager.default.removeItem(at: stack.tempDir) }

        let failReadBox = Box<Bool>(false)
        stack.bridge.rpcResponder = { method, paramsJSON in
            let params = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON) ?? [:]
            switch method {
            case "workspace_list_entries":
                let dir = (params["directoryPath"] as? String) ?? ""
                if dir.isEmpty {
                    return (true, LiveGoatCoreClientProjections.encodeJSON([
                        "workspaceListing": [
                            "entries": [
                                ["path": "root.md", "kind": "file"],
                                ["path": "work", "kind": "directory"],
                                ["path": ".hidden", "kind": "directory"],
                            ],
                            "truncated": false,
                        ],
                    ]), nil)
                } else if dir == "work" {
                    return (true, LiveGoatCoreClientProjections.encodeJSON([
                        "workspaceListing": [
                            "entries": [
                                ["path": "work/roadmap.md", "kind": "file"],
                                ["path": "nested", "kind": "directory"],
                            ],
                            "truncated": false,
                        ],
                    ]), nil)
                }
                return (true, LiveGoatCoreClientProjections.encodeJSON(["workspaceListing": ["entries": [], "truncated": false]]), nil)
            case "workspace_read_file":
                if failReadBox.value {
                    return (false, nil, "note file unreadable")
                }
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "workspaceFile": ["contents": "# Roadmap\nShip it", "version": "v1"],
                ]), nil)
            case "start_thread":
                return (true, LiveGoatCoreClientProjections.encodeJSON(["threadId": "thr-work-1"]), nil)
            default:
                return (true, "{}", nil)
            }
        }

        // 1. Subfolders must be listed (1 level deep, excluding `.hidden`) instead of dropped!
        let feed = try await stack.gated.loadNotesFeed(environmentID: Self.hubEnvID)
        XCTAssertEqual(feed.notes.map(\.path), ["root.md", "work/roadmap.md"])
        XCTAssertEqual(feed.notes.last?.folder, "work")

        // 2. `startWorkFromNote` must propagate `readNote` error when no local outbox draft exists!
        GoatNotesOutboxStore.shared.clearAll()
        failReadBox.value = true
        do {
            _ = try await stack.gated.startWorkFromNote(
                environmentID: Self.hubEnvID,
                path: "work/roadmap.md",
                targetEnvironmentID: Self.hubEnvID,
                projectID: "proj-goat",
                modelID: nil,
                clientRequestID: "req-fail-read"
            )
            XCTFail("Expected startWorkFromNote to propagate readNote failure when no outbox draft exists")
        } catch {
            XCTAssertTrue(error.localizedDescription.contains("note file unreadable"))
        }
        XCTAssertFalse(
            stack.bridge.recordedRPCs.contains(where: { $0.method == "start_thread" }),
            "startWorkFromNote must not dispatch start_thread with an empty prompt after readNote failed"
        )

        // When a local outbox draft exists for that note, startWorkFromNote falls back to the draft.
        GoatNotesOutboxStore.shared.upsert(GoatNoteOutboxEntry(
            environmentID: Self.hubEnvID,
            path: "work/roadmap.md",
            body: "# Local Draft Body",
            status: .doing,
            baseRevision: "v1"
        ))
        defer { GoatNotesOutboxStore.shared.clearAll() }
        let ref = try await stack.gated.startWorkFromNote(
            environmentID: Self.hubEnvID,
            path: "work/roadmap.md",
            targetEnvironmentID: Self.hubEnvID,
            projectID: "proj-goat",
            modelID: nil,
            clientRequestID: "req-draft-fallback"
        )
        XCTAssertEqual(ref.threadId, "thr-work-1")
    }

    // MARK: - P1-22 Check Log Loading + P1-21 UI Merge Helpers + P1-24 Read-Only Scope

    func testP1_22_CheckLogWiredThroughGatedAndRoutingClientsWithRemoteMachine() async throws {
        let stack = try await Self.makeLiveStack()
        defer { _ = stack.bootstrap; try? FileManager.default.removeItem(at: stack.tempDir) }

        stack.bridge.rpcResponder = { method, _ in
            guard method == "pull_request_check_log" else { return (true, "{}", nil) }
            return (true, LiveGoatCoreClientProjections.encodeJSON([
                "pullRequestCheckLog": [
                    "log": "Test Suite Passed (0 failures)\n",
                    "detail": "GitHub Actions job #901",
                ],
            ]), nil)
        }

        let target = GoatPullRequestTarget(
            environmentId: Self.remotePeerID,
            projectId: "proj-remote-api",
            repository: "goat-si/remote-api",
            number: 77,
            host: "github.com",
            threadId: Self.remoteThreadID
        )
        let router = PullRequestRoutingClient(underlying: stack.gated)
        let checkLog = try await router.loadPullRequestCheckLog(
            target: target,
            checkURL: "https://github.com/goat-si/remote-api/actions/runs/901"
        )
        XCTAssertEqual(checkLog.log, "Test Suite Passed (0 failures)\n")
        XCTAssertEqual(checkLog.detail, "GitHub Actions job #901")

        let rpc = try XCTUnwrap(stack.bridge.recordedRPCs.last { $0.method == "pull_request_check_log" })
        XCTAssertEqual(rpc.environmentID, Self.hubEnvID)
        let params = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(rpc.paramsJSON))
        XCTAssertEqual(params["cwd"] as? String, "/srv/work/remote-api")
        XCTAssertEqual(params["checkUrl"] as? String, "https://github.com/goat-si/remote-api/actions/runs/901")
        XCTAssertEqual(params["threadId"] as? String, Self.remoteThreadID)
        XCTAssertEqual((params["machine"] as? [String: Any])?["nodeId"] as? String, Self.remotePeerID)
    }

    @MainActor
    func testP1_21_UIReconciliationPreservesCommentsAndSiblingLabels() {
        let existing = ReviewThread(
            id: "rt-1",
            path: "Sources/A.swift",
            line: 12,
            side: .right,
            isResolved: false,
            isOutdated: false,
            comments: [ReviewThreadComment(id: "c1", authorLogin: "alice", body: "Keep me", createdAtMs: 100)],
            commentCount: 1
        )
        let sparseUpdate = ReviewThread(id: "rt-1", path: nil, line: nil, side: .right, isResolved: true, isOutdated: false, comments: [], commentCount: 0)
        let merged = PullRequestDiscussionRouteScreenView.mergeResolvedThread(existing: existing, updated: sparseUpdate)
        XCTAssertTrue(merged.isResolved)
        XCTAssertEqual(merged.path, "Sources/A.swift")
        XCTAssertEqual(merged.line, 12)
        XCTAssertEqual(merged.comments.map(\.id), ["c1"])

        let currentLabels = [
            PullRequestLabelItem(name: "bug", isApplied: true),
            PullRequestLabelItem(name: "ios", isApplied: false),
        ]
        // Defensive guard if a client returns empty applied list after applying `ios`: preserves `bug`.
        let guarded = PullRequestLabelsView.reconciledCandidates(
            current: currentLabels,
            toggledName: "ios",
            nextApplied: true,
            returnedApplied: []
        )
        XCTAssertEqual(guarded.filter(\.isApplied).map(\.name), ["bug", "ios"])

        // Defensive guard if removing 1 of 2 applied labels returns empty `[]`: preserves sibling `bug`.
        let twoApplied = [
            PullRequestLabelItem(name: "bug", isApplied: true),
            PullRequestLabelItem(name: "ios", isApplied: true),
        ]
        let guardedRemoval = PullRequestLabelsView.reconciledCandidates(
            current: twoApplied,
            toggledName: "ios",
            nextApplied: false,
            returnedApplied: []
        )
        XCTAssertEqual(guardedRemoval.filter(\.isApplied).map(\.name), ["bug"])

        // Removing the ONLY applied label with `[]` legitimately clears it.
        let oneApplied = [
            PullRequestLabelItem(name: "bug", isApplied: false),
            PullRequestLabelItem(name: "ios", isApplied: true),
        ]
        let lastRemoval = PullRequestLabelsView.reconciledCandidates(
            current: oneApplied,
            toggledName: "ios",
            nextApplied: false,
            returnedApplied: []
        )
        XCTAssertTrue(lastRemoval.filter(\.isApplied).isEmpty)
    }

    func testP1_24_PhoneScopesDistinguishSourceControlWriteAndOrchestrationOperate() async throws {
        // 1. `orchestration:operate` without `source-control:write`: worktree/watch allowed, git/PR writes denied.
        let operateOnly = try await Self.makeLiveStack(scopes: ["orchestration:read", "orchestration:operate"])
        defer { _ = operateOnly.bootstrap; try? FileManager.default.removeItem(at: operateOnly.tempDir) }
        operateOnly.bridge.rpcResponder = { method, _ in
            switch method {
            case "git_status":
                return (true, LiveGoatCoreClientProjections.encodeJSON(["gitStatus": ["isRepo": true, "refName": "main"]]), nil)
            case "pull_request_get":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "pullRequestDetail": [
                        "summary": ["repository": "goat-si/goat", "number": 1, "host": "github.com", "title": "T", "url": "https://github.com/goat-si/goat/pull/1", "state": "open", "headBranch": "a", "baseBranch": "b"],
                        "headSha": "abc",
                        "body": "",
                    ],
                ]), nil)
            default:
                return (true, "{}", nil)
            }
        }
        let opStatus = try await operateOnly.gated.loadThreadGitStatus(
            thread: GoatThreadRef(environmentId: Self.hubEnvID, threadId: Self.hubThreadID)
        )
        XCTAssertFalse(opStatus.capabilities.canWriteSourceControl)
        XCTAssertTrue(opStatus.capabilities.canCreateWorktree)
        XCTAssertTrue(opStatus.capabilities.canWatchPullRequests)
        XCTAssertFalse(opStatus.capabilities.canLinkPullRequests)

        let opDetail = try await operateOnly.gated.loadPullRequestDetailV2(
            target: GoatPullRequestTarget(environmentId: Self.hubEnvID, projectId: "proj-goat", repository: "goat-si/goat", number: 1, host: "github.com")
        )
        XCTAssertFalse(opDetail.capabilities.canWrite)
        XCTAssertTrue(opDetail.capabilities.canWatch)

        // 2. `source-control:write` without `orchestration:operate`: git/PR writes allowed, worktree/watch denied.
        let scWriteOnly = try await Self.makeLiveStack(scopes: ["orchestration:read", "source-control:write"])
        defer { _ = scWriteOnly.bootstrap; try? FileManager.default.removeItem(at: scWriteOnly.tempDir) }
        scWriteOnly.bridge.rpcResponder = operateOnly.bridge.rpcResponder
        let scStatus = try await scWriteOnly.gated.loadThreadGitStatus(
            thread: GoatThreadRef(environmentId: Self.hubEnvID, threadId: Self.hubThreadID)
        )
        XCTAssertTrue(scStatus.capabilities.canWriteSourceControl)
        XCTAssertFalse(scStatus.capabilities.canCreateWorktree)
        XCTAssertFalse(scStatus.capabilities.canWatchPullRequests)
        XCTAssertFalse(scStatus.capabilities.canLinkPullRequests)

        let scDetail = try await scWriteOnly.gated.loadPullRequestDetailV2(
            target: GoatPullRequestTarget(environmentId: Self.hubEnvID, projectId: "proj-goat", repository: "goat-si/goat", number: 1, host: "github.com")
        )
        XCTAssertTrue(scDetail.capabilities.canWrite)
        XCTAssertFalse(scDetail.capabilities.canWatch)
    }
}
