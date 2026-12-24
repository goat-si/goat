import CoreGraphics
import Foundation
import ImageIO
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Build 21 Lane iOS-21-22A regression & parity suite covering:
/// - U-P0-6: iPad Multi-Window / SceneState isolation, restoration & NSUserActivity handoff
/// - U-P1-7 & U-P2-5: Settings capabilities unblock & HubNodes honest LocalUiOnly refusals (no fake persistence/no-ops)
/// - U-P1-9: Media Studio interactive mask canvas, Library aspect resolution & RGBA PNG alpha export + ViewModel wiring
/// - U-P2-4: Account pending-deletion step-by-step recovery & subscription summary (EN/KO)
/// - U-P2-1: Dynamic Type audit (zero fixed `.font(.system(size:))` across all owned views)
@MainActor
final class Build21IpadSettingsMediaAccountTests: XCTestCase {

    // MARK: - U-P0-6: iPad Multi-Window / SceneState

    func testAdaptiveSceneSnapshotRoundTripsJSONUserActivityAndClampsInspectorFraction() throws {
        let original = AdaptiveSceneSnapshot(
            sceneID: "scene-win-1",
            selectedTab: .threads,
            isSettingsOpen: false,
            selectedThreadID: "env-a::thr-42",
            selectedEnvironmentID: "env-a",
            settingsRouteRawValue: nil,
            sidebarPreferredVisible: false,
            inspectorPreferredVisible: true,
            inspectorFraction: 0.95, // intentionally above max 0.6
            savedAtMs: 1_700_000_000_000
        )
        XCTAssertEqual(original.inspectorFraction, 0.6, accuracy: 0.0001)

        let json = try XCTUnwrap(original.encodedJSON())
        let decoded = try XCTUnwrap(AdaptiveSceneSnapshot.decoded(from: json))
        XCTAssertEqual(decoded, original)
        XCTAssertEqual(decoded.selectedTab, .threads)

        let activity = original.makeUserActivity()
        XCTAssertEqual(activity.activityType, AdaptiveSceneSnapshot.userActivityType)
        let fromActivity = try XCTUnwrap(AdaptiveSceneSnapshot.from(userActivity: activity))
        XCTAssertEqual(fromActivity, original)

        // Malformed or empty JSON fails closed to nil.
        XCTAssertNil(AdaptiveSceneSnapshot.decoded(from: ""))
        XCTAssertNil(AdaptiveSceneSnapshot.decoded(from: "{bad"))
    }

    func testAdaptiveSceneStateStoreIsolatesMultipleWindowsAndRestoresIndependently() {
        let persistence = InMemoryAdaptiveScenePersistence()
        let store = AdaptiveSceneStateStore(persistence: persistence)

        let windowA = store.state(for: "scene-A")
        let windowB = store.state(for: "scene-B")

        windowA.select(tab: .threads)
        windowA.selectThread("env-1::thr-alpha")
        windowA.preferences.sidebarPreferredVisible = false
        store.save(sceneID: "scene-A", selectedEnvironmentID: "env-1")

        windowB.select(tab: .bots)
        windowB.openSettings()
        windowB.preferences.sidebarPreferredVisible = true
        store.save(sceneID: "scene-B", selectedEnvironmentID: "env-2")

        // Mutating Window B must never affect Window A.
        XCTAssertEqual(windowA.selectedTab, .threads)
        XCTAssertEqual(windowA.selectedThreadID, "env-1::thr-alpha")
        XCTAssertFalse(windowA.isSettingsOpen)
        XCTAssertFalse(windowA.preferences.sidebarPreferredVisible)

        // Restoring into a fresh store preserves both scenes independently.
        let restoredStore = AdaptiveSceneStateStore(persistence: persistence)
        let restoredA = restoredStore.state(for: "scene-A")
        let restoredB = restoredStore.state(for: "scene-B")

        XCTAssertEqual(restoredA.selectedTab, .threads)
        XCTAssertEqual(restoredA.selectedThreadID, "env-1::thr-alpha")
        XCTAssertFalse(restoredA.isSettingsOpen)
        XCTAssertFalse(restoredA.preferences.sidebarPreferredVisible)
        XCTAssertEqual(restoredStore.selectedEnvironmentID(for: "scene-A"), "env-1")

        XCTAssertEqual(restoredB.selectedTab, .bots)
        XCTAssertNil(restoredB.selectedThreadID)
        XCTAssertTrue(restoredB.isSettingsOpen)
        XCTAssertTrue(restoredB.preferences.sidebarPreferredVisible)
        XCTAssertEqual(restoredStore.selectedEnvironmentID(for: "scene-B"), "env-2")

        // Spawning a new window snapshot does not mutate source window A.
        let spawned = restoredStore.makeNewWindowSnapshot(
            from: "scene-A",
            targetThreadID: "env-1::thr-beta",
            newSceneID: "scene-C"
        )
        XCTAssertEqual(spawned.sceneID, "scene-C")
        XCTAssertEqual(spawned.selectedThreadID, "env-1::thr-beta")
        XCTAssertEqual(restoredA.selectedThreadID, "env-1::thr-alpha")

        // Removing a closed scene clears only that scene.
        restoredStore.remove(sceneID: "scene-B")
        XCTAssertNil(persistence.load(sceneID: "scene-B"))
        XCTAssertNotNil(persistence.load(sceneID: "scene-A"))

        // Explicit snapshot save persists caller-owned state snapshots accurately.
        let externalSnap = AdaptiveSceneSnapshot(
            sceneID: "scene-external",
            selectedTab: .inbox,
            isSettingsOpen: false,
            selectedThreadID: "env-3::thr-ext",
            selectedEnvironmentID: "env-3",
            sidebarPreferredVisible: false
        )
        restoredStore.save(snapshot: externalSnap)
        XCTAssertEqual(persistence.load(sceneID: "scene-external"), externalSnap)
        XCTAssertEqual(restoredStore.selectedEnvironmentID(for: "scene-external"), "env-3")
    }

    func testPadSceneRestorationCoordinatorRestoresUntouchedRootPreservesDeepLinkAndAppliesHandoff() {
        let workspace = WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview)
        GoatAppDestinations.register(into: workspace.navigator.registry, workspace: workspace)

        let saved = AdaptiveSceneSnapshot(
            sceneID: "pad-1",
            selectedTab: .threads,
            isSettingsOpen: false,
            selectedThreadID: "thr-1",
            selectedEnvironmentID: "studio",
            sidebarPreferredVisible: false
        )
        let restoredVis = PadSceneRestorationCoordinator.restore(snapshot: saved, into: workspace)
        XCTAssertEqual(restoredVis, .detailOnly)
        XCTAssertEqual(workspace.navigator.selectedTab, .threads)
        XCTAssertEqual(workspace.navigator.path.count, 1)

        // Capture round-trip reflects restored state.
        let captured = PadSceneRestorationCoordinator.capture(
            sceneID: "pad-1",
            viewModel: workspace,
            columnVisibility: restoredVis
        )
        XCTAssertEqual(captured.selectedThreadID, "thr-1")
        XCTAssertEqual(captured.selectedEnvironmentID, "studio")
        XCTAssertFalse(captured.sidebarPreferredVisible)

        // When a deep link is already pushed on the navigator, restoration must NOT clobber it.
        let workspaceWithDeepLink = WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview)
        GoatAppDestinations.register(into: workspaceWithDeepLink.navigator.registry, workspace: workspaceWithDeepLink)
        _ = workspaceWithDeepLink.navigator.navigate(
            .thread(.existing(GoatThreadRef(environmentId: "studio", threadId: "thr-deeplink")))
        )
        _ = PadSceneRestorationCoordinator.restore(snapshot: saved, into: workspaceWithDeepLink)
        if case .thread(.existing(let ref)) = workspaceWithDeepLink.navigator.path.last {
            XCTAssertEqual(ref.threadId, "thr-deeplink")
        } else {
            XCTFail("Expected deep-linked thread to remain intact")
        }

        // Explicit NSUserActivity multi-window handoff navigates the newly activated window to the handed-off thread.
        let handoff = AdaptiveSceneSnapshot(
            sceneID: "pad-new-window",
            selectedTab: .threads,
            isSettingsOpen: false,
            selectedThreadID: "thr-handoff",
            selectedEnvironmentID: "studio",
            sidebarPreferredVisible: true
        )
        let handoffVis = PadSceneRestorationCoordinator.applyHandoff(snapshot: handoff, into: workspaceWithDeepLink)
        XCTAssertEqual(handoffVis, WorkspaceSidebarChoice.visible)
        if case .thread(.existing(let ref)) = workspaceWithDeepLink.navigator.path.last {
            XCTAssertEqual(ref.threadId, "thr-handoff")
        } else {
            XCTFail("Expected handoff thread to open in new scene")
        }
    }

    // MARK: - U-P2-5: Dead HubNodes Controls Refuse Honestly & Roll Back

    func testHubNodesAutoJoinAndDisposableRefuseHonestlyWithoutFakeLocalPersistence() async throws {
        let client = UnconfiguredGoatCoreClient()
        let service = LiveSettingsHubNodesService(
            client: client,
            machines: { [SettingsMachineRecord(id: "hub-alpha", label: "Alpha", status: .online)] }
        )

        // setAutoJoinCloudMachines must refuse honestly (no volatile/fake local persistence when host has no phone RPC).
        do {
            try await service.setAutoJoinCloudMachines(hubID: "hub-alpha", enabled: true)
            XCTFail("setAutoJoinCloudMachines must refuse honestly until a canonical host RPC exists")
        } catch {
            XCTAssertTrue(error.localizedDescription.lowercased().contains("desktop"))
        }

        // Snapshot remains cleanly false (no phantom local toggle state).
        let snap = try await service.loadSnapshot(hubID: "hub-alpha", hubLabel: "Alpha", hubConnected: false)
        XCTAssertFalse(snap.autoJoinCloudMachines)

        // ViewModel rolls back optimistic toggle and surfaces the honest error.
        let vm = SettingsHubNodesViewModel(service: service)
        await vm.load()
        await vm.setAutoJoinCloudMachines(true)
        XCTAssertEqual(vm.snapshot?.autoJoinCloudMachines, false)
        XCTAssertTrue(vm.actionError?.lowercased().contains("desktop") == true)

        // setAttachDisposableMachines must NOT be a silent no-op; it must throw honestly.
        do {
            try await service.setAttachDisposableMachines(hubID: "hub-alpha", enabled: true)
            XCTFail("setAttachDisposableMachines must refuse honestly instead of silently no-oping")
        } catch {
            XCTAssertTrue(error.localizedDescription.lowercased().contains("desktop"))
        }
    }

    // MARK: - U-P1-7: Settings Capabilities & ProjectOverview Draft Clearing

    func testProjectOverviewClearsMatchingProjectComposerDraftsWithoutAffectingOthers() async throws {
        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("goat-proj-drafts-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tempDir) }

        let draftStore = ComposerDraftStore(
            fileURL: tempDir.appendingPathComponent("drafts.json"),
            scheduler: { _, work in work() },
            backgroundIO: false
        )
        let projKey = ComposerDraftStore.key(environmentID: "env-studio", threadID: "project:proj-1")
        let otherKey = ComposerDraftStore.key(environmentID: "env-studio", threadID: "project:proj-2")
        draftStore.setDraft("unsent draft for deleted project", attachments: [], for: projKey)
        draftStore.setDraft("keep this draft", attachments: [], for: otherKey)

        let live = LiveGoatCoreClient(bridge: FakeNativeClientBridge(), identity: .dev)
        try await live.clearProjectOverviewComposerDrafts(
            environmentID: "env-studio",
            projectID: "proj-1",
            draftStore: draftStore
        )

        XCTAssertNil(draftStore.draft(for: projKey))
        XCTAssertEqual(draftStore.draft(for: otherKey)?.text, "keep this draft")
    }

    func testServerControlsPreviewRemovesCuaAllowedAppAndLiveRefusesLocalUiOnly() async throws {
        let previewCache = ServerControlsConfirmedCache()
        previewCache.set(ServerControlsSettings(cuaAllowedApps: ["Safari", "Xcode"]), for: "studio", hydrated: true)
        let previewSvc = LiveSettingsServerControlsService(
            client: PreviewGoatCoreClient(),
            machines: { [SettingsMachineRecord(id: "studio", label: "Mac Studio", status: .online)] },
            cache: previewCache
        )
        let remaining = try await previewSvc.removeComputerUseAllowedApp(environmentID: "studio", app: "Safari")
        XCTAssertEqual(remaining, ["Xcode"])

        // LiveGoatCoreClient directly enforces the LocalUiOnly desktop-only refusal without spamming RPCs.
        let bridge = FakeNativeClientBridge()
        let liveClient = LiveGoatCoreClient(bridge: bridge, identity: .dev)
        let liveSvc = LiveSettingsServerControlsService(
            client: liveClient,
            machines: { [SettingsMachineRecord(id: "m1", label: "Studio", status: .online)] }
        )
        do {
            _ = try await liveSvc.removeComputerUseAllowedApp(environmentID: "m1", app: "Safari")
            XCTFail("Expected live LocalUiOnly refusal")
        } catch {
            XCTAssertTrue(error.localizedDescription.lowercased().contains("desktop"))
        }

        // Unconfigured client also fails closed.
        let unconfiguredSvc = LiveSettingsServerControlsService(
            client: UnconfiguredGoatCoreClient(),
            machines: { [SettingsMachineRecord(id: "m1", label: "Studio", status: .online)] }
        )
        do {
            _ = try await unconfiguredSvc.removeComputerUseAllowedApp(environmentID: "m1", app: "Safari")
            XCTFail("Expected unconfigured client to throw")
        } catch {}
    }

    // MARK: - U-P1-9: Media Studio Interactive Mask Canvas & RGBA PNG Export

    func testMediaMaskCanvasExportsTransparentBrushedAndOpaqueErasedPixelsAndWiresIntoDraft() async throws {
        let model = MediaMaskCanvasModel()
        XCTAssertFalse(model.hasPaintedMask)
        XCTAssertFalse(model.canUndo)

        // Brush asymmetric top region (y = 0.15) on a non-square 160x90 image to prove Y-orientation
        // matches SwiftUI top-left coordinates (no vertical flip) and non-square aspect aligns cleanly.
        model.tool = .brush
        model.brushSize = .large
        model.beginStroke(at: CGPoint(x: 0.25, y: 0.15))
        model.appendPoint(CGPoint(x: 0.75, y: 0.15))
        model.endStroke()

        XCTAssertTrue(model.hasPaintedMask)
        XCTAssertTrue(model.canUndo)

        let brushedPNG = try XCTUnwrap(model.exportMaskPNG(pixelSize: CGSize(width: 160, height: 90)))
        XCTAssertEqual(Array(brushedPNG.prefix(4)), [0x89, 0x50, 0x4E, 0x47])
        // Top brushed pixel (x = 80, y = 14) -> alpha == 0 (editable); symmetric bottom (x = 80, y = 76) untouched -> alpha == 255!
        XCTAssertEqual(try alphaAtPixel(pngData: brushedPNG, x: 80, y: 14), 0)
        XCTAssertEqual(try alphaAtPixel(pngData: brushedPNG, x: 80, y: 76), 255)

        // Erase top region (y = 0.15) -> alpha restored to 255.
        model.tool = .eraser
        model.brushSize = .large
        model.beginStroke(at: CGPoint(x: 0.25, y: 0.15))
        model.appendPoint(CGPoint(x: 0.75, y: 0.15))
        model.endStroke()

        let erasedPNG = try XCTUnwrap(model.exportMaskPNG(pixelSize: CGSize(width: 160, height: 90)))
        XCTAssertEqual(try alphaAtPixel(pngData: erasedPNG, x: 80, y: 14), 255)

        // Undo eraser -> top pixel is transparent again; Redo -> opaque again; Clear -> empty.
        model.undo()
        let undonePNG = try XCTUnwrap(model.exportMaskPNG(pixelSize: CGSize(width: 160, height: 90)))
        XCTAssertEqual(try alphaAtPixel(pngData: undonePNG, x: 80, y: 14), 0)

        model.redo()
        XCTAssertTrue(model.canUndo)
        model.clear()
        XCTAssertFalse(model.hasPaintedMask)
        XCTAssertFalse(model.canClear)

        // Source pixel size resolution for Library items without inline previewImageData (16:9 widescreen).
        let widescreenRef = MediaStudioReference(path: ".goat/media/wide.png", previewUrl: "/api/media-gen/file/wide", itemId: "wide-1")
        let widescreenItem = MediaLibraryItem(
            id: "wide-1", kind: .image, operation: .generateImage, prompt: "Wide",
            provider: "openai", model: "gpt-image-1", aspectRatio: "16:9",
            width: 1536, height: 864, durationMs: nil, saved: false,
            createdAtMs: 1_000, fileName: "wide.png", inputPath: ".goat/media/wide.png",
            url: "/api/media-gen/file/wide", thumbUrl: nil, urlsExpireAtMs: nil,
            sourceItemId: nil, previewImageData: nil
        )
        XCTAssertEqual(
            MediaStudioMaskCanvasSheet.resolveSourcePixelSize(reference: widescreenRef, libraryItem: widescreenItem),
            CGSize(width: 1536, height: 864)
        )

        // ViewModel gating: canEditMask requires resolvedModel.supportsMask == true, and removing primary ref clears mask.
        let maskModel = MediaModelCapability(
            provider: "openai", modelId: "gpt-image-1", displayName: "GPT Image 1",
            routeKind: .byok, configured: true, operations: [.editImage],
            aspectRatios: ["1:1"], resolutions: [], durationsSeconds: [],
            maxReferenceImages: 4, supportsFirstFrame: false, supportsMask: true,
            supportsAudio: false, r2vMaxResolution: nil
        )
        let noMaskModel = MediaModelCapability(
            provider: "google", modelId: "imagen-edit", displayName: "Imagen Edit",
            routeKind: .byok, configured: true, operations: [.editImage],
            aspectRatios: ["1:1"], resolutions: [], durationsSeconds: [],
            maxReferenceImages: 4, supportsFirstFrame: false, supportsMask: false,
            supportsAudio: false, r2vMaxResolution: nil
        )
        let caps = MediaCapabilitiesResponse(
            models: [maskModel, noMaskModel],
            providers: [
                MediaProviderStatus(provider: "openai", displayName: "OpenAI", routeKind: .byok, enabled: true, detected: true, hasStoredKey: true, cliAuth: nil),
                MediaProviderStatus(provider: "google", displayName: "Google", routeKind: .byok, enabled: true, detected: true, hasStoredKey: true, cliAuth: nil),
            ]
        )
        let client = PreviewMediaStudioClient(capabilities: caps)
        let vm = MediaStudioViewModel(environmentId: "env-studio", client: client)
        await vm.loadCapabilities(force: true)
        vm.draft.mode = .edit
        vm.draft.prompt = "Replace the sky with aurora"
        vm.draft.references = [
            MediaStudioReference(path: ".goat/media/src-0.png"),
            MediaStudioReference(path: ".goat/media/src-1.png"),
        ]

        // Non-mask model disables canEditMask.
        vm.draft.provider = "google"
        vm.draft.modelId = "imagen-edit"
        XCTAssertFalse(vm.canEditMask)

        // Mask-capable model enables canEditMask.
        vm.draft.provider = "openai"
        vm.draft.modelId = "gpt-image-1"
        XCTAssertTrue(vm.canEditMask)

        let uploaded = await vm.applyMaskPNG(brushedPNG)
        XCTAssertTrue(uploaded)
        let maskPath = try XCTUnwrap(vm.draft.maskPath)
        XCTAssertTrue(maskPath.hasSuffix(".png"))

        let built = MediaStudioLogic.buildRequest(draft: vm.draft, model: maskModel)
        if case .ok(.editImage(let args), _) = built {
            XCTAssertEqual(args.maskPath, maskPath)
        } else {
            XCTFail("Expected editImage request with maskPath, got \(built)")
        }

        // Removing primary reference (index 0) must clear mask even though a second reference remains!
        vm.removeReference(at: 0)
        XCTAssertEqual(vm.draft.references.count, 1)
        XCTAssertNil(vm.draft.maskPath)
        XCTAssertNil(vm.maskPreviewData)
    }

    // MARK: - U-P2-4: Account Pending Deletion Recovery & Subscription Summary

    func testAccountPenResponseAndViewModelSurfacePendingDeletionStepsClearStaleStateAndParseBilling() async throws {
        let pendingRaw: [String: Any] = [
            "authenticated": false,
            "meshBound": true,
            "deletionPending": true,
            "inFlightDeletion": false,
            "pendingDeletionEmail": "ada@trygoat.ai",
            "pendingDeletionAccountId": "acct_9876543210",
            "deletionError": "Relay token revocation timed out",
            "deletionSteps": [
                ["step": "revoke_sessions", "status": "done"],
                ["step": "revoke_relay", "status": "failed", "detail": "Timeout"],
            ],
        ]
        let parsedPending = try SettingsAccountPenResponse.status(pendingRaw)
        XCTAssertTrue(parsedPending.deletionPending)
        XCTAssertEqual(parsedPending.pendingDeletionSteps.count, 2)
        XCTAssertEqual(parsedPending.pendingDeletionSteps[1].status, "failed")
        XCTAssertEqual(parsedPending.pendingDeletionError, "Relay token revocation timed out")

        let stubService = MutableStubAccountService(status: parsedPending)
        let pendingVM = SettingsAccountViewModel(
            machine: SettingsMachineRecord(id: "m1", label: "Studio", status: .online),
            service: stubService,
            copier: StubCopier(),
            onOpen: { _ in }
        )
        await pendingVM.load()
        XCTAssertTrue(pendingVM.showsPendingDeletion)
        XCTAssertEqual(pendingVM.pendingDeletionEmail, "ada@trygoat.ai")
        XCTAssertEqual(pendingVM.pendingDeletionMaskedAccountID, "acct_••••3210")
        XCTAssertEqual(pendingVM.pendingDeletionSteps.count, 2)
        XCTAssertEqual(pendingVM.pendingDeletionError, "Relay token revocation timed out")

        // When host settles to non-pending signed-out state, stale recorded in-flight/error state clears on refresh.
        pendingVM.recordDeletionProgress(
            steps: [SettingsAccountStep(step: "revoke_relay", status: "running", detail: nil)],
            inFlight: true,
            error: "Still finishing"
        )
        stubService.status = SettingsAccountStatus(
            authenticated: false, account: nil, earlyAccessTier: nil, meshBound: false,
            deletionPending: false, pendingDeletionEmail: nil, pendingDeletionAccountID: nil,
            deletionHold: true, activeRunsCount: 0
        )
        await pendingVM.refresh()
        XCTAssertFalse(pendingVM.showsPendingDeletion)
        XCTAssertFalse(pendingVM.pendingDeletionInFlight)
        XCTAssertNil(pendingVM.pendingDeletionError)
        XCTAssertTrue(pendingVM.pendingDeletionSteps.isEmpty)

        // Signed-in subscription & billing summary parsing (and stale deletion fields ignored when not pending).
        let signedInRaw: [String: Any] = [
            "authenticated": true,
            "meshBound": true,
            "activeRunsCount": 2,
            "deletionError": "stale error should be ignored",
            "account": [
                "accountId": "acct_1234567890",
                "email": "ada@trygoat.ai",
                "displayName": "Ada",
                "provider": "github",
            ],
            "earlyAccess": ["tier": "ultra", "status": "active"],
            "billing": ["planName": "ultra", "status": "Active"],
        ]
        let parsedSignedIn = try SettingsAccountPenResponse.status(signedInRaw)
        XCTAssertEqual(parsedSignedIn.billingPlanName, "ultra")
        XCTAssertEqual(parsedSignedIn.billingStatus, "Active")
        XCTAssertNil(parsedSignedIn.pendingDeletionError)

        let signedInVM = SettingsAccountViewModel(
            machine: SettingsMachineRecord(id: "m1", label: "Studio", status: .online),
            service: MutableStubAccountService(status: parsedSignedIn),
            copier: StubCopier(),
            onOpen: { _ in }
        )
        await signedInVM.load()
        XCTAssertTrue(signedInVM.showsSubscriptionCard)
        XCTAssertEqual(signedInVM.subscriptionPlanLabel, "Ultra")
        XCTAssertEqual(signedInVM.subscriptionBillingStatus, "Active")
        XCTAssertTrue(signedInVM.isMeshBound)
        XCTAssertEqual(signedInVM.activeRunsCount, 2)

        // Non-tier billing plan names (e.g. "Team", "Enterprise") are preserved verbatim instead of "Waitlist".
        var teamStatus = parsedSignedIn
        teamStatus.billingPlanName = "Team"
        let teamVM = SettingsAccountViewModel(
            machine: SettingsMachineRecord(id: "m1", label: "Studio", status: .online),
            service: MutableStubAccountService(status: teamStatus),
            copier: StubCopier(),
            onOpen: { _ in }
        )
        await teamVM.load()
        XCTAssertEqual(teamVM.subscriptionPlanLabel, "Team")
    }

    // MARK: - U-P2-1: Dynamic Type Audit Across All Owned Views

    func testOwnedViewsContainZeroFixedSystemFontSizes() throws {
        let root = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .appendingPathComponent("Sources", isDirectory: true)

        let ownedViewFiles = [
            "Features/Adaptive/SceneState.swift",
            "Features/Adaptive/IPadAdaptiveWorkspaceView.swift",
            "Navigation/WorkspacePadShell.swift",
            "Features/Settings/Account/SettingsAccountPage.swift",
            "Features/Settings/Account/SettingsAccountDeletePage.swift",
            "Features/Settings/Account/SettingsAccountRecoveryCard.swift",
            "Features/Settings/ProviderAccounts/SettingsProviderAccountsPage.swift",
            "Features/Settings/ProviderAccounts/SettingsProviderAccountAuthView.swift",
            "Features/Settings/ProviderAccounts/SettingsProviderHomeControls.swift",
            "Features/Settings/ProviderAccounts/SettingsProviderAccountControls.swift",
            "Features/Settings/ProviderAccounts/SettingsProviderAccountHeader.swift",
            "Features/Media/Studio/MediaStudioMaskCanvas.swift",
            "Features/Media/Studio/MediaStudioScreen.swift",
            "Features/Media/Studio/MediaStudioPromptCapsule.swift",
            "Features/Media/Studio/MediaStudioTileViews.swift",
            "Features/Media/Studio/MediaStudioViewer.swift",
            "Features/Media/Studio/MediaStudioSheets.swift",
        ]
        let regex = try NSRegularExpression(pattern: #"\.font\(\.system\(size:"#)
        var violations: [String] = []
        for relative in ownedViewFiles {
            let url = root.appendingPathComponent(relative)
            let text = try String(contentsOf: url, encoding: .utf8)
            for (idx, line) in text.components(separatedBy: .newlines).enumerated() {
                let range = NSRange(line.startIndex..., in: line)
                if regex.firstMatch(in: line, range: range) != nil {
                    violations.append("\(relative):\(idx + 1): \(line.trimmingCharacters(in: .whitespaces))")
                }
            }
        }
        XCTAssertEqual(
            violations,
            [],
            "Owned views must use Dynamic Type / @ScaledMetric instead of fixed .font(.system(size:)):\n"
                + violations.joined(separator: "\n")
        )
    }

    // MARK: - Helpers

    private func alphaAtPixel(pngData: Data, x: Int, y: Int) throws -> UInt8 {
        let source = try XCTUnwrap(CGImageSourceCreateWithData(pngData as CFData, nil))
        let cgImage = try XCTUnwrap(CGImageSourceCreateImageAtIndex(source, 0, nil))
        let width = cgImage.width
        let height = cgImage.height
        var rgba = [UInt8](repeating: 0, count: width * height * 4)
        let colorSpace = CGColorSpaceCreateDeviceRGB()
        let bitmapInfo = CGBitmapInfo(rawValue: CGImageAlphaInfo.premultipliedLast.rawValue)
        let ctx = try XCTUnwrap(CGContext(
            data: &rgba,
            width: width,
            height: height,
            bitsPerComponent: 8,
            bytesPerRow: width * 4,
            space: colorSpace,
            bitmapInfo: bitmapInfo.rawValue
        ))
        ctx.draw(cgImage, in: CGRect(x: 0, y: 0, width: width, height: height))
        let offset = (y * width + x) * 4
        return rgba[offset + 3]
    }
}

@MainActor
private final class MutableStubAccountService: SettingsAccountServing {
    var status: SettingsAccountStatus
    init(status: SettingsAccountStatus) { self.status = status }
    func loadStatus(machineID: String) async throws -> SettingsAccountStatus { status }
    func logout(machineID: String) async throws -> SettingsAccountStatus { status }
    func unbind(machineID: String) async throws -> SettingsAccountStatus { status }
    func deleteAccount(machineID: String, phrase: String, email: String?) async throws -> SettingsAccountDeleteOutcome {
        SettingsAccountDeleteOutcome(deleted: false, inFlight: false, message: nil, steps: [], partialWarnings: [], status: status)
    }
    func loadWebSessions(machineID: String) async throws -> SettingsWebSessionsState { SettingsWebSessionsState() }
    func revokeWebSession(machineID: String, sessionID: String) async throws -> SettingsWebSessionRevokeResult { .init(pending: false) }
    func revokeAllWebSessions(machineID: String) async throws -> SettingsWebSessionRevokeResult { .init(pending: false) }
    func loadMeshDevices(machineID: String) async throws -> [SettingsMeshDevice] { [] }
    func revokeMeshDevice(machineID: String, deviceID: String) async throws {}
}

@MainActor
private final class StubCopier: SettingsTextCopying {
    func copy(_ value: String) {}
}
