import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

private final class MediaParityClock: @unchecked Sendable {
    private let lock = NSLock()
    private var value: Int64

    init(startMs: Int64 = 1_765_001_000_000) {
        self.value = startMs
    }

    func now() -> Int64 {
        lock.withLock { value }
    }

    func advance(by deltaMs: Int64) {
        lock.withLock { value += deltaMs }
    }
}

private actor ControllableMediaClient: MediaStudioClientProtocol {
    private let inner: PreviewMediaStudioClient
    private var failNextGenerate: String?
    private var failNextUpdate = false
    private(set) var recordedRequestIds: [String] = []

    init(
        items: [MediaLibraryItem] = MediaStudioPreviewFixtures.sampleItems,
        capabilities: MediaCapabilitiesResponse = MediaStudioPreviewFixtures.sampleCapabilities
    ) {
        self.inner = PreviewMediaStudioClient(items: items, capabilities: capabilities)
    }

    func setFailNextGenerate(_ message: String?) {
        failNextGenerate = message
    }

    func setFailNextUpdate(_ shouldFail: Bool) {
        failNextUpdate = shouldFail
    }

    func fetchMediaCapabilities(environmentId: String) async throws -> MediaCapabilitiesResponse {
        try await inner.fetchMediaCapabilities(environmentId: environmentId)
    }

    func fetchMediaLibrary(environmentId: String, query: MediaLibraryQuery) async throws -> MediaLibraryPage {
        try await inner.fetchMediaLibrary(environmentId: environmentId, query: query)
    }

    func updateMediaLibraryItem(environmentId: String, itemId: String, saved: Bool) async throws -> MediaLibraryItem {
        if failNextUpdate {
            failNextUpdate = false
            throw MediaStudioClientError.offline(reason: "Network dropped")
        }
        return try await inner.updateMediaLibraryItem(environmentId: environmentId, itemId: itemId, saved: saved)
    }

    func deleteMediaLibraryItem(environmentId: String, itemId: String) async throws {
        try await inner.deleteMediaLibraryItem(environmentId: environmentId, itemId: itemId)
    }

    func generateMedia(environmentId: String, request: MediaGenerateRequest) async throws -> MediaGenerationResult {
        switch request {
        case .generateImage(let args): if let id = args.clientRequestId { recordedRequestIds.append(id) }
        case .editImage(let args): if let id = args.clientRequestId { recordedRequestIds.append(id) }
        case .generateVideo(let args): if let id = args.clientRequestId { recordedRequestIds.append(id) }
        }
        if let message = failNextGenerate {
            failNextGenerate = nil
            throw MediaStudioClientError.offline(reason: message)
        }
        return try await inner.generateMedia(environmentId: environmentId, request: request)
    }

    func uploadMediaInput(environmentId: String, data: Data, mimeType: String) async throws -> MediaInputUploadResult {
        try await inner.uploadMediaInput(environmentId: environmentId, data: data, mimeType: mimeType)
    }

    func setMediaProviderEnabled(environmentId: String, provider: String, enabled: Bool) async throws -> MediaCapabilitiesResponse {
        try await inner.setMediaProviderEnabled(environmentId: environmentId, provider: provider, enabled: enabled)
    }

    func saveMediaProviderKey(environmentId: String, provider: String, apiKey: String) async throws -> MediaCapabilitiesResponse {
        try await inner.saveMediaProviderKey(environmentId: environmentId, provider: provider, apiKey: apiKey)
    }

    func deleteMediaProviderKey(environmentId: String, provider: String) async throws -> MediaCapabilitiesResponse {
        try await inner.deleteMediaProviderKey(environmentId: environmentId, provider: provider)
    }

    func resolveMediaFileURL(environmentId: String, path: String) async throws -> URL {
        try await inner.resolveMediaFileURL(environmentId: environmentId, path: path)
    }

    func downloadMediaFile(
        environmentId: String,
        path: String,
        fileName: String?,
        mimeType: String?
    ) async throws -> MediaDownloadedFile {
        try await inner.downloadMediaFile(
            environmentId: environmentId,
            path: path,
            fileName: fileName,
            mimeType: mimeType
        )
    }
}

final class MediaStudioParityTests: XCTestCase {
    // MARK: - Pure Logic Parity (`@goat2/client` + RN `displayFormat` / `mediaRatioGlyph`)

    func testFiltersModesAndMasonryBalancingMatchRN() {
        XCTAssertEqual(MediaLibraryFilter.allCases.map(\.label), ["All", "Images", "Videos", "Saved"])
        XCTAssertEqual(MediaStudioMode.allCases.map(\.label), ["Image", "Video", "Edit"])
        XCTAssertEqual(MediaStudioLogic.starterPrompts, ["Quiet landscape", "Paper sculpture", "Night city"])

        // Shortest-column balancing puts items into the shorter column first.
        let ratios: [(id: String, ratio: Double)] = [
            ("tall", 0.5),   // height 2.0 -> col 0
            ("wide", 2.0),   // height 0.5 -> col 1
            ("sq1", 1.0),    // height 1.0 -> col 1 (0.5 < 2.0 -> col 1 becomes 1.5)
            ("sq2", 1.0),    // height 1.0 -> col 1 (1.5 < 2.0 -> col 1 becomes 2.5)
            ("sq3", 1.0),    // height 1.0 -> col 0 (2.0 < 2.5 -> col 0 becomes 3.0)
        ]
        let columns = MediaStudioLogic.balanceMasonryColumns(ratios, columnCount: 2, aspectOf: \.ratio)
        XCTAssertEqual(columns[0].map(\.id), ["tall", "sq3"])
        XCTAssertEqual(columns[1].map(\.id), ["wide", "sq1", "sq2"])

        // Aspect ratio clamping [0.25, 4.0]
        XCTAssertEqual(MediaStudioLogic.aspectRatio(ratio: "16:9", width: nil, height: nil), 16.0 / 9.0, accuracy: 0.001)
        XCTAssertEqual(MediaStudioLogic.aspectRatio(ratio: "1:10", width: nil, height: nil), 0.25)
        XCTAssertEqual(MediaStudioLogic.aspectRatio(ratio: "10:1", width: nil, height: nil), 4.0)
        XCTAssertEqual(MediaStudioLogic.aspectRatio(ratio: "bad", width: nil, height: nil), 1.0)

        // Ratio glyph sizing
        XCTAssertEqual(MediaStudioLogic.ratioGlyphSize("16:9", size: 16), CGSize(width: 16, height: 9))
        XCTAssertEqual(MediaStudioLogic.ratioGlyphSize("bad", size: 16), CGSize(width: 16, height: 16))
        XCTAssertEqual(MediaStudioLogic.formatRatioDescriptor("1:1"), "Square")
        XCTAssertEqual(MediaStudioLogic.formatRatioDescriptor("16:9"), "Widescreen")
        XCTAssertEqual(MediaStudioLogic.formatRatioDescriptor("9:16"), "Vertical")
        XCTAssertEqual(MediaStudioLogic.formatRatioDescriptor("4:5"), "Portrait")
        XCTAssertEqual(MediaStudioLogic.formatRatioDescriptor("3:2"), "Landscape")
        XCTAssertEqual(MediaStudioLogic.formatRatioDescriptor("21:9"), "Cinema")
    }

    func testModelGroupingResolutionAndNoSilentFallbackMatchRN() {
        let caps = MediaStudioPreviewFixtures.sampleCapabilities
        let imageModels = MediaStudioLogic.filterConfiguredModels(caps, operation: .generateImage)
        let groups = MediaStudioLogic.groupModelsByRoute(imageModels)
        XCTAssertEqual(groups.map(\.routeKind), [.byosCli, .byok])
        XCTAssertEqual(groups[0].title, "Subscription CLI")
        XCTAssertEqual(groups[0].shortLabel, "CLI")
        XCTAssertEqual(groups[1].title, "API key")
        XCTAssertEqual(groups[1].shortLabel, "API")

        // Implicit default resolves first configured model (BYOS CLI first).
        let defaultDraft = MediaStudioDraft.empty
        XCTAssertEqual(MediaStudioLogic.resolveModel(capabilities: caps, draft: defaultDraft)?.modelId, "codex-cli-image")

        // Explicit unconfigured selection MUST return nil instead of silently switching to another paid provider.
        var pinnedUnconfigured = MediaStudioDraft.empty
        pinnedUnconfigured.provider = "google"
        pinnedUnconfigured.modelId = "imagen-4"
        XCTAssertNil(MediaStudioLogic.resolveModel(capabilities: caps, draft: pinnedUnconfigured))
    }

    func testErrorSanitizationAndProviderFormattingMatchRN() {
        XCTAssertEqual(
            MediaStudioLogic.sanitizeError("HTTP 429 rate_limit exceeded", fallback: "Generation failed"),
            "Too many requests. Please wait a moment and try again."
        )
        XCTAssertEqual(
            MediaStudioLogic.sanitizeError("OPENAI_API_KEY missing", fallback: "Generation failed"),
            "Authentication failed. Check your provider account or API key."
        )
        XCTAssertEqual(
            MediaStudioLogic.sanitizeError("ECONNREFUSED 127.0.0.1", fallback: "Generation failed"),
            "Could not reach the host. Check your connection and try again."
        )
        XCTAssertEqual(
            MediaStudioLogic.sanitizeError("content_policy violation", fallback: "Generation failed"),
            "The request was blocked by safety filters. Try adjusting your prompt."
        )
        XCTAssertEqual(
            MediaStudioLogic.sanitizeError("{\"error\":\"raw\"}", fallback: "Generation failed"),
            "Generation failed"
        )
        XCTAssertEqual(
            MediaStudioLogic.formatMediaModelLabel(
                provider: "openai",
                modelId: "gpt-image-1",
                capabilities: MediaStudioPreviewFixtures.sampleCapabilities
            ),
            "OpenAI · GPT Image 1"
        )
    }

    func testDraftFromItemIntentsMatchRN() {
        let imageItem = MediaStudioPreviewFixtures.sampleItems[0]
        let videoItem = MediaStudioPreviewFixtures.sampleItems[3]

        let editDraft = MediaStudioLogic.draftFromItem(draft: .empty, item: imageItem, intent: .edit)
        XCTAssertEqual(editDraft.mode, .edit)
        XCTAssertEqual(editDraft.prompt, "")
        XCTAssertEqual(editDraft.references.count, 1)
        XCTAssertEqual(editDraft.references[0].path, imageItem.inputPath)

        let refDraft = MediaStudioLogic.draftFromItem(draft: .empty, item: imageItem, intent: .reference)
        XCTAssertEqual(refDraft.references.count, 1)
        // Duplicate reference is ignored; video cannot be added as image reference.
        XCTAssertEqual(MediaStudioLogic.draftFromItem(draft: refDraft, item: imageItem, intent: .reference).references.count, 1)
        XCTAssertEqual(MediaStudioLogic.draftFromItem(draft: refDraft, item: videoItem, intent: .reference).references.count, 1)

        let reuseVideo = MediaStudioLogic.draftFromItem(draft: .empty, item: videoItem, intent: .reuse)
        XCTAssertEqual(reuseVideo.mode, .video)
        XCTAssertEqual(reuseVideo.prompt, videoItem.prompt)
        XCTAssertEqual(reuseVideo.provider, "xai")
        XCTAssertEqual(reuseVideo.modelId, "grok-imagine-video")
    }

    // MARK: - ViewModel Parity (Fail-Closed, Retry Idempotency, Optimistic Rollback, Provider Pinning)

    @MainActor
    func testUnconfiguredClientFailsClosedToNotAttachedHostState() async {
        let vm = MediaStudioViewModel(
            environmentId: "mac-studio",
            client: GoatCoreMediaStudioClient(core: UnconfiguredGoatCoreClient())
        )
        await vm.loadInitial()
        XCTAssertEqual(vm.status, .notAttached)
        XCTAssertFalse(vm.hasProviders)
        XCTAssertTrue(vm.items.isEmpty)

        // Empty environmentId also fails closed without touching network.
        let emptyEnvVM = MediaStudioViewModel(environmentId: "   ", client: PreviewMediaStudioClient())
        await emptyEnvVM.loadInitial()
        XCTAssertEqual(emptyEnvVM.status, .notAttached)
    }

    @MainActor
    func testGenerationFailureRetryPreservesClientRequestIdAndOptimisticFavoriteRollsBack() async {
        let clock = MediaParityClock()
        let seqClock = MediaParityClock(startMs: 0)
        let client = ControllableMediaClient(items: MediaStudioPreviewFixtures.sampleItems)
        let vm = MediaStudioViewModel(
            client: client,
            nowProvider: { clock.now() },
            requestIdGenerator: {
                seqClock.advance(by: 1)
                return "req-\(seqClock.now())"
            }
        )
        await vm.loadInitial()

        // Failed generation stays in pending with Retry / Dismiss and reuses exact clientRequestId on retry.
        await client.setFailNextGenerate("request timed out")
        vm.draft.prompt = "Basalt cliff at sunrise"
        _ = vm.submitGeneration()
        await vm.awaitPendingGenerations()
        XCTAssertEqual(vm.pendingJobs.count, 1)
        XCTAssertEqual(vm.pendingJobs[0].status, .failed)
        XCTAssertEqual(vm.pendingJobs[0].error, "The request timed out. Please try again.")

        let retriedId = vm.retryJob(id: vm.pendingJobs[0].id)
        XCTAssertEqual(retriedId, "req-1")
        await vm.awaitPendingGenerations()
        let ids = await client.recordedRequestIds
        XCTAssertEqual(ids, ["req-1", "req-1"], "Retry must reuse clientRequestId for host idempotency")

        // Optimistic favorite toggle rolls back on error.
        await client.setFailNextUpdate(true)
        await vm.setSaved(itemId: "media-02", saved: true)
        XCTAssertEqual(vm.item(withId: "media-02")?.saved, false)
        XCTAssertNotNil(vm.errorMessage)
    }

    @MainActor
    func testProviderKeySaveDeleteAndUploadMimeValidation() async {
        let client = PreviewMediaStudioClient()
        let vm = MediaStudioViewModel(client: client)
        await vm.loadInitial()

        // Unsupported MIME rejected before upload.
        let rejected = await vm.uploadReference(data: Data([1, 2, 3]), mimeType: "application/pdf")
        XCTAssertFalse(rejected)
        XCTAssertEqual(vm.capsuleHint, "Could not add image")

        let accepted = await vm.uploadReference(data: Data([1, 2, 3]), mimeType: "image/png")
        XCTAssertTrue(accepted)
        XCTAssertEqual(vm.draft.references.count, 1)
        vm.removeReference(at: 0)
        XCTAssertTrue(vm.draft.references.isEmpty)

        // Save key for Google enables Imagen 4.
        let saved = await vm.saveProviderKey("google", apiKey: "test-key-123")
        XCTAssertTrue(saved)
        XCTAssertTrue(vm.configuredModels.contains(where: { $0.modelId == "imagen-4" }))

        // Delete key for OpenAI clears stored key.
        await vm.deleteProviderKey("openai")
        let openAIProvider = vm.capabilities?.providers.first(where: { $0.provider == "openai" })
        XCTAssertEqual(openAIProvider?.hasStoredKey, false)
    }

    @MainActor
    func testSessionCachePreservesDraftAndPendingJobsAcrossNavigationAndResolvesHostRelativeURLs() async throws {
        let cache = MediaStudioSessionCache()
        let client = ControllableMediaClient()
        let firstVM = cache.viewModel(for: "env-a", client: client)
        await firstVM.loadInitial()
        await client.setFailNextGenerate("request timed out")
        firstVM.draft.prompt = "Persistent studio prompt"
        _ = firstVM.submitGeneration()
        await firstVM.awaitPendingGenerations()
        XCTAssertEqual(firstVM.pendingJobs.count, 1)

        // Re-entering Media Studio for the same environmentId reuses the cached session with draft & failed job intact.
        let reopenedVM = cache.viewModel(for: "env-a", client: client)
        XCTAssertTrue(firstVM === reopenedVM)
        XCTAssertEqual(reopenedVM.draft.prompt, "Persistent studio prompt")
        XCTAssertEqual(reopenedVM.pendingJobs.count, 1)
        let retried = reopenedVM.retryJob(id: reopenedVM.pendingJobs[0].id)
        XCTAssertNotNil(retried)
        await reopenedVM.awaitPendingGenerations()
        XCTAssertTrue(reopenedVM.pendingJobs.isEmpty)

        // Different environmentId gets an isolated session.
        let otherVM = cache.viewModel(for: "env-b", client: client)
        XCTAssertFalse(firstVM === otherVM)
        XCTAssertEqual(otherVM.draft.prompt, "")

        // Host-relative `/api/media-gen/file/...` URL resolves through paired transport to a readable local file URL.
        let resolvedURL = await reopenedVM.resolveFileURL(path: "/api/media-gen/file/media-01")
        let fileURL = try XCTUnwrap(resolvedURL)
        XCTAssertTrue(fileURL.isFileURL)
        XCTAssertTrue(FileManager.default.fileExists(atPath: fileURL.path))
        cache.clearAll()
    }

    @MainActor
    func testOptimisticMutationRollbackRespectsFilterChanges() async {
        let client = ControllableMediaClient()
        let vm = MediaStudioViewModel(client: client)
        await vm.loadInitial()
        await client.setFailNextUpdate(true)

        // Start a failing update on an image item, then immediately switch to `.videos` filter.
        let updateTask = Task { @MainActor in
            await vm.setSaved(itemId: "media-02", saved: true)
        }
        vm.setFilter(.videos)
        await vm.refresh()
        await updateTask.value

        XCTAssertEqual(vm.filter, .videos)
        XCTAssertEqual(vm.items.map(\.id), ["media-04"], "Rollback of an image item must not leak into Videos filter")
    }

    // MARK: - Route Registration, Account Menu Hook, Deep Link, and Fabricated UI Deletion Guard

    @MainActor
    func testMediaStudioRouteIsRegisteredAndReachableFromAccountMenuAndDeepLink() async throws {
        let workspace = WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview)
        await workspace.refresh()

        GoatAppDestinations.register(into: workspace.navigator.registry, workspace: workspace)
        XCTAssertTrue(workspace.navigator.canOpen(.mediaStudio), "MediaStudio route must be registered")
        XCTAssertTrue(workspace.accountMenuItems.contains(.mediaStudio), "Account menu must show Media Studio once registered")

        let route = GoatRoute.mediaStudio(environmentId: "mac-studio")
        XCTAssertEqual(route.title, "Media")
        XCTAssertEqual(route.presentation, .card)
        XCTAssertNotNil(workspace.navigator.registry.view(for: route))

        workspace.selectAccountMenuItem(.mediaStudio)
        if workspace.isPickingMediaMachine {
            let machineId = try XCTUnwrap(workspace.snapshot?.machines.first?.id)
            workspace.selectMediaMachine(id: machineId)
            XCTAssertEqual(workspace.navigator.path.last, .mediaStudio(environmentId: machineId))
        } else {
            XCTAssertEqual(workspace.navigator.path.last?.name, .mediaStudio)
        }

        let deepLink = GoatDeepLink.parse(URL(string: "goat2://media/mac-studio")!)
        XCTAssertEqual(deepLink, .route(.mediaStudio(environmentId: "mac-studio")))
    }

    func testFabricatedLegacyMediaStudioStringsAreDeletedFromSources() throws {
        let root = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .appendingPathComponent("Sources/Features/Media/Studio", isDirectory: true)
        let files = try FileManager.default.contentsOfDirectory(at: root, includingPropertiesForKeys: nil)
            .filter { $0.pathExtension == "swift" }
        XCTAssertGreaterThanOrEqual(files.count, 5)
        let combined = try files.map { try String(contentsOf: $0, encoding: .utf8) }.joined(separator: "\n")

        for forbidden in [
            "\"Media Studio\"",
            "\"All Types\"",
            "\"All Sources\"",
            "\"Asset Preview\"",
            "\"Generate Media\"",
            "\"Active jobs\"",
            "\"Media Studio offline\"",
            "\"Delete Asset\"",
            "audio/wav",
            "media_studio_kind_audio",
        ] {
            XCTAssertFalse(combined.contains(forbidden), "Legacy fabricated UI string must not remain: \(forbidden)")
        }
    }

    // MARK: - Opt-in Headless PR Evidence Renders (Light & Dark)

    @MainActor
    func testRenderMediaStudioEvidenceSnapshots() async throws {
        guard let path = ProcessInfo.processInfo.environment["GOAT_MEDIA_SNAPSHOT_DIR"], !path.isEmpty else {
            throw XCTSkip("Set GOAT_MEDIA_SNAPSHOT_DIR to write headless Media Studio PR evidence PNGs")
        }
        let dir = URL(fileURLWithPath: path, isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let phone = CGSize(width: 393, height: 852)

        for (scheme, slug) in [(ColorScheme.light, "light"), (.dark, "dark")] {
            let palette = GoatColorPalette.resolved(for: scheme)

            // 1. Populated 2-column masonry gallery + prompt capsule + Providers button
            let galleryVM = MediaStudioViewModel(client: PreviewMediaStudioClient())
            await galleryVM.loadInitial()
            try renderSnapshot(
                NavigationStack { MediaStudioScreen(viewModel: galleryVM) },
                palette: palette, scheme: scheme, size: phone,
                to: dir.appendingPathComponent("media_gallery_\(slug).png")
            )

            // 1b. Prompt capsule with inline reference chips beside `+` and `Describe…` (P7T2a-12)
            let refVM = MediaStudioViewModel(client: PreviewMediaStudioClient())
            await refVM.loadInitial()
            if let first = refVM.items.first {
                refVM.applyEditFromViewer(first)
            }
            try renderSnapshot(
                NavigationStack { MediaStudioScreen(viewModel: refVM) },
                palette: palette, scheme: scheme, size: phone,
                to: dir.appendingPathComponent("media_gallery_refs_\(slug).png")
            )

            // 2. Empty library matching RN golden (No media + 3 starter chips)
            let emptyVM = MediaStudioViewModel(client: PreviewMediaStudioClient(items: []))
            await emptyVM.loadInitial()
            try renderSnapshot(
                NavigationStack { MediaStudioScreen(viewModel: emptyVM) },
                palette: palette, scheme: scheme, size: phone,
                to: dir.appendingPathComponent("media_empty_\(slug).png")
            )

            // 3. Filtered empty state (Nothing here yet + Show all)
            let filteredEmptyVM = MediaStudioViewModel(client: PreviewMediaStudioClient(items: []))
            await filteredEmptyVM.loadInitial()
            filteredEmptyVM.setFilter(.saved)
            await filteredEmptyVM.refresh()
            try renderSnapshot(
                NavigationStack { MediaStudioScreen(viewModel: filteredEmptyVM) },
                palette: palette, scheme: scheme, size: phone,
                to: dir.appendingPathComponent("media_filtered_empty_\(slug).png")
            )

            // 4. Not-attached / disconnected host state (Connect a host)
            let notAttachedVM = MediaStudioViewModel(
                client: GoatCoreMediaStudioClient(core: UnconfiguredGoatCoreClient())
            )
            await notAttachedVM.loadInitial()
            try renderSnapshot(
                NavigationStack { MediaStudioScreen(viewModel: notAttachedVM) },
                palette: palette, scheme: scheme, size: phone,
                to: dir.appendingPathComponent("media_not_attached_\(slug).png")
            )

            // 5. Providers sheet
            try renderSnapshot(
                MediaStudioProvidersSheet(viewModel: galleryVM, onClose: {}),
                palette: palette, scheme: scheme, size: phone,
                to: dir.appendingPathComponent("media_providers_\(slug).png")
            )

            // 6. Fullscreen viewer on edited item (shows Before/After toggle + 6 actions)
            let editedItem = MediaStudioPreviewFixtures.sampleItems[2]
            try renderSnapshot(
                MediaStudioViewer(
                    items: MediaStudioPreviewFixtures.sampleItems,
                    initialId: editedItem.id,
                    capabilities: MediaStudioPreviewFixtures.sampleCapabilities,
                    findItem: { id in MediaStudioPreviewFixtures.sampleItems.first { $0.id == id } },
                    onClose: {},
                    onToggleSaved: { _ in },
                    onDelete: { _ in },
                    onEdit: { _ in },
                    onReuse: { _ in }
                ),
                palette: palette, scheme: scheme, size: phone,
                to: dir.appendingPathComponent("media_viewer_\(slug).png")
            )
        }
    }

    @MainActor
    private func renderSnapshot<V: View>(
        _ view: V,
        palette: GoatColorPalette,
        scheme: ColorScheme,
        size: CGSize,
        to url: URL
    ) throws {
        let root = view
            .environment(\.goatPalette, palette)
            .environment(\.colorScheme, scheme)
            .frame(width: size.width, height: size.height)
            .background(palette.screen.color)
        #if canImport(UIKit)
        let controller = UIHostingController(rootView: root)
        controller.overrideUserInterfaceStyle = scheme == .dark ? .dark : .light
        let window = UIWindow(frame: CGRect(origin: .zero, size: size))
        window.overrideUserInterfaceStyle = controller.overrideUserInterfaceStyle
        window.rootViewController = controller
        window.makeKeyAndVisible()
        controller.view.frame = window.bounds
        controller.view.setNeedsLayout()
        controller.view.layoutIfNeeded()
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.15))
        controller.view.layoutIfNeeded()
        let format = UIGraphicsImageRendererFormat()
        format.scale = 2
        format.opaque = true
        let image = UIGraphicsImageRenderer(size: size, format: format).image { _ in
            controller.view.layer.render(in: UIGraphicsGetCurrentContext()!)
        }
        try XCTUnwrap(image.pngData()).write(to: url)
        window.isHidden = true
        #elseif canImport(AppKit)
        let hosting = NSHostingView(rootView: root)
        hosting.frame = CGRect(origin: .zero, size: size)
        hosting.appearance = NSAppearance(named: scheme == .dark ? .darkAqua : .aqua)
        let window = NSWindow(contentRect: hosting.frame, styleMask: [.borderless], backing: .buffered, defer: false)
        window.appearance = hosting.appearance
        window.contentView = hosting
        hosting.layoutSubtreeIfNeeded()
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.15))
        let rep = try XCTUnwrap(hosting.bitmapImageRepForCachingDisplay(in: hosting.bounds))
        hosting.cacheDisplay(in: hosting.bounds, to: rep)
        try XCTUnwrap(rep.representation(using: .png, properties: [:])).write(to: url)
        #endif
    }
}
