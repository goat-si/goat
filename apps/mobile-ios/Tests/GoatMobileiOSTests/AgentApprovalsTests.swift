import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class AgentApprovalsTests: XCTestCase {
    private let now: Int64 = 1_798_513_200_000

    func testEmptyProjectionIsSilent() {
        let projection = AgentApprovalsCore.projectFromState(
            waitingCount: 0,
            activeLeases: [],
            standing: [],
            receipts: [],
            nowMs: now,
            remoteMachineID: nil,
            supportsLeaseRevoke: false,
            supportsReceiptUndo: false
        )
        XCTAssertTrue(projection.isEmptyActive)
        XCTAssertTrue(projection.activeLeases.isEmpty)
        XCTAssertTrue(projection.standing.isEmpty)
        XCTAssertTrue(projection.receipts.isEmpty)
        XCTAssertEqual(projection.waitingCount, 0)
    }

    func testProjectionExpiresLeasesSortsReceiptsAndEnforcesRemoteReadOnly() {
        let leases = [
            ScopedTaskLeaseView(
                leaseId: "lease-1",
                planHash: "sha256:4f1c",
                targetNodes: ["Mac mini", "Studio"],
                riskClass: .r3,
                expiresAtMs: now + 90_000,
                signedDisplayFields: [SignedDisplayField(label: "Setting", value: "autoUpdate = on")],
                unverifiedAgentReason: "  Rollout \u{202E}desrever  "
            ),
            ScopedTaskLeaseView(
                leaseId: "lease-expired",
                planHash: "sha256:dead",
                targetNodes: ["Laptop"],
                riskClass: .r1,
                expiresAtMs: now
            ),
        ]
        let receipts = [
            ApprovalReceiptView(receiptId: "rcpt-old", targetNode: "Studio", decidedAtMs: now - 9_000_000, status: .unknownOutcome, undo: .available),
            ApprovalReceiptView(receiptId: "rcpt-new", targetNode: "Mac mini", decidedAtMs: now - 60_000, status: .accepted, undo: .available),
        ]
        let standing = [
            StandingPermissionView(grantId: "g1", app: "Gmail", account: "me@example.com", action: "send_email", target: "team@example.com"),
        ]

        let local = AgentApprovalsCore.projectFromState(
            waitingCount: 3,
            activeLeases: leases,
            standing: standing,
            receipts: receipts,
            nowMs: now,
            remoteMachineID: nil,
            supportsLeaseRevoke: true,
            supportsReceiptUndo: true
        )
        XCTAssertEqual(local.waitingCount, 3)
        XCTAssertEqual(local.activeLeases.count, 1)
        XCTAssertEqual(local.activeLeases[0].compactTimeLeft, "1m 30s")
        XCTAssertEqual(local.activeLeases[0].unverifiedAgentReason, "Rollout desrever")
        XCTAssertEqual(local.receipts.map(\.receiptId), ["rcpt-new", "rcpt-old"])
        XCTAssertTrue(local.receipts[0].canUndo)
        XCTAssertFalse(local.receipts[1].canUndo)

        let remote = AgentApprovalsCore.projectFromState(
            waitingCount: 3,
            activeLeases: leases,
            standing: standing,
            receipts: receipts,
            nowMs: now,
            remoteMachineID: "node-b",
            supportsLeaseRevoke: true,
            supportsReceiptUndo: true
        )
        XCTAssertEqual(remote.waitingCount, 0)
        XCTAssertTrue(remote.isRemoteReadOnly)
        XCTAssertTrue(remote.standing.allSatisfy { !$0.canRevoke })
        XCTAssertTrue(remote.activeLeases.allSatisfy { !$0.canRevoke })
        XCTAssertTrue(remote.receipts.allSatisfy { !$0.canUndo })
    }

    func testHumanApprovalCardStrictTrustBoundaryAndRedaction() {
        XCTAssertEqual(
            AgentApprovalsCore.extractSafeOrigin("https://user:pass@hub.trygoat.ai:8443/v1?token=abc#frag"),
            "https://hub.trygoat.ai:8443"
        )
        XCTAssertNil(AgentApprovalsCore.extractSafeOrigin("javascript:alert(1)"))
        XCTAssertNil(AgentApprovalsCore.extractSafeOrigin("file:///etc/passwd"))

        // Unsigned root summary/targetHost/origin must NEVER bleed into signed fields.
        let spoofedRootWire = """
        {
          "kind": "approval",
          "summary": "Agent-authored root summary",
          "targetHost": "spoofed-host",
          "origin": "https://spoofed.example.com",
          "humanApproval": {
            "schema": "human_approval/1",
            "riskClass": "R2",
            "signedDisplayFields": [
              {"label": "Endpoint", "value": "Call (HTTPS://user:pass@api.example.com/v1?token=abc)\\nnext"}
            ]
          }
        }
        """
        let strict = AgentApprovalsCore.projectHumanApprovalCard(wireJSON: spoofedRootWire)
        XCTAssertNotNil(strict)
        XCTAssertEqual(strict?.actionSummary, "")
        XCTAssertNil(strict?.targetHost)
        XCTAssertNil(strict?.safeOrigin)
        XCTAssertEqual(strict?.signedDisplayFields.first?.value, "Call (https://api.example.com)\nnext")

        // Missing explicit schema must be rejected.
        let untyped = AgentApprovalsCore.projectHumanApprovalCard(wireJSON: #"{"humanApproval":{"actionSummary":"No schema"}}"#)
        XCTAssertNil(untyped)
    }

    func testModelRetainsBotAllowWithoutListedConnectorAndHandlesNoComputerAndDuplicates() async {
        let orphanAllow = SettingsConnectorBotReadOnlyAllow(
            botID: "bot-1",
            connectorID: "uninstalled-gmail",
            accountID: "me@example.com",
            toolName: "search_mail"
        )
        let dupConnector = SettingsBotConnector(id: "slack", displayName: "Slack", enabled: true, onboardingState: "connected", health: "healthy")
        let dupBot = SettingsConnectorBot(id: "bot-1", name: "Reviewer", defaultAccess: .readOnly, connectorAccess: [:])
        let snapshot = SettingsBotConnectorsSnapshot.detailed(
            connectors: [dupConnector, dupConnector],
            bots: [dupBot, dupBot],
            grants: [],
            approvals: [],
            builtIns: [],
            catalog: SettingsConnectorCatalog(entries: [], botReadOnlyAllows: [orphanAllow])
        )
        let model = AgentApprovalsModel(
            loadSnapshot: { snapshot },
            revokeStandingGrant: { _ in },
            revokeBotAllow: { _ in }
        )
        await model.refresh()
        XCTAssertEqual(model.standingStatus, .ready)
        XCTAssertEqual(model.standing.count, 1)
        XCTAssertEqual(model.standing[0].app, "uninstalled-gmail")
        XCTAssertEqual(model.standing[0].bot, "Reviewer")

        // .noComputer must surface error state rather than falsely claiming "No active approvals".
        model.apply(.noComputer)
        XCTAssertEqual(model.standingStatus, .error)
    }

    func testModelRevokeAndUndoUntilGone() async {
        var leaseRevokes = 0
        var undoCalls = 0
        let lease = ScopedTaskLeaseView(leaseId: "lease-1", planHash: "sha256:1", targetNodes: ["Studio"], riskClass: .r3, expiresAtMs: now + 60_000)
        let receipt = ApprovalReceiptView(receiptId: "rcpt-1", targetNode: "Studio", decidedAtMs: now - 10_000, status: .accepted, undo: .available)
        let model = AgentApprovalsModel(
            loadSnapshot: { .noComputer },
            revokeStandingGrant: { _ in },
            revokeBotAllow: { _ in },
            revokeLease: { _ in leaseRevokes += 1 },
            undoReceipt: { _ in undoCalls += 1 },
            activeLeases: [lease],
            receipts: [receipt],
            initialStanding: []
        )

        await model.revokeLease("lease-1")
        await model.revokeLease("lease-1")
        XCTAssertEqual(leaseRevokes, 1)
        XCTAssertEqual(model.leaseActions["lease-1"], .pending)

        await model.undoReceipt("rcpt-1")
        await model.undoReceipt("rcpt-1")
        XCTAssertEqual(undoCalls, 1)
        XCTAssertEqual(model.undoActions["rcpt-1"], .pending)

        model.updateReceipts([
            ApprovalReceiptView(receiptId: "rcpt-1", targetNode: "Studio", decidedAtMs: now - 10_000, status: .accepted, undo: .undone),
        ])
        XCTAssertNil(model.undoActions["rcpt-1"])
    }

    func testMatchesSharedRustHumanApprovalGoldenFixture() throws {
        let repoRoot = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
        let fixtureURL = repoRoot.appendingPathComponent("crates/goat2-client-core/tests/fixtures/agent-approvals.json")
        let data = try Data(contentsOf: fixtureURL)
        let root = try XCTUnwrap(try JSONSerialization.jsonObject(with: data) as? [String: Any])
        let cardCases = try XCTUnwrap(root["humanApprovalCards"] as? [[String: Any]])
        for item in cardCases {
            let name = item["name"] as? String ?? "case"
            let wire = try XCTUnwrap(item["wire"] as? [String: Any])
            let projected = AgentApprovalsCore.projectHumanApprovalCard(wireObject: wire)
            if item["expect"] is NSNull {
                XCTAssertNil(projected, name)
            } else {
                let expect = try XCTUnwrap(item["expect"] as? [String: Any], name)
                XCTAssertEqual(projected?.actionSummary, expect["actionSummary"] as? String, name)
                XCTAssertEqual(projected?.targetHost, expect["targetHost"] as? String, name)
                XCTAssertEqual(projected?.safeOrigin, expect["safeOrigin"] as? String, name)
                XCTAssertEqual(projected?.riskClass?.rawValue, expect["riskClass"] as? String, name)
            }
        }
    }

    func testAgentApprovalsTextTranslatesAcrossSupportedLocales() {
        let en = AgentApprovalsText(locale: Locale(identifier: "en"))
        for code in ["de", "es", "fr", "ja", "ko", "pt-BR", "ru", "zh"] {
            let loc = AgentApprovalsText(locale: Locale(identifier: code))
            XCTAssertNotEqual(loc.title, en.title, "title in \(code)")
            XCTAssertNotEqual(loc.waiting(3), en.waiting(3), "waiting in \(code)")
            XCTAssertNotEqual(loc.riskLabel(.r4), en.riskLabel(.r4), "riskLabel in \(code)")
            XCTAssertNotEqual(loc.timeLeft("1m 30s"), en.timeLeft("1m 30s"), "timeLeft in \(code)")
            XCTAssertNotEqual(loc.onlyBot("Reviewer"), en.onlyBot("Reviewer"), "onlyBot in \(code)")
            XCTAssertNotEqual(loc.statusLabel(.accepted, undo: nil), en.statusLabel(.accepted, undo: nil), "accepted in \(code)")
            XCTAssertNotEqual(loc.undoFailed("Studio"), en.undoFailed("Studio"), "undoFailed in \(code)")
            XCTAssertNotEqual(loc.unknownHint("Studio"), en.unknownHint("Studio"), "unknownHint in \(code)")
            XCTAssertNotEqual(loc.showAll(7), en.showAll(7), "showAll in \(code)")
        }
        let ko = AgentApprovalsText(locale: Locale(identifier: "ko"))
        XCTAssertEqual(ko.revoke, "철회")
        XCTAssertEqual(ko.revoking, "철회 중…")
        XCTAssertEqual(ko.standingTitle, "항상 허용됨")
        XCTAssertEqual(ko.details, "자세히")
    }

    func testStructuredHumanApprovalNeverUsesUntrustedSummaryAsBotCardTitle() {
        let card = HumanApprovalCardView(
            actionSummary: "Restart goat2-host on mac-studio",
            targetHost: "mac-studio",
            scope: "control.restart",
            riskClass: .r4,
            riskTone: "danger"
        )
        let approval = GoatBotApproval(
            requestID: "req-ha-ios-1",
            threadTitle: "",
            requestKind: .command,
            appName: "SPOOFED UNTRUSTED APP NAME",
            detail: "SPOOFED UNTRUSTED DETAIL",
            reason: "SPOOFED UNTRUSTED REASON",
            humanApproval: card
        )
        let presentation = goatBotApprovalPresentation(approval, locale: Locale(identifier: "en"))
        XCTAssertEqual(presentation.title, GoatBotApprovalRequestKind.command.localizedTitle(locale: Locale(identifier: "en")))
        XCTAssertFalse(presentation.title.contains("SPOOFED"))
        XCTAssertFalse(approval.localizedHeading(locale: Locale(identifier: "en")).contains("SPOOFED"))
    }
}
