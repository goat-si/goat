import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Focused RN 1:1 visual & interaction parity tests for Wave 2B iOS sheets/screens:
/// Pair invite/verification + CloudAccountCard, Home Machines sheet (all/needs-you/offline/search),
/// Decisions inbox/route, MediaStudio empty/library + prompt capsule, Connections/PR routing, and CustomSnooze.
@MainActor
final class Wave2BSheetsParityTests: XCTestCase {
    private let palettes: [(GoatColorPalette, ColorScheme, String)] = [
        (.light, .light, "light"),
        (.dark, .dark, "dark"),
    ]

    private func assertRenders<V: View>(
        _ label: String,
        width: CGFloat = 393,
        minHeight: Int = 120,
        @ViewBuilder content: (GoatColorPalette, ColorScheme) -> V
    ) throws {
        for (palette, scheme, suffix) in palettes {
            let view = content(palette, scheme)
                .frame(width: width, alignment: .topLeading)
                .fixedSize(horizontal: false, vertical: true)
                .environment(\.goatPalette, palette)
                .environment(\.colorScheme, scheme)
            let image = try XCTUnwrap(paritySnapshot(view, scale: 2), "\(label) \(suffix)")
            XCTAssertGreaterThanOrEqual(image.height, minHeight, "\(label) \(suffix) height too small")
        }
    }

    // MARK: - 1. Pair invite & verification sheets + CloudAccountCard

    func testPairInviteAndVerificationSheetsRenderInLightAndDark() async throws {
        let link = "goat2://pair?pen=" + String(repeating: "C", count: 120)
        guard case .route(let route)? = GoatDeepLink.parse(try XCTUnwrap(URL(string: link))) else {
            return XCTFail("Expected pair deep link route")
        }
        let params = try XCTUnwrap(route.pairingParams).values
        let pen = SpyPenPairingService(inviteLabel: "e67wk2tivgq2fit45pnlc5px6i")
        let model = PairingViewModel(
            client: SpyPairingClient(),
            identity: .preview,
            route: AddEnvironmentRoute(settingsParams: params),
            services: PairingServices(
                pen: pen,
                approvalScan: { _ in .notApprovalQR },
                camera: SpyCameraAccess(),
                clipboard: SpyClipboard(),
                hubStore: SpyHubStore(),
                isNetworkOffline: { false }
            )
        )
        model.accountCard = PairingAccountCard.model(for: PreviewCloudAccountClient(snapshot: .signedOut))
        await model.load()

        // Confirm unverified invite state
        XCTAssertEqual(model.incomingLink, .ready(machine: "e67wk2tivgq2fit45pnlc5px6i"))
        XCTAssertFalse(model.accountCardDisabled)
        try assertRenders("pair-confirm-invite", minHeight: 300) { palette, _ in
            AddEnvironmentContent(viewModel: model, onOpenSettings: {})
                .padding(16)
                .background(palette.sheet.color)
        }

        // Verification code waiting-for-approval state disables account sign-in controls only
        model.penView = .code("066687")
        model.confirmedMachine = "4olsy7yp6z2mwbd6kgm4zo7pki"
        XCTAssertTrue(model.penPairingActive)
        XCTAssertTrue(model.accountCardDisabled)
        XCTAssertEqual(PairingCopy.formatCode("066687"), "066 687")
        XCTAssertEqual(
            PairingCopy.codeConfirmHint(machine: model.confirmedMachine),
            "Confirm this 6-digit code matches machine 4olsy7yp6z2mwbd6kgm4zo7pki, then approve in GOAT Desktop."
        )
        model.setCodeVerification("066687")
        XCTAssertEqual(model.codeCheck, .match)
        model.setCodeVerification("123456")
        XCTAssertEqual(model.codeCheck, .mismatch)

        try assertRenders("pair-verification-code", minHeight: 300) { palette, _ in
            AddEnvironmentContent(viewModel: model, onOpenSettings: {})
                .padding(16)
                .background(palette.sheet.color)
        }
    }

    // MARK: - 2. Home Machines sheet (All / Needs you / Offline / Search)

    func testMachinesSheetAllNeedsYouOfflineAndSearchStates() throws {
        let demoMac = FleetMachineSummary(
            environmentId: "env-demo",
            label: "Demo Mac",
            status: .online,
            waitingCount: 2,
            runningCount: 1
        )
        let machines = [demoMac]
        let counts = FleetModel.counts(machines)
        XCTAssertEqual(counts, FleetCounts(total: 1, online: 1, needsYou: 1, offline: 0))

        // All filter shows All machines summary row + Recent + All machines sections
        let allItems = FleetModel.listItems(
            machines,
            query: "",
            filter: .all,
            pinnedIds: [],
            recentIds: ["env-demo"],
            includeAllOption: true
        )
        XCTAssertEqual(allItems.first, .allMachines(total: 1, online: 1))
        XCTAssertTrue(allItems.contains(.section(.recent, count: 1)))
        XCTAssertTrue(allItems.contains(.section(.all, count: 1)))

        // Needs you filter flattens list (no All machines card, no section headers)
        let needsYouItems = FleetModel.listItems(
            machines,
            query: "",
            filter: .needsYou,
            pinnedIds: [],
            recentIds: ["env-demo"],
            includeAllOption: true
        )
        XCTAssertEqual(needsYouItems.count, 1)
        if case .machine(let machine, _, _, _) = needsYouItems[0] {
            XCTAssertEqual(machine.environmentId, "env-demo")
            XCTAssertEqual(FleetRowCopy.metaLabel(machine), "Needs you · 2")
        } else {
            XCTFail("Expected flat machine row under Needs you filter")
        }

        // Offline filter produces empty list -> No matching machines empty state
        let offlineItems = FleetModel.listItems(
            machines,
            query: "",
            filter: .offline,
            pinnedIds: [],
            recentIds: ["env-demo"],
            includeAllOption: true
        )
        XCTAssertTrue(offlineItems.isEmpty)

        // Search filter matches case-insensitively and flattens list
        let searchHits = FleetModel.listItems(
            machines,
            query: "demo",
            filter: .all,
            pinnedIds: [],
            recentIds: ["env-demo"],
            includeAllOption: true
        )
        XCTAssertEqual(searchHits.count, 1)
        let searchMisses = FleetModel.listItems(
            machines,
            query: "nonexistent",
            filter: .all,
            pinnedIds: [],
            recentIds: ["env-demo"],
            includeAllOption: true
        )
        XCTAssertTrue(searchMisses.isEmpty)

        // Headless render of left-aligned top bar, header chips, All list, Needs you list, and Offline empty state
        try assertRenders("machines-sheet-all", minHeight: 350) { palette, _ in
            VStack(spacing: 0) {
                FleetSwitcherTopBar(counts: counts, onClose: {})
                FleetSwitcherHeaderSection(
                    hubPrompt: nil,
                    counts: counts,
                    sheetState: .constant(FleetSwitcherSheetState(query: "", filter: .all)),
                    onPromote: {}
                )
                FleetSwitcherListSection(
                    machines: machines,
                    items: allItems,
                    selectedEnvironmentId: nil,
                    hubEnvironmentId: nil,
                    onSelect: { _ in },
                    onTogglePin: { _ in }
                )
                FleetSwitcherFooter(onPair: {})
            }
            .background(palette.sheet.color)
        }

        try assertRenders("machines-sheet-needs-you", minHeight: 260) { palette, _ in
            VStack(spacing: 0) {
                FleetSwitcherTopBar(counts: counts, onClose: {})
                FleetSwitcherHeaderSection(
                    hubPrompt: nil,
                    counts: counts,
                    sheetState: .constant(FleetSwitcherSheetState(query: "", filter: .needsYou)),
                    onPromote: {}
                )
                FleetSwitcherListSection(
                    machines: machines,
                    items: needsYouItems,
                    selectedEnvironmentId: nil,
                    hubEnvironmentId: nil,
                    onSelect: { _ in },
                    onTogglePin: { _ in }
                )
                FleetSwitcherFooter(onPair: {})
            }
            .background(palette.sheet.color)
        }

        try assertRenders("machines-sheet-offline-empty", minHeight: 240) { palette, _ in
            VStack(spacing: 0) {
                FleetSwitcherTopBar(counts: counts, onClose: {})
                FleetSwitcherEmptyState(hasMachines: true)
                    .padding(.vertical, 48)
                FleetSwitcherFooter(onPair: {})
            }
            .background(palette.sheet.color)
        }
    }

    // MARK: - 3. Decisions open-question screen

    func testDecisionsOpenQuestionScreenRendersInLightAndDark() async throws {
        let openQuestion = DecisionHistoryItem(
            id: "dec-layout",
            title: "Which layout should be used?",
            context: "Which layout should be used?",
            status: .open,
            requiredProfile: "agent",
            pendingQuestions: [
                DecisionHistoryQuestion(
                    id: "q-layout",
                    question: "Which layout should be used?",
                    options: [
                        DecisionHistoryQuestionOption(label: "Compact", description: "Use compact spacing."),
                        DecisionHistoryQuestionOption(label: "Comfortable", description: "Use relaxed spacing."),
                    ]
                ),
            ]
        )
        let humanCheck = DecisionHistoryItem(
            id: "dec-demo",
            title: "check demo\ncwd /workspace/goat-mobile-demo",
            context: "check demo\ncwd /workspace/goat-mobile-demo",
            status: .open,
            requiredProfile: "person",
            humanRequired: true
        )
        XCTAssertEqual(DecisionHistoryRules.statusLine(openQuestion), "Open · Answer as: agent")
        XCTAssertEqual(DecisionHistoryRules.statusLine(humanCheck), "Open · Answer as: person · Human response required")

        let service = PreviewDecisionHistoryService(
            targets: DecisionHistoryTargets(
                hasPairedMachines: true,
                environments: [DecisionHistoryEnvironment(id: "env-demo", label: "Demo Mac")]
            ),
            pagesByEnvironment: [
                "env-demo": DecisionHistoryPage(items: [openQuestion, humanCheck]),
            ]
        )
        let viewModel = DecisionHistoryViewModel(service: service)
        await viewModel.load()

        try assertRenders("decisions-open-question", minHeight: 350) { palette, _ in
            DecisionHistoryContent(viewModel: viewModel)
                .background(palette.sheet.color)
        }
    }

    // MARK: - 4. MediaStudio empty & filtered library + prompt capsule

    func testMediaStudioEmptyLibraryAndPromptCapsuleRenderInLightAndDark() async throws {
        let client = PreviewMediaStudioClient(
            items: [],
            capabilities: MediaStudioPreviewFixtures.sampleCapabilities
        )
        let viewModel = MediaStudioViewModel(environmentId: "env-demo", client: client)
        await viewModel.loadInitial()
        XCTAssertEqual(viewModel.status, MediaStudioLoadStatus.ready)
        XCTAssertTrue(viewModel.items.isEmpty)
        XCTAssertEqual(MediaStudioLogic.starterPrompts, ["Quiet landscape", "Paper sculpture", "Night city"])
        XCTAssertEqual(viewModel.resolvedModel?.displayName, "Codex CLI Image")
        XCTAssertEqual(viewModel.activeRatio, "1:1")
        XCTAssertEqual(viewModel.draft.count, 1)

        try assertRenders("media-studio-empty-library", minHeight: 400) { _, _ in
            MediaStudioScreen(viewModel: viewModel)
                .frame(height: 640)
        }

        viewModel.applyStarterPrompt("Quiet landscape")
        XCTAssertEqual(viewModel.draft.prompt, "Quiet landscape")
        XCTAssertTrue(viewModel.canGenerate)

        viewModel.setFilter(.images)
        XCTAssertTrue(viewModel.isFiltered)
    }

    // MARK: - 5. Connections / Environments sheet + Pull request routing

    func testConnectionsSheetAndPullRequestRoutingRenderInLightAndDark() throws {
        let record = SettingsMachineRecord(
            id: "env-demo",
            label: "Demo Mac",
            hostAddress: "",
            status: .online
        )
        let routing = SettingsPullRequestRoutingPresentation(
            title: SettingsMachineCopy.routingTitle,
            rows: [
                SettingsPullRequestRoutingRow(
                    id: "env-demo",
                    label: "Demo Mac",
                    subtitle: "Saved environment",
                    valueLabel: "Off",
                    expanded: false,
                    accessibilityLabel: "Demo Mac pull request routing",
                    options: SettingsPullRequestRoutingPermission.allCases.map { permission in
                        SettingsPullRequestRoutingOption(
                            id: permission,
                            label: permission.label,
                            detail: permission.detail,
                            selected: permission == .off,
                            enabled: true
                        )
                    }
                ),
            ],
            footer: SettingsMachineCopy.routingFooter
        )

        try assertRenders("connections-default", minHeight: 280) { palette, _ in
            VStack(alignment: .leading, spacing: 20) {
                ConnectionsSheetRow(
                    record: record,
                    expanded: false,
                    onToggle: {},
                    onReconnect: {},
                    onRemove: {}
                )
                .padding(.horizontal, 16)
                .padding(.vertical, 14)
                .background(RNWorkspaceSurfaces.cardAlt(for: palette), in: RoundedRectangle(cornerRadius: 24, style: .continuous))

                ConnectionsPullRequestRoutingSection(
                    routing: routing,
                    toggle: { _ in },
                    select: { _, _ in }
                )
            }
            .padding(20)
            .background(palette.sheet.color)
        }
    }

    // MARK: - 6. CustomSnooze Light/Dark contrast & rendering

    func testCustomSnoozeConfirmButtonContrastAndRenderInLightAndDark() throws {
        for (palette, _, name) in palettes {
            let contrast = palette.primaryForeground.contrastRatio(against: palette.primary)
            XCTAssertGreaterThanOrEqual(
                contrast,
                4.5,
                "CustomSnooze confirm checkmark must meet WCAG AA in \(name) mode"
            )
        }

        try assertRenders("custom-snooze-default", width: 360, minHeight: 240) { _, _ in
            ThreadsCustomSnoozeSheet(onClose: {}, onSnooze: { _ in })
                .frame(height: 324)
        }
    }
}

/// SwiftUI's ImageRenderer does not install AppKit focus bindings. Mount the real fields in
/// an offscreen view hierarchy so the same focus code runs as in the interactive screens.
@MainActor
func paritySnapshot<V: View>(_ content: V, scale: CGFloat) -> CGImage? {
    #if os(macOS)
    let host = NSHostingView(rootView: content)
    let size = host.fittingSize
    guard size.width > 0, size.height > 0 else { return nil }
    let rect = CGRect(origin: .zero, size: size)
    let window = NSWindow(contentRect: rect, styleMask: [.borderless], backing: .buffered, defer: false)
    window.contentView = host
    defer { window.contentView = nil }
    host.frame = rect
    host.layoutSubtreeIfNeeded()
    guard let bitmap = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: Int(ceil(size.width * scale)),
        pixelsHigh: Int(ceil(size.height * scale)), bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true,
        isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0) else { return nil }
    bitmap.size = size
    host.cacheDisplay(in: host.bounds, to: bitmap)
    return bitmap.cgImage
    #else
    let renderer = ImageRenderer(content: content)
    renderer.scale = scale
    return renderer.cgImage
    #endif
}
