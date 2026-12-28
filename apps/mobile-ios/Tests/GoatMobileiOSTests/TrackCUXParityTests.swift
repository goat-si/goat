import XCTest
import SwiftUI
@testable import GoatMobileiOSCore

@MainActor
final class TrackCUXParityTests: XCTestCase, ThreadFeedEvidenceRendering {

    // MARK: - 1. acceptAlways capability-driven approval affordance + localization

    func testAcceptAlwaysOfferedOnlyWhenHostAdvertisesItAndNotSingleCall() {
        let withAcceptAlways = ThreadInlineApprovalCard(
            decisionID: "req-1",
            title: "Run a command",
            summary: "git status",
            requiresBiometricApproval: false,
            options: [
                ThreadApprovalOption(decision: .accept, label: "Allow once"),
                ThreadApprovalOption(decision: .acceptAlways, label: "Always allow"),
                ThreadApprovalOption(decision: .decline, label: "Decline"),
            ],
            canRespond: true,
            singleCallOnly: false
        )
        let presentation = ThreadApprovalPresentation.resolve(withAcceptAlways)
        let offered = withAcceptAlways.offeredOptions(fallback: presentation.fallbackOptions)
        XCTAssertEqual(offered.map(\.decision), [.accept, .acceptAlways, .decline])

        let withoutOptions = ThreadInlineApprovalCard(
            decisionID: "req-2",
            title: "Run a command",
            summary: "ls",
            requiresBiometricApproval: false,
            options: [],
            canRespond: true,
            singleCallOnly: false
        )
        let fallback = withoutOptions.offeredOptions(fallback: ThreadApprovalPresentation.resolve(withoutOptions).fallbackOptions)
        XCTAssertFalse(fallback.contains(where: { $0.decision == .acceptAlways }))

        let singleCall = ThreadInlineApprovalCard(
            decisionID: "req-3",
            title: "Run screen cell",
            summary: "click",
            requiresBiometricApproval: false,
            options: [
                ThreadApprovalOption(decision: .accept, label: "Allow once"),
                ThreadApprovalOption(decision: .acceptAlways, label: "Always allow"),
                ThreadApprovalOption(decision: .decline, label: "Decline"),
            ],
            canRespond: true,
            singleCallOnly: true
        )
        let singleCallOffered = singleCall.offeredOptions(fallback: ThreadApprovalPresentation.singleCallOptions)
        XCTAssertEqual(singleCallOffered.map(\.decision), [.accept, .decline])
    }

    func testApprovalOptionLocalizationCoversAcceptAlwaysAndCanonicalLabelsInKorean() {
        let ko = Locale(identifier: "ko")
        XCTAssertEqual(ThreadPendingApprovalCard.localizedOptionLabel("Always allow", locale: ko), "항상 허용")
        XCTAssertEqual(ThreadPendingApprovalCard.localizedOptionLabel("Allow always", locale: ko), "항상 허용")
        XCTAssertEqual(ThreadPendingApprovalCard.localizedOptionLabel("Always allow this session", locale: ko), "이 세션에서 항상 허용")
        XCTAssertEqual(ThreadPendingApprovalCard.localizedOptionLabel("Approve", locale: ko), "승인")
        // Custom rule label stays verbatim
        XCTAssertEqual(ThreadPendingApprovalCard.localizedOptionLabel("Always allow `git status`", locale: ko), "Always allow `git status`")
    }

    func testSnakeCaseAcceptAlwaysParsesFromWireEntry() {
        let entry: [String: Any] = [
            "type": "request.opened",
            "requestId": "req-snake",
            "kind": "approval",
            "summary": "Run command",
            "item": [
                "type": "approval_request",
                "requestId": "req-snake",
                "requestKind": "command",
                "options": [
                    ["decision": "accept", "label": "Allow once"],
                    ["decision": "accept_always", "label": "Always allow"],
                    ["decision": "decline", "label": "Decline"],
                ],
            ],
        ]
        let card = LiveGoatCoreClientProjections.parseInlineApproval(entry, typeTag: "request.opened")
        XCTAssertEqual(card?.options.map(\.decision), [.accept, .acceptAlways, .decline])
    }

    // MARK: - 2. autoReview badge detection & localization (PHIL-02 silent default)

    func testAutoReviewDecisionParsesOnlyDisplayOutcomesAndIsSilentByDefault() {
        let approved: [String: Any] = [
            "id": "cmd-1",
            "type": "command_execution",
            "nativeItemRef": ["driver": "antigravity", "nativeId": "c1", "strength": "weak", "autoReview": "approved"],
        ]
        let escalated: [String: Any] = [
            "id": "cmd-2",
            "type": "command_execution",
            "nativeItemRef": ["driver": "codex", "nativeId": "c2", "strength": "weak", "autoReview": "escalated"],
        ]
        let denied: [String: Any] = [
            "id": "cmd-3",
            "type": "command_execution",
            "nativeItemRef": ["driver": "antigravity", "nativeId": "c3", "strength": "weak", "autoReview": "denied"],
        ]
        let invalid: [String: Any] = [
            "id": "cmd-4",
            "type": "command_execution",
            "nativeItemRef": ["driver": "antigravity", "nativeId": "c4", "strength": "weak", "autoReview": "auto_approve"],
        ]
        let absent: [String: Any] = ["id": "cmd-5", "type": "command_execution"]

        XCTAssertEqual(ThreadAutoReviewDecision.parse(fromItem: approved), .approved)
        XCTAssertEqual(ThreadAutoReviewDecision.parse(fromItem: escalated), .escalated)
        XCTAssertEqual(ThreadAutoReviewDecision.parse(fromItem: denied), .denied)
        XCTAssertNil(ThreadAutoReviewDecision.parse(fromItem: invalid))
        XCTAssertNil(ThreadAutoReviewDecision.parse(fromItem: absent))

        let ko = Locale(identifier: "ko")
        XCTAssertEqual(ThreadAutoReviewDecision.approved.localizedLabel(locale: ko), "자동 승인")
        XCTAssertEqual(ThreadAutoReviewDecision.denied.localizedLabel(locale: ko), "자동 거부")
        XCTAssertEqual(ThreadAutoReviewDecision.escalated.localizedLabel(locale: ko), "검토 요청")
    }

    func testAutoReviewCardDetectorIsSilentAtDefaultFullAccess() {
        XCTAssertFalse(ThreadAutoReviewCardDetector.isActive(card: ["id": "t1", "runtimeMode": "full-access", "engineRef": ["driver": "codex", "id": "s1"]]))
        XCTAssertFalse(ThreadAutoReviewCardDetector.isActive(card: ["id": "t2", "autoReview": false, "runtimeMode": "auto", "engineRef": ["driver": "codex", "id": "s2"]]))
        // work / codex -> true
        XCTAssertTrue(ThreadAutoReviewCardDetector.isActive(card: [
            "id": "t3",
            "engine": ["providerInstanceId": "work", "runtimeMode": "auto"],
            "engineRef": ["driver": "codex", "id": "s3"],
        ]))
        // work / antigravity -> false
        XCTAssertFalse(ThreadAutoReviewCardDetector.isActive(card: [
            "id": "t3a",
            "engine": ["providerInstanceId": "work", "runtimeMode": "auto"],
            "engineRef": ["driver": "antigravity", "id": "s3a"],
        ]))
        // codex-lab / pi -> false (must NOT substring match providerInstanceId!)
        XCTAssertFalse(ThreadAutoReviewCardDetector.isActive(card: [
            "id": "t3b",
            "engine": ["providerInstanceId": "codex-lab", "runtimeMode": "auto"],
            "engineRef": ["driver": "pi", "id": "s3b"],
        ]))
        // unknown driver -> false even when providerInstanceId contains "codex"
        XCTAssertFalse(ThreadAutoReviewCardDetector.isActive(card: [
            "id": "t3c",
            "engine": ["providerInstanceId": "codex-lab", "runtimeMode": "auto"],
        ]))
        // Provider-list resolved driver takes priority over engineRef.driver
        XCTAssertTrue(ThreadAutoReviewCardDetector.isActive(card: [
            "id": "t3d",
            "engine": ["providerInstanceId": "work", "runtimeMode": "auto"],
            "engineRef": ["driver": "pi", "id": "s3d"],
        ], resolvedDriver: "codex"))
        XCTAssertFalse(ThreadAutoReviewCardDetector.isActive(card: [
            "id": "t3e",
            "engine": ["providerInstanceId": "work", "runtimeMode": "auto"],
            "engineRef": ["driver": "codex", "id": "s3e"],
        ], resolvedDriver: "antigravity"))
        // Explicit host signals always win
        XCTAssertTrue(ThreadAutoReviewCardDetector.isActive(card: ["id": "t4", "autoReview": true]))
        XCTAssertTrue(ThreadAutoReviewCardDetector.isActive(card: ["id": "t5", "approvalsReviewer": "auto_review"]))

        // Thread list lifecycle + header (`isAutoReviewActive`) resolve via machine provider list > engineRef.driver
        let catalog = LiveThreadListCatalogStore()
        _ = catalog.updateProviders(from: [
            "providers": [
                ["instanceId": "work", "driver": "codex"],
                ["instanceId": "work-ag", "driver": "antigravity"],
                ["instanceId": "codex-lab", "driver": "pi"],
            ],
        ], environmentID: "env-1")
        let cases: [(id: String, inst: String, refDriver: String?, expected: Bool)] = [
            ("c-codex", "work", nil, true),
            ("c-ag", "work-ag", nil, false),
            ("c-pi", "codex-lab", "pi", false),
            ("c-unknown", "codex-unknown", nil, false),
            ("c-ref-codex", "custom-inst", "codex", true),
        ]
        for tc in cases {
            var card: [String: Any] = ["id": tc.id, "engine": ["providerInstanceId": tc.inst, "runtimeMode": "auto"]]
            if let refDriver = tc.refDriver { card["engineRef"] = ["driver": refDriver, "id": "s"] }
            let scoped = HostScopedThreadID.format(environmentID: "env-1", threadID: tc.id)
            let mapped = catalog.mappedDriver(forInstanceID: tc.inst, environmentID: "env-1", transportEnvironmentID: "env-1")
            let rec = LiveThreadListCatalogStore.parseLifecycleRecord(
                from: card, transportEnvironmentID: "env-1", rawThreadID: tc.id,
                status: .ready, branch: nil, providerInstanceID: tc.inst, updatedAtMs: 100, resolvedDriver: mapped
            )
            catalog.recordLifecycle(rec, forScopedID: scoped)
            XCTAssertEqual(catalog.isAutoReviewActive(scopedID: scoped), tc.expected, "header \(tc.id)")
            let listLifecycle = catalog.buildThreadListLifecycle(forScopedID: scoped, hasLocalOutboxSend: false, isConnected: true, now: Date())
            XCTAssertEqual(listLifecycle.autoReviewActive, tc.expected, "list \(tc.id)")
        }

        // Late providers frame: card arrives before providers -> false; after providers maps "late-work" -> "codex" -> true
        let lateScoped = HostScopedThreadID.format(environmentID: "env-2", threadID: "c-late")
        let lateCard: [String: Any] = ["id": "c-late", "engine": ["providerInstanceId": "late-work", "runtimeMode": "auto"]]
        let lateRec = LiveThreadListCatalogStore.parseLifecycleRecord(
            from: lateCard, transportEnvironmentID: "env-2", rawThreadID: "c-late",
            status: .ready, branch: nil, providerInstanceID: "late-work", updatedAtMs: 100, resolvedDriver: nil
        )
        catalog.recordLifecycle(lateRec, forScopedID: lateScoped)
        XCTAssertFalse(catalog.isAutoReviewActive(scopedID: lateScoped))
        XCTAssertFalse(catalog.buildThreadListLifecycle(forScopedID: lateScoped, hasLocalOutboxSend: false, isConnected: true, now: Date()).autoReviewActive)
        _ = catalog.updateProviders(from: ["providers": [["instanceId": "late-work", "driver": "codex"]]], environmentID: "env-2")
        XCTAssertTrue(catalog.isAutoReviewActive(scopedID: lateScoped))
        XCTAssertTrue(catalog.buildThreadListLifecycle(forScopedID: lateScoped, hasLocalOutboxSend: false, isConnected: true, now: Date()).autoReviewActive)
    }

    // MARK: - 3. todo_list persistence across updates & normalized step statuses

    func testTodoListNormalizesInProgressAndDoneAndPersistsLatestUpdate() {
        let item: [String: Any] = [
            "id": "todo-1",
            "type": "todo_list",
            "planId": "p1",
            "explanation": "Ship Track C parity",
            "steps": [
                ["id": "s1", "text": "Audit contracts", "status": "done"],
                ["id": "s2", "text": "Build UI", "status": "in_progress"],
                ["id": "s3", "text": "Capture screenshots", "status": "pending"],
            ],
        ]
        let list = ThreadFeedTaskList(item: item)
        XCTAssertEqual(list?.steps.map(\.status), [.completed, .running, .pending])
        XCTAssertEqual(list?.explanation, "Ship Track C parity")

        // Verify feed projection updates an existing todo_list even while running
        var seen: Set<String> = []
        var entries: [ThreadFeedSourceEntry] = []
        let first: [String: Any] = [
            "id": "todo-1",
            "type": "todo_list",
            "steps": [["id": "s1", "text": "Step 1", "status": "running"]],
        ]
        let updated: [String: Any] = [
            "id": "todo-1",
            "type": "todo_list",
            "steps": [
                ["id": "s1", "text": "Step 1", "status": "completed"],
                ["id": "s2", "text": "Step 2", "status": "in_progress"],
            ],
        ]
        let emptyLookup = LiveGoatCoreClientFeedProjection.RequestLookup(
            openedByID: [:], resolvedByID: [:], completedItemByRequestID: [:],
            requestIDByScopedItem: [:], requestIDByRunlessItemID: [:]
        )
        LiveGoatCoreClientFeedProjection.appendCompletedTurnItem(
            first, seq: 1, index: 0, createdAt: nil, updatedAt: nil, fallbackDate: Date(timeIntervalSince1970: 100),
            runID: "r1", threadID: "t1", finishedRunIDs: [], inputAttributionByID: [:],
            inputAttachmentsByID: [:], contextRecordsByInputID: [:], messagesByID: [:],
            requestLookup: emptyLookup, isRunning: true, seenEntryIDs: &seen, entries: &entries
        )
        LiveGoatCoreClientFeedProjection.appendCompletedTurnItem(
            updated, seq: 2, index: 1, createdAt: nil, updatedAt: nil, fallbackDate: Date(timeIntervalSince1970: 105),
            runID: "r1", threadID: "t1", finishedRunIDs: [], inputAttributionByID: [:],
            inputAttachmentsByID: [:], contextRecordsByInputID: [:], messagesByID: [:],
            requestLookup: emptyLookup, isRunning: true, seenEntryIDs: &seen, entries: &entries
        )
        XCTAssertEqual(entries.count, 1)
        if case .activity(let act) = entries.first {
            XCTAssertEqual(act.label, "Plan (1/2)")
            XCTAssertEqual(act.taskList?.steps.count, 2)
            XCTAssertEqual(act.taskList?.steps.map(\.status), [.completed, .running])
        } else {
            XCTFail("Expected todo_list activity entry")
        }

        // Verify shared Rust `metadata.todoList` cache hydration + seq guard
        ThreadProjectedTodoListCache.shared.clearForTests()
        ThreadProjectedTodoListCache.shared.record(projectedTodoJSON: [
            "itemId": "todo-rust",
            "seq": 20,
            "explanation": "From Rust core",
            "steps": [["id": "s1", "text": "Hydrated step", "status": "done"]],
        ])
        ThreadProjectedTodoListCache.shared.record(projectedTodoJSON: [
            "itemId": "todo-rust",
            "seq": 5,
            "steps": [["id": "s1", "text": "Stale older page", "status": "pending"]],
        ])
        let cached = ThreadProjectedTodoListCache.shared.taskList(forItemID: "todo-rust")
        XCTAssertEqual(cached?.steps.first?.text, "Hydrated step")
        XCTAssertEqual(cached?.steps.first?.status, .completed)
    }

    func testRenderTrackCSurfacesLightAndDark() throws {
        let taskList = ThreadFeedTaskList(item: [
            "explanation": "Native mobile Track C parity",
            "steps": [
                ["id": "s1", "text": "Project acceptAlways capability", "status": "completed"],
                ["id": "s2", "text": "Render autoReview monochrome badge", "status": "running"],
                ["id": "s3", "text": "Verify todo_list persistence across reloads", "status": "pending"],
            ],
        ])!
        let cmdActivity = ThreadFeedActivity(
            id: "cmd-auto",
            createdAt: Date(timeIntervalSince1970: 100),
            runID: "r1",
            kind: .commandExecution,
            lifecycle: .completed,
            action: .command,
            label: "Ran cargo test -p goat2-client-core",
            autoReview: .approved
        )
        let todoActivity = ThreadFeedActivity(
            id: "todo-1",
            createdAt: Date(timeIntervalSince1970: 101),
            runID: "r1",
            kind: .proposedPlan,
            lifecycle: .inProgress,
            action: .update,
            label: "Plan (1/3)",
            taskList: taskList
        )
        let approval = ThreadInlineApprovalCard(
            decisionID: "req-track-c",
            title: "Run a command",
            summary: "cargo test --locked -p goat2-client-core",
            requiresBiometricApproval: false,
            options: [
                ThreadApprovalOption(decision: .accept, label: "Allow once"),
                ThreadApprovalOption(decision: .acceptForSession, label: "Always allow this session"),
                ThreadApprovalOption(decision: .acceptAlways, label: "Always allow"),
                ThreadApprovalOption(decision: .decline, label: "Decline"),
            ],
            canRespond: true,
            singleCallOnly: false
        )
        let snapshot = ThreadTasksProgressSnapshot(
            runID: "r1",
            explanation: taskList.explanation,
            steps: taskList.steps,
            completed: 1,
            currentStep: "Render autoReview monochrome badge",
            isLive: true
        )
        try write("ios-track-c-ux-parity") {
            VStack(alignment: .leading, spacing: 14) {
                ThreadCompactTitle(
                    title: "Track C UX Parity",
                    subtitle: "goat · mbp-hub",
                    width: 353,
                    autoReviewActive: true
                )
                ThreadWorkActivityRowView(
                    row: ThreadWorkActivityRow(activity: cmdActivity, isLive: false, standInGroupID: nil, standInLabel: nil),
                    isExpanded: false,
                    isCopied: false,
                    onToggle: {},
                    onCopied: {},
                    onOpenThread: nil
                )
                ThreadWorkActivityRowView(
                    row: ThreadWorkActivityRow(activity: todoActivity, isLive: false, standInGroupID: nil, standInLabel: nil),
                    isExpanded: true,
                    isCopied: false,
                    onToggle: {},
                    onCopied: {},
                    onOpenThread: nil
                )
                ThreadTasksProgressBannerView(snapshot: snapshot, initiallyExpanded: true)
                ThreadPendingApprovalCard(
                    approval: approval,
                    isResponding: false,
                    onRespond: { _ in }
                )
            }
            .padding(16)
        }
    }
}
