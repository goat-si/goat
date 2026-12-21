import Foundation
import CoreGraphics

/// Prompt mode in the Media Studio prompt capsule (`mediaStudioDraft.ts:20-22`).
public enum MediaStudioMode: String, Sendable, Equatable, Hashable, CaseIterable, Identifiable {
    case image
    case video
    case edit

    public var id: String { rawValue }

    public var label: String {
        switch self {
        case .image: return "Image"
        case .video: return "Video"
        case .edit: return "Edit"
        }
    }

    public var operation: MediaOperation {
        switch self {
        case .image: return .generateImage
        case .video: return .generateVideo
        case .edit: return .editImage
        }
    }
}

/// Reference image attached to the prompt capsule (`mediaStudioDraft.ts:24-31`).
public struct MediaStudioReference: Identifiable, Sendable, Equatable, Hashable {
    public var id: String { path }
    public let path: String
    public let previewUrl: String?
    public let itemId: String?
    public let previewImageData: Data?

    public init(path: String, previewUrl: String? = nil, itemId: String? = nil, previewImageData: Data? = nil) {
        self.path = path
        self.previewUrl = previewUrl
        self.itemId = itemId
        self.previewImageData = previewImageData
    }
}

/// Prompt bar draft state (`mediaStudioDraft.ts:33-62`).
public struct MediaStudioDraft: Sendable, Equatable, Hashable {
    public var mode: MediaStudioMode
    public var prompt: String
    public var provider: String?
    public var modelId: String?
    public var aspectRatio: String?
    public var resolution: String?
    public var count: Int
    public var durationSeconds: Int?
    public var references: [MediaStudioReference]
    public var maskPath: String?
    public var audio: Bool

    public static let maxCount: Int = 4
    public static let preferredRatios: [String] = ["1:1", "16:9", "9:16", "4:5", "3:2"]

    public static let empty = MediaStudioDraft(
        mode: .image,
        prompt: "",
        provider: nil,
        modelId: nil,
        aspectRatio: "1:1",
        resolution: nil,
        count: 1,
        durationSeconds: nil,
        references: [],
        maskPath: nil,
        audio: true
    )

    public init(
        mode: MediaStudioMode = .image,
        prompt: String = "",
        provider: String? = nil,
        modelId: String? = nil,
        aspectRatio: String? = "1:1",
        resolution: String? = nil,
        count: Int = 1,
        durationSeconds: Int? = nil,
        references: [MediaStudioReference] = [],
        maskPath: String? = nil,
        audio: Bool = true
    ) {
        self.mode = mode
        self.prompt = prompt
        self.provider = provider
        self.modelId = modelId
        self.aspectRatio = aspectRatio
        self.resolution = resolution
        self.count = count
        self.durationSeconds = durationSeconds
        self.references = references
        self.maskPath = maskPath
        self.audio = audio
    }
}

/// How tapping Edit / Reuse / Library-pick fills the draft (`mediaStudioDraft.ts:108-134`).
public enum MediaStudioItemIntent: Sendable, Equatable {
    case edit
    case reuse
    case reference
}

/// Option picker sheet kind (`MobileMediaOptionsSheet.tsx:24`).
public enum MediaStudioOptionKind: String, Identifiable, Sendable, Equatable, CaseIterable {
    case mode
    case model
    case ratio
    case resolution
    case count
    case duration

    public var id: String { rawValue }

    public var title: String {
        switch self {
        case .mode: return "Mode"
        case .model: return "Model"
        case .ratio: return "Ratio"
        case .resolution: return "Resolution"
        case .count: return "Count"
        case .duration: return "Duration"
        }
    }
}

/// Grouped models by execution route (`mediaGen.ts:359-420`).
public struct MediaModelRouteGroup: Identifiable, Sendable, Equatable {
    public var id: MediaRouteKind { routeKind }
    public let routeKind: MediaRouteKind
    public let models: [MediaModelCapability]

    public var title: String {
        routeKind == .byosCli ? "Subscription CLI" : "API key"
    }

    public var shortLabel: String {
        routeKind == .byosCli ? "CLI" : "API"
    }
}

/// Validation issue returned by `MediaStudioLogic.buildRequest` (`mediaStudioDraft.ts:150-203`).
public enum MediaStudioBuildIssue: String, Sendable, Equatable {
    case emptyPrompt = "empty_prompt"
    case needsSource = "needs_source"
    case noModel = "no_model"
    case tooManyReferences = "too_many_references"
    case sunsetModel = "sunset_model"
    case r2vResolutionCap = "r2v_resolution_cap"
    case invalidOutputPath = "invalid_output_path"

    /// Inline capsule hint copy (`MobileMediaPromptCapsule.tsx:131-137`), localized EN/KO.
    public var capsuleHint: String? {
        capsuleHint(locale: GoatL10n.activeLocale)
    }

    public func capsuleHint(locale: Locale) -> String? {
        switch self {
        case .emptyPrompt: return nil
        case .needsSource: return MediaL10n.pickAnImage(locale: locale)
        case .noModel: return MediaL10n.noEnabledModels(locale: locale)
        case .tooManyReferences: return MediaL10n.tooManyReferences(locale: locale)
        case .sunsetModel, .r2vResolutionCap, .invalidOutputPath: return MediaL10n.generationFailed(locale: locale)
        }
    }
}

/// Result of validating and building a generation request from a draft.
public enum MediaStudioBuildResult: Sendable, Equatable {
    case ok(request: MediaGenerateRequest, count: Int)
    case failure(MediaStudioBuildIssue)
}

/// Pure, deterministic Media Studio logic matching `@goat2/client` and RN `features/media-gen/*`.
public enum MediaStudioLogic {
    public static let starterPrompts: [String] = [
        "Quiet landscape",
        "Paper sculpture",
        "Night city",
    ]

    public static let supportedUploadMimeTypes: Set<String> = [
        "image/png",
        "image/jpeg",
        "image/webp",
        "image/gif",
    ]

    private static let sunsetModelPrefixes: [String] = ["sora", "v1/videos"]

    /// Whether an item belongs in `filter` (`mediaLibrary.ts:30-35`).
    public static func itemMatchesFilter(_ item: MediaLibraryItem, filter: MediaLibraryFilter) -> Bool {
        switch filter {
        case .all: return true
        case .images: return item.kind == .image
        case .videos: return item.kind == .video
        case .saved: return item.saved
        }
    }

    /// Width / height clamped to `[0.25, 4.0]` (`mediaLibrary.ts:38-52`).
    public static func aspectRatio(ratio: String?, width: Int?, height: Int?) -> Double {
        var value = Double.nan
        if let width, let height, width > 0, height > 0 {
            value = Double(width) / Double(height)
        } else if let ratio {
            let trimmed = ratio.trimmingCharacters(in: .whitespacesAndNewlines)
            let parts = trimmed.split(whereSeparator: { $0 == ":" || $0 == "x" || $0 == "/" })
            if parts.count == 2,
               let w = Double(parts[0].trimmingCharacters(in: .whitespaces)),
               let h = Double(parts[1].trimmingCharacters(in: .whitespaces)),
               w > 0, h > 0
            {
                value = w / h
            }
        }
        guard value.isFinite, value > 0 else { return 1.0 }
        return min(4.0, max(0.25, value))
    }

    /// Shortest-column balanced masonry split (`mediaLibrary.ts:58-75`).
    public static func balanceMasonryColumns<T>(
        _ items: [T],
        columnCount: Int = 2,
        aspectOf: (T) -> Double
    ) -> [[T]] {
        let count = max(1, columnCount)
        var columns: [[T]] = Array(repeating: [], count: count)
        var heights: [Double] = Array(repeating: 0, count: count)
        for item in items {
            var target = 0
            for index in 1..<count {
                if heights[index] < heights[target] - 1e-9 {
                    target = index
                }
            }
            columns[target].append(item)
            heights[target] += 1.0 / max(0.25, aspectOf(item))
        }
        return columns
    }

    /// True when any item's signed URL expires within `marginMs` (`mediaLibrary.ts:78-84`).
    public static func urlsStale(
        _ items: [MediaLibraryItem],
        nowMs: Int64,
        marginMs: Int64 = 5 * 60_000
    ) -> Bool {
        items.contains { item in
            guard let expires = item.urlsExpireAtMs else { return false }
            return expires - nowMs <= marginMs
        }
    }

    /// Merges fresher pages by ID, newest first (`mediaLibrary.ts:87-95`).
    public static func mergeLibraryItems(
        current: [MediaLibraryItem],
        incoming: [MediaLibraryItem]
    ) -> [MediaLibraryItem] {
        var byId: [String: MediaLibraryItem] = [:]
        for item in current { byId[item.id] = item }
        for item in incoming { byId[item.id] = item }
        return byId.values.sorted { lhs, rhs in
            if lhs.createdAtMs != rhs.createdAtMs { return lhs.createdAtMs > rhs.createdAtMs }
            return lhs.id > rhs.id
        }
    }

    /// Execution route of a model (`mediaGen.ts:371-383`).
    public static func routeKind(for model: MediaModelCapability) -> MediaRouteKind {
        if let kind = model.routeKind { return kind }
        switch model.provider {
        case "codex_cli", "antigravity_cli", "grok_cli":
            return .byosCli
        default:
            return .byok
        }
    }

    /// Configured models supporting `operation` (`mediaGen.ts:385-399`).
    public static func filterConfiguredModels(
        _ capabilities: MediaCapabilitiesResponse?,
        operation: MediaOperation
    ) -> [MediaModelCapability] {
        guard let capabilities else { return [] }
        return capabilities.models.filter { $0.configured && $0.operations.contains(operation) }
    }

    /// Groups models by `byos_cli` then `byok`, omitting empty groups (`mediaGen.ts:402-420`).
    public static func groupModelsByRoute(_ models: [MediaModelCapability]) -> [MediaModelRouteGroup] {
        let cli = models.filter { routeKind(for: $0) == .byosCli }
        let byok = models.filter { routeKind(for: $0) == .byok }
        var groups: [MediaModelRouteGroup] = []
        if !cli.isEmpty { groups.append(MediaModelRouteGroup(routeKind: .byosCli, models: cli)) }
        if !byok.isEmpty { groups.append(MediaModelRouteGroup(routeKind: .byok, models: byok)) }
        return groups
    }

    /// Resolves the draft's active model using composite `(provider, modelId)` identity (`mediaStudioDraft.ts:75-91`).
    /// Never silently falls back from an explicit unconfigured selection to another provider.
    public static func resolveModel(
        capabilities: MediaCapabilitiesResponse?,
        draft: MediaStudioDraft
    ) -> MediaModelCapability? {
        let configured = filterConfiguredModels(capabilities, operation: draft.mode.operation)
        guard let modelId = draft.modelId else {
            return configured.first
        }
        if let provider = draft.provider, !provider.isEmpty {
            return configured.first { $0.provider == provider && $0.modelId == modelId }
        }
        let matches = configured.filter { $0.modelId == modelId }
        return matches.count == 1 ? matches.first : nil
    }

    /// Ratios accepted by `model` in studio preferred order (`mediaStudioDraft.ts:94-100`).
    public static func availableRatios(
        model: MediaModelCapability?,
        preferred: [String] = MediaStudioDraft.preferredRatios
    ) -> [String] {
        guard let model else { return preferred }
        let accepted = Set(model.aspectRatios)
        var ordered = preferred.filter { accepted.contains($0) }
        for ratio in model.aspectRatios where !ordered.contains(ratio) {
            ordered.append(ratio)
        }
        return ordered
    }

    /// Switches mode while keeping prompt and references (`mediaStudioDraft.ts:103-106`).
    public static func withMode(draft: MediaStudioDraft, mode: MediaStudioMode) -> MediaStudioDraft {
        guard draft.mode != mode else { return draft }
        var next = draft
        next.mode = mode
        next.provider = nil
        next.modelId = nil
        next.resolution = nil
        next.durationSeconds = nil
        if mode != .edit { next.maskPath = nil }
        return next
    }

    /// Fills draft from a library item for Edit, Reuse, or Reference (`mediaStudioDraft.ts:111-134`).
    public static func draftFromItem(
        draft: MediaStudioDraft,
        item: MediaLibraryItem,
        intent: MediaStudioItemIntent
    ) -> MediaStudioDraft {
        let ref = MediaStudioReference(
            path: item.inputPath,
            previewUrl: item.thumbUrl ?? item.url,
            itemId: item.id,
            previewImageData: item.previewImageData
        )
        var next = draft
        switch intent {
        case .edit:
            next.mode = .edit
            next.provider = nil
            next.modelId = nil
            next.references = [ref]
            next.maskPath = nil
            next.prompt = ""
            return next
        case .reference:
            guard item.kind == .image, !draft.references.contains(where: { $0.path == ref.path }) else {
                return draft
            }
            next.references.append(ref)
            return next
        case .reuse:
            let mode: MediaStudioMode = item.kind == .video ? .video : (item.operation == .editImage ? .edit : .image)
            next.mode = mode
            next.prompt = item.prompt
            next.provider = item.provider.isEmpty ? nil : item.provider
            next.modelId = item.model.isEmpty ? nil : item.model
            next.aspectRatio = item.aspectRatio ?? draft.aspectRatio
            if mode != .edit { next.references = [] }
            return next
        }
    }

    /// Builds and validates a generation request from the draft (`mediaStudioDraft.ts:155-203`).
    public static func buildRequest(
        draft: MediaStudioDraft,
        model: MediaModelCapability?
    ) -> MediaStudioBuildResult {
        guard let model else { return .failure(.noModel) }
        let prompt = draft.prompt.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !prompt.isEmpty else { return .failure(.emptyPrompt) }
        let lowerModel = model.modelId.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if sunsetModelPrefixes.contains(where: { lowerModel.hasPrefix($0) }) {
            return .failure(.sunsetModel)
        }
        let ratio = draft.aspectRatio.flatMap { model.aspectRatios.contains($0) ? $0 : nil }
        let resolution = draft.resolution.flatMap { model.resolutions.contains($0) ? $0 : nil }
        let refs = draft.references.map(\.path)

        if draft.mode == .video {
            let duration: Int?
            if let chosen = draft.durationSeconds, model.durationsSeconds.contains(chosen) {
                duration = chosen
            } else {
                duration = model.durationsSeconds.first
            }
            let useFirstFrame = model.supportsFirstFrame && !refs.isEmpty
            let firstFrame = useFirstFrame ? refs.first : nil
            let remainingRefs = useFirstFrame ? Array(refs.dropFirst()) : refs
            if remainingRefs.count > model.maxReferenceImages {
                return .failure(.tooManyReferences)
            }
            if !remainingRefs.isEmpty,
               let cap = model.r2vMaxResolution?.lowercased(),
               cap == "720p",
               resolution?.lowercased() == "1080p"
            {
                return .failure(.r2vResolutionCap)
            }
            let args = MediaGenerateVideoArgs(
                prompt: prompt,
                model: model.modelId,
                provider: model.provider,
                imagePath: firstFrame,
                referenceImages: remainingRefs,
                durationSeconds: duration,
                aspectRatio: ratio,
                resolution: resolution,
                audio: model.supportsAudio ? draft.audio : nil
            )
            return .ok(request: .generateVideo(args), count: 1)
        }

        if draft.mode == .edit && refs.isEmpty {
            return .failure(.needsSource)
        }
        if refs.count > model.maxReferenceImages {
            return .failure(.tooManyReferences)
        }
        let count = max(1, min(MediaStudioDraft.maxCount, draft.count))
        if draft.mode == .edit {
            let args = MediaEditImageArgs(
                prompt: prompt,
                model: model.modelId,
                provider: model.provider,
                referenceImages: refs,
                aspectRatio: ratio,
                resolution: resolution,
                maskPath: model.supportsMask ? draft.maskPath : nil
            )
            return .ok(request: .editImage(args), count: count)
        } else {
            let args = MediaGenerateImageArgs(
                prompt: prompt,
                model: model.modelId,
                provider: model.provider,
                referenceImages: refs,
                aspectRatio: ratio,
                resolution: resolution
            )
            return .ok(request: .generateImage(args), count: count)
        }
    }
}
