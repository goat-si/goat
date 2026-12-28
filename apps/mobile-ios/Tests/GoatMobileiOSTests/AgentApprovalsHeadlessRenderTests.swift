import CoreGraphics
import Foundation
import ImageIO
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Headless SwiftUI `ImageRenderer` render proofs for Settings -> Agent approvals and `human_approval/1` cards
/// in Light, Dark, and Korean. Always verifies non-empty images; writes PNGs when `AGENT_APPROVALS_RENDER_DIR` is set.
@MainActor
final class AgentApprovalsHeadlessRenderTests: XCTestCase {
    private let fixedNow: Int64 = 1_798_513_200_000 // 2026-12-29T03:00:00Z

    private func populatedModel() -> AgentApprovalsModel {
        AgentApprovalsModel(
            loadSnapshot: { .noComputer },
            revokeStandingGrant: { _ in },
            revokeBotAllow: { _ in },
            revokeLease: { _ in },
            undoReceipt: { _ in },
            waitingCount: { 3 },
            openInbox: {},
            activeLeases: [
                ScopedTaskLeaseView(
                    leaseId: "lease-9a41c",
                    planHash: "sha256:4f1c9a0e",
                    targetNodes: ["Mac mini", "Studio"],
                    riskClass: .r3,
                    expiresAtMs: fixedNow + 90_000,
                    signedDisplayFields: [
                        SignedDisplayField(label: "Setting", value: "autoUpdate = on"),
                        SignedDisplayField(label: "Scope", value: "control.update"),
                    ],
                    unverifiedAgentReason: "Applying scheduled security patch across idle peers."
                ),
            ],
            receipts: [
                ApprovalReceiptView(
                    receiptId: "rcpt-1",
                    targetNode: "Mac mini",
                    decidedAtMs: fixedNow - 60_000,
                    status: .accepted,
                    signedDisplayFields: [SignedDisplayField(label: "Setting", value: "autoUpdate = on")],
                    undo: .available
                ),
                ApprovalReceiptView(
                    receiptId: "rcpt-2",
                    targetNode: "Server",
                    decidedAtMs: fixedNow - 180_000,
                    status: .unknownOutcome,
                    signedDisplayFields: [SignedDisplayField(label: "Action", value: "restart")]
                ),
            ],
            initialStanding: [
                StandingPermissionView(
                    grantId: "g1",
                    app: "Gmail",
                    account: "me@example.com",
                    action: "send_email",
                    target: "team@example.com",
                    createdAtMs: fixedNow - 86_400_000,
                    canRevoke: true
                ),
                StandingPermissionView(
                    grantId: "bot-allow-1",
                    app: "Gmail",
                    account: "me@example.com",
                    action: "search_mail",
                    bot: "Reviewer",
                    revokeKind: .botReadOnlyAllow,
                    canRevoke: true
                ),
            ]
        )
    }

    private func sampleHumanApproval() -> GoatBotApproval {
        GoatBotApproval(
            requestID: "req-ucp-1",
            threadTitle: "Fleet upgrade",
            requestKind: .command,
            appName: "Host control",
            mayOfferSession: false,
            humanApproval: HumanApprovalCardView(
                actionSummary: "Restart goat2-host on mac-studio",
                targetHost: "mac-studio",
                scope: "control.restart",
                riskClass: .r4,
                riskTone: "danger",
                leaseTtlSeconds: 900,
                leaseTtlLabel: "15m",
                safeOrigin: "https://hub.trygoat.ai",
                signedDisplayFields: [
                    SignedDisplayField(label: "Plan hash", value: "sha256:9b20e4"),
                    SignedDisplayField(label: "Authorization", value: "[redacted]"),
                ],
                unverifiedAgentReason: "Restarting after upgrading provider bridge."
            )
        )
    }

    func testRendersAgentApprovalsAndHumanApprovalCardLightDarkAndKorean() throws {
        let outputDir = ProcessInfo.processInfo.environment["AGENT_APPROVALS_RENDER_DIR"]
            .flatMap { $0.isEmpty ? nil : URL(fileURLWithPath: $0, isDirectory: true) }
        if let outputDir {
            try FileManager.default.createDirectory(at: outputDir, withIntermediateDirectories: true)
        }

        let themes: [(String, GoatColorPalette, ColorScheme)] = [
            ("light", .light, .light),
            ("dark", .dark, .dark),
        ]

        for (suffix, palette, scheme) in themes {
            try renderDashboard(
                filename: "ios-headless-agent-approvals-populated-\(suffix).png",
                locale: Locale(identifier: "en"),
                palette: palette,
                scheme: scheme,
                outputDir: outputDir
            )
            try renderApprovalCard(
                filename: "ios-headless-human-approval-card-\(suffix).png",
                locale: Locale(identifier: "en"),
                palette: palette,
                scheme: scheme,
                outputDir: outputDir
            )
        }

        try renderDashboard(
            filename: "ios-headless-agent-approvals-populated-ko-dark.png",
            locale: Locale(identifier: "ko"),
            palette: .dark,
            scheme: .dark,
            outputDir: outputDir
        )
    }

    private func renderDashboard(
        filename: String,
        locale: Locale,
        palette: GoatColorPalette,
        scheme: ColorScheme,
        outputDir: URL?
    ) throws {
        let text = AgentApprovalsText(locale: locale)
        let view = VStack(spacing: 0) {
            HStack {
                Text(text.title)
                    .goatScaledFont(size: 17, weight: .semibold)
                    .foregroundStyle(palette.foreground.color)
                Spacer()
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 12)
            .background(palette.screen.color)
            Rectangle()
                .fill(palette.hairlineColor)
                .frame(height: GoatTokens.Layout.hairlineWidth)
            SettingsAgentApprovalsContent(model: populatedModel(), nowMs: fixedNow)
        }
        .frame(width: 393, alignment: .topLeading)
        .fixedSize(horizontal: false, vertical: true)
        .background(palette.screen.color)
        .environment(\.goatPalette, palette)
        .environment(\.colorScheme, scheme)
        .environment(\.locale, locale)

        try writeImage(view: view, filename: filename, outputDir: outputDir)
    }

    private func renderApprovalCard(
        filename: String,
        locale: Locale,
        palette: GoatColorPalette,
        scheme: ColorScheme,
        outputDir: URL?
    ) throws {
        let view = VStack(alignment: .leading, spacing: 12) {
            GoatBotApprovalCard(
                approval: sampleHumanApproval(),
                isResponding: false,
                isClosed: false,
                error: nil,
                onRespond: { _ in }
            )
        }
        .padding(.vertical, 16)
        .frame(width: 393, alignment: .topLeading)
        .fixedSize(horizontal: false, vertical: true)
        .background(palette.screen.color)
        .environment(\.goatPalette, palette)
        .environment(\.colorScheme, scheme)
        .environment(\.locale, locale)

        try writeImage(view: view, filename: filename, outputDir: outputDir)
    }

    private func writeImage<V: View>(view: V, filename: String, outputDir: URL?) throws {
        let renderer = ImageRenderer(content: view)
        renderer.scale = 2
        let image = try XCTUnwrap(renderer.cgImage, "ImageRenderer produced no image for \(filename)")
        XCTAssertGreaterThan(image.width, 300, filename)
        XCTAssertGreaterThan(image.height, 200, filename)
        if let outputDir {
            let url = outputDir.appendingPathComponent(filename)
            let destination = try XCTUnwrap(
                CGImageDestinationCreateWithURL(url as CFURL, "public.png" as CFString, 1, nil),
                "Failed to open PNG destination for \(filename)"
            )
            CGImageDestinationAddImage(destination, image, nil)
            XCTAssertTrue(CGImageDestinationFinalize(destination), "Failed to finalize PNG for \(filename)")
        }
    }
}
