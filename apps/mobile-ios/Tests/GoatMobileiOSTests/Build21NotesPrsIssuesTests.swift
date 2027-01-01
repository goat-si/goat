import Foundation
import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class Build21NotesPrsIssuesTests: XCTestCase {
    private static let hubEnvID = "env-b21-hub"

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

        // A refresh that fails does not go on saying that there are no comments. A page that arrives does.
        XCTAssertTrue(detailVM.hasLoadedComments)
        let answers = bridge.rpcResponder
        bridge.rpcResponder = { method, params in method == "issue_get" ? (false, nil, "offline") : answers!(method, params) }
        await detailVM.loadAll()
        XCTAssertNotNil(detailVM.errorMessage)
        XCTAssertFalse(detailVM.hasLoadedComments)
        await detailVM.loadComments(page: 1)
        XCTAssertTrue(detailVM.hasLoadedComments)
        bridge.rpcResponder = answers

        // A comment that was not sent waits for the next visit of its issue, and only there. A sent one does not come back.
        detailVM.draftComment = "On it"
        func nextVisit(_ number: Int) -> ForgeIssueDetailViewModel {
            ForgeIssueDetailViewModel(
                environmentID: Self.hubEnvID, cwd: "/Users/dev/goat",
                issueRef: ForgeIssueRef(host: "github.com", repository: "goat-si/goat", number: number), client: client
            )
        }
        XCTAssertEqual(nextVisit(900).draftComment, "On it")
        XCTAssertEqual(nextVisit(902).draftComment, "")
        let otherPage = nextVisit(900)
        let posted = await detailVM.postComment()
        XCTAssertTrue(posted)
        XCTAssertEqual(otherPage.draftComment, "", "a posted comment is gone from every page")
        let box = UnsentText.box("box")
        box.text = "On it"
        do {
            try await box.send { _ in
                XCTAssertTrue(UnsentText.box("box").isSending, "locked on every page")
                throw CancellationError()
            }
        } catch {}
        XCTAssertEqual(box.text, "On it", "a failed send keeps the words")
        XCTAssertFalse(box.isSending)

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
        XCTAssertFalse(detailVM.hasLoadedComments, "a failed load does not say that there are no comments")
    }
}
