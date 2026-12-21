import Foundation
import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class Build21NotesPrsIssuesTests: XCTestCase {
    private static let hubEnvID = "env-b21-hub"

    private static var sourcesRoot: URL {
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .appendingPathComponent("Sources", isDirectory: true)
    }

    // MARK: - Live Hub Test Harness

    private struct LiveHarness {
        let client: LiveGoatCoreClient
        let bridge: FakeNativeClientBridge
    }

    private func makeConnectedLiveHub(
        scopes: [String] = ["orchestration:read", "orchestration:operate", "source-control:write"]
    ) async throws -> LiveHarness {
        let fake = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: Self.hubEnvID,
                nodeID: "node-b21-hub",
                displayName: "Build21 Hub",
                remoteNoisePubB64: "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
                relays: ["wss://relay.goat.si"],
                direct: [],
                hostAddress: "wss://relay.goat.si",
                routeKindRaw: ConnectionRouteKind.penRelay.rawValue
            ),
        ])
        let client = LiveGoatCoreClient(
            bridge: fake,
            identity: .preview,
            machineStore: store,
            enableNetworkMonitor: false
        )
        _ = try await client.loadWorkspaceSnapshot()
        let hubSocket = fake.openedSockets.first(where: { $0.nodeID == "node-b21-hub" })?.socketID
            ?? "sock-\(Self.hubEnvID)"
        fake.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: Self.hubEnvID, socketID: hubSocket, state: "connected", detail: nil)],
            hasMore: false
        ))
        await client.waitForDrainIdle()
        fake.emitInboundFrame(
            environmentID: Self.hubEnvID,
            socketID: hubSocket,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "phone_hello",
                "host": ["id": "node-b21-hub", "name": "Build21 Hub"],
                "scopes": scopes,
            ])
        )
        fake.emitInboundFrame(
            environmentID: Self.hubEnvID,
            socketID: hubSocket,
            rawJSON: LiveGoatCoreClientProjections.encodeJSON([
                "type": "projects",
                "projects": [
                    [
                        "id": "proj-goat",
                        "title": "goat",
                        "workspaceRoot": "/Users/dev/goat",
                        "isGitRepository": true,
                        "repositoryIdentity": "github.com/goat-si/goat",
                    ],
                ],
            ])
        )
        await client.waitForDrainIdle()
        return LiveHarness(client: client, bridge: fake)
    }

    // MARK: - 1. U-P0-5: Notes WYSIWYG Formatting & Undo/Redo

    func testNoteMarkdownFormatterCoversAllEightActionsIncludingKoreanAndMultiline() {
        // Heading cycle: plain -> # -> ## -> ### -> plain
        let h1 = NoteMarkdownFormatter.apply(.heading, to: "노트 제목", selection: nil)
        XCTAssertEqual(h1.text, "# 노트 제목")
        let h2 = NoteMarkdownFormatter.apply(.heading, to: h1.text, selection: nil)
        XCTAssertEqual(h2.text, "## 노트 제목")
        let h3 = NoteMarkdownFormatter.apply(.heading, to: h2.text, selection: nil)
        XCTAssertEqual(h3.text, "### 노트 제목")
        let h0 = NoteMarkdownFormatter.apply(.heading, to: h3.text, selection: nil)
        XCTAssertEqual(h0.text, "노트 제목")

        // Bold & toggle off on Korean substring
        let sample = "안녕 세상"
        let start = sample.index(sample.startIndex, offsetBy: 3)
        let end = sample.endIndex
        let bolded = NoteMarkdownFormatter.apply(.bold, to: sample, selection: start..<end)
        XCTAssertEqual(bolded.text, "안녕 **세상**")
        let unbolded = NoteMarkdownFormatter.apply(.bold, to: bolded.text, selection: bolded.selectionRange)
        XCTAssertEqual(unbolded.text, "안녕 세상")

        // Italic
        let ital = NoteMarkdownFormatter.apply(.italic, to: "hello", selection: "hello".startIndex..<"hello".endIndex)
        XCTAssertEqual(ital.text, "*hello*")

        // Code inline vs fenced multiline
        let inlineCode = NoteMarkdownFormatter.apply(.code, to: "foo", selection: "foo".startIndex..<"foo".endIndex)
        XCTAssertEqual(inlineCode.text, "`foo`")
        let multi = "let a = 1\nlet b = 2"
        let fencedCode = NoteMarkdownFormatter.apply(.code, to: multi, selection: multi.startIndex..<multi.endIndex)
        XCTAssertEqual(fencedCode.text, "```\nlet a = 1\nlet b = 2\n```")

        // Checklist, bullet list, numbered list (with toggle off)
        let listBase = "First\nSecond"
        let check = NoteMarkdownFormatter.apply(.checklist, to: listBase, selection: listBase.startIndex..<listBase.endIndex)
        XCTAssertEqual(check.text, "- [ ] First\n- [ ] Second")
        let uncheck = NoteMarkdownFormatter.apply(.checklist, to: check.text, selection: check.text.startIndex..<check.text.endIndex)
        XCTAssertEqual(uncheck.text, listBase)

        let bullets = NoteMarkdownFormatter.apply(.bulletList, to: listBase, selection: listBase.startIndex..<listBase.endIndex)
        XCTAssertEqual(bullets.text, "- First\n- Second")

        let numbered = NoteMarkdownFormatter.apply(.numberedList, to: listBase, selection: listBase.startIndex..<listBase.endIndex)
        XCTAssertEqual(numbered.text, "1. First\n2. Second")
        let unnumbered = NoteMarkdownFormatter.apply(.numberedList, to: numbered.text, selection: numbered.text.startIndex..<numbered.text.endIndex)
        XCTAssertEqual(unnumbered.text, listBase)

        // Link insertion with explicit title & URL
        let linked = NoteMarkdownFormatter.apply(
            .link,
            to: "See ",
            selection: nil,
            linkTitle: "GOAT",
            linkURL: "https://goat.si"
        )
        XCTAssertEqual(linked.text, "See [GOAT](https://goat.si)")
    }

    func testNoteUndoHistorySupportsBoundedUndoRedoAndBranchTruncation() {
        var history = NoteUndoHistory(initialText: "v0", maxEntries: 3)
        XCTAssertFalse(history.canUndo)
        XCTAssertFalse(history.canRedo)

        history.record("v0") // duplicate ignored
        XCTAssertEqual(history.count, 1)

        history.record("v1")
        history.record("v2")
        history.record("v3") // trims v0 because maxEntries == 3
        XCTAssertEqual(history.count, 3)
        XCTAssertEqual(history.undo(), "v2")
        XCTAssertEqual(history.undo(), "v1")
        XCTAssertNil(history.undo())
        XCTAssertTrue(history.canRedo)
        XCTAssertEqual(history.redo(), "v2")

        // Recording a new edit truncates the redo tail ("v3")
        history.record("v2-branch")
        XCTAssertFalse(history.canRedo)
        XCTAssertEqual(history.currentText, "v2-branch")
        XCTAssertEqual(history.undo(), "v2")
    }

    func testNotesWysiwygLocalizationENAndKOAndToolbarWiredInDetailView() throws {
        let en = Locale(identifier: "en_US")
        let ko = Locale(identifier: "ko_KR")
        XCTAssertEqual(NoteWysiwygL10n.undo(locale: en), "Undo")
        XCTAssertEqual(NoteWysiwygL10n.undo(locale: ko), "실행 취소")
        XCTAssertEqual(NoteWysiwygL10n.redo(locale: ko), "다시 실행")
        for action in NoteMarkdownFormatAction.allCases {
            XCTAssertFalse(NoteWysiwygL10n.label(for: action, locale: en).isEmpty)
            XCTAssertFalse(NoteWysiwygL10n.label(for: action, locale: ko).isEmpty)
        }
        let detailSource = try String(
            contentsOf: Self.sourcesRoot.appendingPathComponent("Features/Notes/NoteDetailView.swift"),
            encoding: .utf8
        )
        XCTAssertTrue(detailSource.contains("NoteWysiwygToolbar"))
        XCTAssertTrue(detailSource.contains("NoteUndoHistory"))
    }

    // MARK: - 2. U-P1-2 & U-P2-1: Real supportsStackActions + supportsViewed = true

    func testPullRequestCapabilitiesParsesRealSupportsStackActions() {
        let enabledRoot: [String: Any] = [
            "pullRequestCapabilities": [
                "capabilities": [
                    "diff": true,
                    "comment": true,
                    "actions": ["merge", "close"],
                    "mergeMethods": ["squash"],
                    "stacks": true,
                    "stackActions": true,
                ],
                "viewerPermissions": [
                    "actions": ["merge"],
                    "comment": true,
                    "resolve": true,
                    "verdicts": ["approve"],
                    "requestReviewers": true,
                ],
                "autoMergeEnabled": false,
            ],
        ]
        let enabled = LiveGoatCoreClient.parsePullRequestCapabilities(
            enabledRoot,
            fallbackEntryCanWrite: true,
            scopeCanWrite: true,
            scopeCanWatch: true
        )
        XCTAssertTrue(enabled.capabilities.supportsStackActions)

        // Read-only device scope disables stackActions even when host advertises it.
        let readOnly = LiveGoatCoreClient.parsePullRequestCapabilities(
            enabledRoot,
            fallbackEntryCanWrite: true,
            scopeCanWrite: false,
            scopeCanWatch: true
        )
        XCTAssertFalse(readOnly.capabilities.supportsStackActions)

        // Auto-merge enabled disables stackActions per Rust `pr_writes_stack.rs:38`.
        var autoMergeRoot = enabledRoot
        var inner = enabledRoot["pullRequestCapabilities"] as! [String: Any]
        inner["autoMergeEnabled"] = true
        autoMergeRoot["pullRequestCapabilities"] = inner
        let autoMerge = LiveGoatCoreClient.parsePullRequestCapabilities(
            autoMergeRoot,
            fallbackEntryCanWrite: true,
            scopeCanWrite: true,
            scopeCanWatch: true
        )
        XCTAssertFalse(autoMerge.capabilities.supportsStackActions)
    }

    func testPullRequestFilesSheetDefaultsSupportsViewedTrue() throws {
        let source = try String(
            contentsOf: Self.sourcesRoot.appendingPathComponent("Features/PRs/PullRequestFilesSheetView.swift"),
            encoding: .utf8
        )
        XCTAssertTrue(source.contains("@State private var supportsViewed = true"))
    }

    // MARK: - 3. U-P0-4 & U-P1-2: Live PR Candidate Pickers, Workflow Runs & Deployments RPCs

    func testLiveClientWiresPRCandidatePickersWorkflowRunsAndDeployments() async throws {
        let harness = try await makeConnectedLiveHub()
        let client = harness.client
        let bridge = harness.bridge

        bridge.rpcResponder = { method, _ in
            switch method {
            case "pull_request_assignee_candidates":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "pullRequestAssigneeCandidates": [
                        "candidates": [
                            ["id": "u-1", "login": "alice", "name": "Alice", "avatarUrl": NSNull(), "isAssigned": true],
                            ["id": "u-2", "login": "bob", "name": NSNull(), "avatarUrl": NSNull(), "isAssigned": false],
                        ],
                        "truncated": false,
                    ],
                ]), nil)
            case "pull_request_base_candidates":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "pullRequestBaseCandidates": ["main", "goat2", "release/2.0"],
                ]), nil)
            case "pull_request_milestone_candidates":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "pullRequestMilestoneCandidates": [
                        "candidates": [
                            ["number": 7, "title": "Build 21", "description": "Native parity", "dueOn": "2026-12-31T00:00:00Z", "isCurrent": true],
                        ],
                        "truncated": false,
                    ],
                ]), nil)
            case "pull_request_workflow_runs":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "pullRequestWorkflowRuns": [
                        "runs": [
                            [
                                "id": 9001,
                                "name": "iOS Native CI",
                                "runNumber": 42,
                                "attempt": 1,
                                "status": "in_progress",
                                "conclusion": NSNull(),
                                "event": "pull_request",
                                "url": "https://github.com/goat-si/goat/actions/runs/9001",
                            ],
                        ],
                        "jobs": [
                            ["id": 9002, "name": "swift test", "status": "completed", "conclusion": "success"],
                        ],
                        "truncated": false,
                    ],
                ]), nil)
            case "pull_request_deployments":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "pullRequestDeployments": [
                        "headSha": "abc123def",
                        "deployments": [
                            ["id": 501, "environment": "staging", "state": "success", "environmentUrl": "https://staging.goat.si"],
                        ],
                        "pendingReviews": [
                            [
                                "runId": 9001,
                                "environments": [["id": 88, "name": "production"]],
                                "canApprove": true,
                            ],
                        ],
                        "truncated": false,
                    ],
                ]), nil)
            case "pull_request_get":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "pullRequestDetail": [
                        "summary": [
                            "number": 77,
                            "repository": "goat-si/goat",
                            "title": "PR 77",
                            "state": "open",
                            "headBranch": "feat/b21",
                            "baseBranch": "goat2",
                        ],
                        "body": "Body",
                    ],
                ]), nil)
            default:
                return (true, "{}", nil)
            }
        }

        let target = GoatPullRequestTarget(
            environmentId: Self.hubEnvID,
            projectId: "proj-goat",
            repository: "goat-si/goat",
            number: 77,
            host: "github.com"
        )

        // Assignees candidate read + mutation
        let assignees = try await client.loadPullRequestAssigneeCandidates(target: target, query: "al")
        XCTAssertEqual(assignees.candidates.count, 2)
        XCTAssertTrue(assignees.candidates[0].isAssigned)
        try await client.setPullRequestAssignees(target: target, assignees: ["u-2"], assigned: true)

        // Base candidates read + base update
        let bases = try await client.loadPullRequestBaseCandidates(target: target)
        XCTAssertEqual(bases.branches, ["main", "goat2", "release/2.0"])
        _ = try await client.updatePullRequestBaseBranch(target: target, baseRefName: "goat2")

        // Milestone candidates read + clear milestone (must send JSON null)
        let milestones = try await client.loadPullRequestMilestoneCandidates(target: target, query: "Build")
        XCTAssertEqual(milestones.candidates.first?.number, 7)
        try await client.setPullRequestMilestone(target: target, milestoneNumber: nil)

        // Workflow runs + cancel + rerun failed
        let runs = try await client.loadPullRequestWorkflowRuns(target: target, runID: nil, includeWorkflows: true)
        XCTAssertEqual(runs.runs.first?.id, 9001)
        XCTAssertEqual(runs.jobs.first?.conclusion, "success")
        try await client.cancelPullRequestWorkflowRun(target: target, headSha: "abc123def", runID: 9001)
        try await client.rerunFailedPullRequestChecks(target: target, headSha: "abc123def")

        // Deployments + approve deployment
        let deps = try await client.loadPullRequestDeployments(target: target)
        XCTAssertEqual(deps.headSha, "abc123def")
        XCTAssertEqual(deps.deployments.first?.safeHttpsURL?.absoluteString, "https://staging.goat.si")
        XCTAssertEqual(deps.pendingReviews.first?.environments.first?.id, 88)
        try await client.reviewPullRequestDeployment(
            target: target,
            headSha: "abc123def",
            runID: 9001,
            environmentIDs: [88],
            approve: true,
            message: "Ship it"
        )

        let methods = bridge.recordedRPCs.map(\.method)
        XCTAssertTrue(methods.contains("pull_request_assignee_candidates"))
        XCTAssertTrue(methods.contains("pull_request_set_assignees"))
        XCTAssertTrue(methods.contains("pull_request_base_candidates"))
        XCTAssertTrue(methods.contains("pull_request_update"))
        XCTAssertTrue(methods.contains("pull_request_milestone_candidates"))
        XCTAssertTrue(methods.contains("pull_request_set_milestone"))
        XCTAssertTrue(methods.contains("pull_request_workflow_runs"))
        XCTAssertTrue(methods.contains("pull_request_deployments"))

        let clearMilestoneCall = try XCTUnwrap(bridge.recordedRPCs.first(where: { $0.method == "pull_request_set_milestone" }))
        XCTAssertTrue(clearMilestoneCall.paramsJSON.contains("\"milestone\":null"))

        // Extended tabs appear in PullRequestDetailViewModel when backed by LiveGoatCoreClient
        let coordinator = PullRequestCoordinatorStore(client: client)
        let vm = PullRequestDetailViewModel(target: target, coordinator: coordinator)
        XCTAssertTrue(vm.availableTabs.contains(.workflows))
        XCTAssertTrue(vm.availableTabs.contains(.deployments))
    }

    // MARK: - 4. U-P1-1: Forge Issues RPCs & ViewModels

    func testForgeIssuesSearchDetailCommentsAndWriteFlow() async throws {
        let harness = try await makeConnectedLiveHub()
        let client = harness.client
        let bridge = harness.bridge

        bridge.rpcResponder = { method, paramsJSON in
            let params = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON) ?? [:]
            switch method {
            case "issue_search":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "issueSearch": [
                        "items": [
                            [
                                "host": "github.com",
                                "repository": "goat-si/goat",
                                "number": 321,
                                "url": "https://github.com/goat-si/goat/issues/321",
                                "title": "Fix Korean IME jitter",
                                "state": "open",
                                "stateReason": NSNull(),
                                "commentCount": 2,
                                "author": ["login": "jun", "name": "Jun", "avatarUrl": NSNull()],
                                "labels": [["name": "ios", "color": "1f2937"]],
                                "assignees": [],
                                "updatedAt": "2026-12-21T00:00:00Z",
                            ],
                        ],
                        "hasMore": false,
                        "incomplete": false,
                    ],
                ]), nil)
            case "issue_get":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "issue": [
                        "host": "github.com",
                        "repository": "goat-si/goat",
                        "number": 321,
                        "url": "https://github.com/goat-si/goat/issues/321",
                        "title": "Fix Korean IME jitter",
                        "state": "open",
                        "stateReason": NSNull(),
                        "body": "Steps to reproduce",
                        "commentCount": 1,
                        "author": ["login": "jun", "name": "Jun", "avatarUrl": NSNull()],
                        "labels": [["name": "ios", "color": "1f2937"]],
                        "assignees": [],
                    ],
                ]), nil)
            case "issue_comments":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "issueComments": [
                        "items": [
                            [
                                "id": 1001,
                                "url": "https://github.com/goat-si/goat/issues/321#issuecomment-1001",
                                "body": "Verified on iOS 18",
                                "createdAt": "2026-12-21T01:00:00Z",
                                "author": ["login": "alice", "name": NSNull(), "avatarUrl": NSNull()],
                            ],
                        ],
                        "hasOlder": false,
                        "page": 1,
                    ],
                ]), nil)
            case "issue_write":
                let input = params["input"] as? [String: Any]
                let kind = (input?["kind"] as? String) ?? ""
                switch kind {
                case "capabilities":
                    return (true, LiveGoatCoreClientProjections.encodeJSON([
                        "issueWrite": [
                            "kind": "capabilities",
                            "accountId": "acct-viewer",
                            "create": true,
                            "comment": true,
                            "update": true,
                            "close": true,
                            "reopen": true,
                            "metadata": true,
                        ],
                    ]), nil)
                case "candidates":
                    return (true, LiveGoatCoreClientProjections.encodeJSON([
                        "issueWrite": [
                            "kind": "candidates",
                            "labels": ["bug", "ios"],
                            "assignees": ["jun", "alice"],
                            "truncated": false,
                        ],
                    ]), nil)
                case "create":
                    return (true, LiveGoatCoreClientProjections.encodeJSON([
                        "issueWrite": [
                            "kind": "created",
                            "number": 322,
                            "url": "https://github.com/goat-si/goat/issues/322",
                        ],
                    ]), nil)
                default:
                    return (true, LiveGoatCoreClientProjections.encodeJSON([
                        "issueWrite": ["kind": "applied"],
                    ]), nil)
                }
            default:
                return (true, "{}", nil)
            }
        }

        // List + search + create flow via ViewModel
        let listVM = ForgeIssuesListViewModel(client: client)
        XCTAssertEqual(listVM.projects.count, 1)
        await listVM.load(reset: true)
        XCTAssertEqual(listVM.items.count, 1)
        XCTAssertEqual(listVM.items[0].number, 321)

        await listVM.prepareCreate()
        XCTAssertEqual(listVM.createCapabilities?.accountId, "acct-viewer")
        XCTAssertEqual(listVM.createCandidates?.labels, ["bug", "ios"])
        let created = await listVM.createIssue(title: "New mobile issue", body: "Details", labels: ["ios"], assignees: ["jun"])
        XCTAssertEqual(created?.number, 322)

        // Verify create sent placeholder issue.number == 1 and expectedAccountId
        let createCall = try XCTUnwrap(bridge.recordedRPCs.first(where: { rpc in
            guard rpc.method == "issue_write",
                  let obj = LiveGoatCoreClientProjections.parseJSONObject(rpc.paramsJSON),
                  let input = obj["input"] as? [String: Any] else { return false }
            return (input["kind"] as? String) == "create"
        }))
        let createParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(createCall.paramsJSON))
        XCTAssertEqual(createParams["expectedAccountId"] as? String, "acct-viewer")
        XCTAssertEqual((createParams["issue"] as? [String: Any])?["number"] as? Int, 1)

        // Detail + comments + comment + close flow via ViewModel
        let detailVM = ForgeIssueDetailViewModel(
            environmentID: Self.hubEnvID,
            cwd: "/Users/dev/goat",
            issueRef: ForgeIssueRef(host: "github.com", repository: "goat-si/goat", number: 321),
            client: client
        )
        await detailVM.loadAll()
        XCTAssertEqual(detailVM.detail?.title, "Fix Korean IME jitter")
        XCTAssertEqual(detailVM.comments.count, 1)

        detailVM.draftComment = "Looking into this now"
        let commented = await detailVM.postComment()
        XCTAssertTrue(commented)
        XCTAssertEqual(detailVM.draftComment, "")

        let closed = await detailVM.setState(.closed, reason: .completed)
        XCTAssertTrue(closed)

        // EN / KO localization sanity
        let ko = Locale(identifier: "ko_KR")
        XCTAssertEqual(ForgeIssuesL10n.title(locale: ko), "이슈")
        XCTAssertEqual(ForgeIssuesL10n.newIssue(locale: ko), "새 이슈")
        XCTAssertEqual(ForgeIssuesL10n.stateLabel(.open, locale: ko), "열림")
        XCTAssertEqual(ForgeIssuesL10n.stateLabel(.closed, locale: ko), "닫힘")
    }

    // MARK: - 5. C-Gate R1 P0/P1 Regression Guards

    func testCGateR1TruncatedIssueUpdateNeverOverwritesBodyAndStateReasonValidated() async throws {
        let harness = try await makeConnectedLiveHub()
        let client = harness.client
        let bridge = harness.bridge

        bridge.rpcResponder = { method, paramsJSON in
            let params = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON) ?? [:]
            switch method {
            case "issue_get":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "issue": [
                        "host": "github.com",
                        "repository": "goat-si/goat",
                        "number": 900,
                        "url": "https://github.com/goat-si/goat/issues/900",
                        "title": "Long issue",
                        "state": "open",
                        "stateReason": NSNull(),
                        "body": "Truncated prefix...",
                        "bodyTruncated": true,
                        "commentCount": 0,
                        "author": NSNull(),
                        "labels": [],
                        "assignees": [],
                    ],
                ]), nil)
            case "issue_comments":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "issueComments": ["items": [], "hasOlder": false, "page": 1],
                ]), nil)
            case "issue_write":
                let kind = ((params["input"] as? [String: Any])?["kind"] as? String) ?? ""
                if kind == "capabilities" {
                    return (true, LiveGoatCoreClientProjections.encodeJSON([
                        "issueWrite": [
                            "kind": "capabilities",
                            "accountId": "acct-1",
                            "create": true, "comment": true, "update": true,
                            "close": true, "reopen": true, "metadata": false,
                        ],
                    ]), nil)
                }
                return (true, LiveGoatCoreClientProjections.encodeJSON(["issueWrite": ["kind": "applied"]]), nil)
            default:
                return (true, "{}", nil)
            }
        }

        let detailVM = ForgeIssueDetailViewModel(
            environmentID: Self.hubEnvID,
            cwd: "/Users/dev/goat",
            issueRef: ForgeIssueRef(host: "github.com", repository: "goat-si/goat", number: 900),
            client: client
        )
        await detailVM.loadAll()
        XCTAssertTrue(detailVM.detail?.bodyTruncated == true)

        // Updating title while passing a body must strip `body` so truncated content is NEVER destroyed.
        let updated = await detailVM.update(title: "Renamed long issue", body: "Truncated prefix...")
        XCTAssertTrue(updated)
        let updateCall = try XCTUnwrap(bridge.recordedRPCs.last(where: { rpc in
            guard rpc.method == "issue_write",
                  let obj = LiveGoatCoreClientProjections.parseJSONObject(rpc.paramsJSON),
                  let input = obj["input"] as? [String: Any] else { return false }
            return (input["kind"] as? String) == "update"
        }))
        let updateParams = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(updateCall.paramsJSON))
        let updateInput = try XCTUnwrap(updateParams["input"] as? [String: Any])
        XCTAssertEqual(updateInput["title"] as? String, "Renamed long issue")
        XCTAssertNil(updateInput["body"], "P0: truncated issue update must NEVER transmit body")

        // Invalid state/reason pair must fail closed before sending RPC.
        do {
            try await client.setForgeIssueState(
                environmentID: Self.hubEnvID,
                cwd: "/Users/dev/goat",
                issue: ForgeIssueRef(host: "github.com", repository: "goat-si/goat", number: 900),
                expectedAccountID: "acct-1",
                state: .open,
                stateReason: .completed,
                threadID: nil
            )
            XCTFail("Expected invalid state/reason pair to throw")
        } catch {
            // Expected
        }

        // Repository identity parsing covers SSH SCP, ssh://, and https:// forms.
        let scp = LiveGoatCoreClient.parseRepositoryIdentity("git@github.com:goat-si/goat.git")
        XCTAssertEqual(scp.host, "github.com")
        XCTAssertEqual(scp.repository, "goat-si/goat")
        let sshURL = LiveGoatCoreClient.parseRepositoryIdentity("ssh://git@gitlab.example.com/org/sub/repo.git")
        XCTAssertEqual(sshURL.host, "gitlab.example.com")
        XCTAssertEqual(sshURL.repository, "org/sub/repo")
    }

    func testCGateR1NoteMarkdownFormatterNeverCrashesOnStaleOrMisalignedIndices() {
        let longKorean = "가나다라마바사아자차카타파하"
        let shortKorean = "가나"
        // Index from a longer string passed to a shorter string must clamp safely without trapping.
        let staleRange = longKorean.index(longKorean.startIndex, offsetBy: 5)..<longKorean.endIndex
        let safe = NoteMarkdownFormatter.safeRange(staleRange, in: shortKorean)
        XCTAssertEqual(safe, shortKorean.endIndex..<shortKorean.endIndex)

        // Mid-UTF-8 byte index inside 3-byte Hangul syllable must align safely.
        let midByte = shortKorean.utf8.index(shortKorean.utf8.startIndex, offsetBy: 1)
        let aligned = NoteMarkdownFormatter.safeRange(midByte..<shortKorean.endIndex, in: shortKorean)
        let bolded = NoteMarkdownFormatter.apply(.bold, to: shortKorean, selection: aligned)
        XCTAssertEqual(bolded.text, "**가나**")

        // Out-of-bounds UTF-16 NSRange clamps cleanly.
        let oobRange = NoteMarkdownFormatter.safeUTF16Range(NSRange(location: 99, length: 50), in: shortKorean)
        let linked = NoteMarkdownFormatter.apply(.link, to: shortKorean, selection: oobRange, linkTitle: "홈", linkURL: "https://goat.si")
        XCTAssertEqual(linked.text, "가나[홈](https://goat.si)")

        // Combining mark / CRLF splice boundary must never trap.
        let crlf = "line1\r\nline2"
        let afterCR = crlf.utf8.index(crlf.utf8.startIndex, offsetBy: 6)
        let res = NoteMarkdownFormatter.apply(.italic, to: crlf, selection: afterCR..<afterCR)
        XCTAssertTrue(res.text.contains("**"))

        // P2 #7: CRLF heading & italic toggle on bold (`**word**`)
        let crlfHeading = NoteMarkdownFormatter.apply(.heading, to: crlf, selection: crlf.startIndex..<crlf.endIndex)
        XCTAssertEqual(crlfHeading.text, "# line1\r\n# line2")
        let boldWord = "**word**"
        let italicOnBold = NoteMarkdownFormatter.apply(.italic, to: boldWord, selection: boldWord.startIndex..<boldWord.endIndex)
        XCTAssertEqual(italicOnBold.text, "***word***")
        let backToBold = NoteMarkdownFormatter.apply(.italic, to: italicOnBold.text, selection: italicOnBold.selectionRange)
        XCTAssertEqual(backToBold.text, "**word**")
    }

    func testCGateR2ExpectedAccountForwardingAndWireSanitizationAndCommentErrorPropagation() async throws {
        let harness = try await makeConnectedLiveHub()
        let client = harness.client
        let bridge = harness.bridge

        bridge.rpcResponder = { method, _ in
            switch method {
            case "issue_get":
                return (true, LiveGoatCoreClientProjections.encodeJSON([
                    "issue": [
                        "host": "github.com",
                        "repository": "goat-si/goat",
                        "number": 901,
                        "url": "https://github.com/goat-si/goat/issues/901",
                        "title": "Comment error test",
                        "state": "open",
                        "stateReason": NSNull(),
                        "body": "Body",
                        "commentCount": 1,
                        "author": NSNull(),
                        "labels": [],
                        "assignees": [],
                    ],
                ]), nil)
            case "issue_comments":
                return (false, "", "comments rate limited")
            default:
                return (true, "{}", nil)
            }
        }

        // P1 #1: target.expectedAccountId forwarded to input & pull_request_capabilities
        let routedTarget = GoatPullRequestTarget(
            environmentId: Self.hubEnvID,
            projectId: "proj-goat",
            repository: "goat-si/goat",
            number: 88,
            host: "github.com",
            expectedAccountId: "acct-routed"
        )
        _ = try await client.loadPullRequestAssigneeCandidates(target: routedTarget, query: "al\u{0007}ice")
        _ = try await client.loadPullRequestBaseCandidates(target: routedTarget)
        _ = try await client.loadPullRequestExtendedCapabilities(target: routedTarget)
        _ = try await client.loadPullRequestWorkflowRuns(target: routedTarget, runID: 42, includeWorkflows: true)

        let assigneeCall = try XCTUnwrap(bridge.recordedRPCs.first(where: { $0.method == "pull_request_assignee_candidates" }))
        let assigneeInput = try XCTUnwrap((LiveGoatCoreClientProjections.parseJSONObject(assigneeCall.paramsJSON)?["input"]) as? [String: Any])
        XCTAssertEqual(assigneeInput["expectedAccountId"] as? String, "acct-routed")
        XCTAssertEqual(assigneeInput["query"] as? String, "alice")

        let capsCall = try XCTUnwrap(bridge.recordedRPCs.first(where: { $0.method == "pull_request_capabilities" }))
        XCTAssertEqual(LiveGoatCoreClientProjections.parseJSONObject(capsCall.paramsJSON)?["expectedAccountId"] as? String, "acct-routed")

        // P2 #6: runID + includeWorkflows must omit includeWorkflows when runID is provided
        let runsCall = try XCTUnwrap(bridge.recordedRPCs.first(where: { $0.method == "pull_request_workflow_runs" }))
        let runsObj = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(runsCall.paramsJSON))
        XCTAssertEqual(LiveGoatCoreClientProjections.uint64Value(runsObj["runId"]), 42)
        XCTAssertNil(runsObj["includeWorkflows"])

        // P1 #2: issue_search strips control chars & sanitizes labels
        _ = try await client.searchForgeIssues(
            environmentID: Self.hubEnvID,
            cwd: "/Users/dev/goat",
            input: ForgeIssueSearchInput(state: .open, query: "bug\u{0000} fix", labels: ["  bug  ", "BUG", "bad\u{0007}", ""], assignedToMe: false, page: 1),
            threadID: nil
        )
        let searchCall = try XCTUnwrap(bridge.recordedRPCs.first(where: { $0.method == "issue_search" }))
        let searchInput = try XCTUnwrap((LiveGoatCoreClientProjections.parseJSONObject(searchCall.paramsJSON)?["input"]) as? [String: Any])
        XCTAssertEqual(searchInput["query"] as? String, "bug fix")
        XCTAssertEqual(searchInput["labels"] as? [String], ["bug"])

        // P1 #4: ForgeIssueDetailViewModel surfaces comment load errors instead of swallowing them
        let detailVM = ForgeIssueDetailViewModel(
            environmentID: Self.hubEnvID,
            cwd: "/Users/dev/goat",
            issueRef: ForgeIssueRef(host: "github.com", repository: "goat-si/goat", number: 901),
            client: client
        )
        await detailVM.loadAll()
        XCTAssertNotNil(detailVM.detail)
        XCTAssertNotNil(detailVM.actionErrorMessage, "P1 #4: comment load error must be surfaced, not swallowed")
    }
}
