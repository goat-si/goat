import Foundation

/// Media kind supported by RN Media Studio (`@goat2/contracts-rs` `MediaKind`).
public enum MediaKind: String, Sendable, Equatable, Hashable, Codable, CaseIterable {
    case image
    case video
}

/// Media generation operation (`@goat2/contracts-rs` `MediaOperation`).
public enum MediaOperation: String, Sendable, Equatable, Hashable, Codable, CaseIterable {
    case generateImage = "generate_image"
    case editImage = "edit_image"
    case generateVideo = "generate_video"
}

/// Execution route for a media provider/model (`@goat2/contracts-rs` `MediaRouteKind`).
public enum MediaRouteKind: String, Sendable, Equatable, Hashable, Codable, CaseIterable {
    case byosCli = "byos_cli"
    case byok = "byok"
}

/// Subscription CLI auth state (`@goat2/contracts-rs` `MediaCliAuthState`).
public enum MediaCliAuthState: String, Sendable, Equatable, Hashable, Codable, CaseIterable {
    case notInstalled = "not_installed"
    case notSignedIn = "not_signed_in"
    case signedIn = "signed_in"
}

/// Library filter tabs matching RN `MEDIA_LIBRARY_FILTERS` (`mediaLibrary.ts:5-7`).
public enum MediaLibraryFilter: String, Sendable, Equatable, Hashable, Codable, CaseIterable, Identifiable {
    case all
    case images
    case videos
    case saved

    public var id: String { rawValue }

    public var label: String {
        switch self {
        case .all: return "All"
        case .images: return "Images"
        case .videos: return "Videos"
        case .saved: return "Saved"
        }
    }
}

/// Query parameters for `GET /api/media-gen/library` (`apps/mobile/src/features/media-gen/api.ts:70-77`).
public struct MediaLibraryQuery: Sendable, Equatable, Hashable {
    public let filter: MediaLibraryFilter
    public let cursor: String?
    public let limit: Int

    public init(filter: MediaLibraryFilter = .all, cursor: String? = nil, limit: Int = 60) {
        self.filter = filter
        self.cursor = cursor
        self.limit = max(1, min(100, limit))
    }

    public var kindFilter: MediaKind? {
        switch filter {
        case .images: return .image
        case .videos: return .video
        case .all, .saved: return nil
        }
    }

    public var savedOnly: Bool? {
        filter == .saved ? true : nil
    }
}

/// One generated or saved item in the Media Studio library (`@goat2/contracts-rs` `MediaLibraryItem`).
public struct MediaLibraryItem: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let kind: MediaKind
    public let operation: MediaOperation
    public let prompt: String
    public let revisedPrompt: String?
    public let provider: String
    public let model: String
    public let aspectRatio: String?
    public let width: Int?
    public let height: Int?
    public let durationMs: Int?
    public var saved: Bool
    public let createdAtMs: Int64
    public let fileName: String
    public let mimeType: String?
    public let inputPath: String
    public let url: String?
    public let thumbUrl: String?
    public let urlsExpireAtMs: Int64?
    public let sourceItemId: String?
    /// Optional local PNG/JPEG bytes used by preview/offline fixtures and deterministic snapshot tests.
    public let previewImageData: Data?

    public init(
        id: String,
        kind: MediaKind,
        operation: MediaOperation = .generateImage,
        prompt: String,
        revisedPrompt: String? = nil,
        provider: String = "",
        model: String = "",
        aspectRatio: String? = nil,
        width: Int? = nil,
        height: Int? = nil,
        durationMs: Int? = nil,
        saved: Bool = false,
        createdAtMs: Int64 = 0,
        fileName: String = "",
        mimeType: String? = nil,
        inputPath: String = "",
        url: String? = nil,
        thumbUrl: String? = nil,
        urlsExpireAtMs: Int64? = nil,
        sourceItemId: String? = nil,
        previewImageData: Data? = nil
    ) {
        self.id = id
        self.kind = kind
        self.operation = operation
        self.prompt = prompt
        self.revisedPrompt = revisedPrompt
        self.provider = provider
        self.model = model
        self.aspectRatio = aspectRatio
        self.width = width
        self.height = height
        self.durationMs = durationMs
        self.saved = saved
        self.createdAtMs = createdAtMs
        self.fileName = fileName
        self.mimeType = mimeType
        self.inputPath = inputPath
        self.url = url
        self.thumbUrl = thumbUrl
        self.urlsExpireAtMs = urlsExpireAtMs
        self.sourceItemId = sourceItemId
        self.previewImageData = previewImageData
    }
}

/// Paginated response from `GET /api/media-gen/library` (`@goat2/contracts-rs` `MediaLibraryPage`).
public struct MediaLibraryPage: Sendable, Equatable {
    public let items: [MediaLibraryItem]
    public let nextCursor: String?
    public let total: Int

    public init(items: [MediaLibraryItem], nextCursor: String? = nil, total: Int) {
        self.items = items
        self.nextCursor = nextCursor
        self.total = total
    }
}

/// Local media file downloaded through the paired host transport for sharing (`mobileMediaShare.ts`).
public struct MediaDownloadedFile: Sendable, Equatable, Identifiable {
    public var id: String { localFileURL.absoluteString }
    public let localFileURL: URL
    public let fileName: String
    public let mimeType: String?

    public init(localFileURL: URL, fileName: String, mimeType: String? = nil) {
        self.localFileURL = localFileURL
        self.fileName = fileName
        self.mimeType = mimeType
    }
}

/// Model capability advertised by `GET /api/media-gen/capabilities` (`@goat2/contracts-rs` `MediaModelCapability`).
public struct MediaModelCapability: Identifiable, Sendable, Equatable, Hashable {
    public var id: String { "\(provider):\(modelId)" }
    public let provider: String
    public let modelId: String
    public let displayName: String
    public let routeKind: MediaRouteKind?
    public let configured: Bool
    public let operations: [MediaOperation]
    public let aspectRatios: [String]
    public let resolutions: [String]
    public let durationsSeconds: [Int]
    public let maxReferenceImages: Int
    public let supportsFirstFrame: Bool
    public let supportsMask: Bool
    public let supportsAudio: Bool
    public let r2vMaxResolution: String?

    public init(
        provider: String,
        modelId: String,
        displayName: String,
        routeKind: MediaRouteKind? = nil,
        configured: Bool,
        operations: [MediaOperation],
        aspectRatios: [String] = [],
        resolutions: [String] = [],
        durationsSeconds: [Int] = [],
        maxReferenceImages: Int = 4,
        supportsFirstFrame: Bool = false,
        supportsMask: Bool = false,
        supportsAudio: Bool = false,
        r2vMaxResolution: String? = nil
    ) {
        self.provider = provider
        self.modelId = modelId
        self.displayName = displayName
        self.routeKind = routeKind
        self.configured = configured
        self.operations = operations
        self.aspectRatios = aspectRatios
        self.resolutions = resolutions
        self.durationsSeconds = durationsSeconds
        self.maxReferenceImages = maxReferenceImages
        self.supportsFirstFrame = supportsFirstFrame
        self.supportsMask = supportsMask
        self.supportsAudio = supportsAudio
        self.r2vMaxResolution = r2vMaxResolution
    }
}

/// Provider row advertised by `GET /api/media-gen/capabilities` (`@goat2/contracts-rs` `MediaProviderStatus`).
public struct MediaProviderStatus: Identifiable, Sendable, Equatable, Hashable {
    public var id: String { provider }
    public let provider: String
    public let displayName: String
    public let routeKind: MediaRouteKind
    public var enabled: Bool
    public var detected: Bool
    public var hasStoredKey: Bool
    public var cliAuth: MediaCliAuthState?

    public init(
        provider: String,
        displayName: String,
        routeKind: MediaRouteKind,
        enabled: Bool,
        detected: Bool,
        hasStoredKey: Bool = false,
        cliAuth: MediaCliAuthState? = nil
    ) {
        self.provider = provider
        self.displayName = displayName
        self.routeKind = routeKind
        self.enabled = enabled
        self.detected = detected
        self.hasStoredKey = hasStoredKey
        self.cliAuth = cliAuth
    }
}

/// Capabilities response from `GET /api/media-gen/capabilities` (`@goat2/contracts-rs` `MediaCapabilitiesResponse`).
public struct MediaCapabilitiesResponse: Sendable, Equatable {
    public let models: [MediaModelCapability]
    public let providers: [MediaProviderStatus]

    public init(models: [MediaModelCapability] = [], providers: [MediaProviderStatus] = []) {
        self.models = models
        self.providers = providers
    }
}

/// Request payload for `POST /api/media-gen/generate-image`.
public struct MediaGenerateImageArgs: Sendable, Equatable, Hashable {
    public let prompt: String
    public let model: String
    public let provider: String?
    public let referenceImages: [String]
    public let aspectRatio: String?
    public let resolution: String?
    public let outputFormat: String?
    public let transparentBackground: Bool
    public let outputPath: String?
    public var clientRequestId: String?

    public init(
        prompt: String,
        model: String,
        provider: String? = nil,
        referenceImages: [String] = [],
        aspectRatio: String? = nil,
        resolution: String? = nil,
        outputFormat: String? = nil,
        transparentBackground: Bool = false,
        outputPath: String? = nil,
        clientRequestId: String? = nil
    ) {
        self.prompt = prompt
        self.model = model
        self.provider = provider
        self.referenceImages = referenceImages
        self.aspectRatio = aspectRatio
        self.resolution = resolution
        self.outputFormat = outputFormat
        self.transparentBackground = transparentBackground
        self.outputPath = outputPath
        self.clientRequestId = clientRequestId
    }
}

/// Request payload for `POST /api/media-gen/edit-image`.
public struct MediaEditImageArgs: Sendable, Equatable, Hashable {
    public let prompt: String
    public let model: String
    public let provider: String?
    public let referenceImages: [String]
    public let aspectRatio: String?
    public let resolution: String?
    public let maskPath: String?
    public let outputFormat: String?
    public let transparentBackground: Bool
    public let outputPath: String?
    public var clientRequestId: String?

    public init(
        prompt: String,
        model: String,
        provider: String? = nil,
        referenceImages: [String] = [],
        aspectRatio: String? = nil,
        resolution: String? = nil,
        maskPath: String? = nil,
        outputFormat: String? = nil,
        transparentBackground: Bool = false,
        outputPath: String? = nil,
        clientRequestId: String? = nil
    ) {
        self.prompt = prompt
        self.model = model
        self.provider = provider
        self.referenceImages = referenceImages
        self.aspectRatio = aspectRatio
        self.resolution = resolution
        self.maskPath = maskPath
        self.outputFormat = outputFormat
        self.transparentBackground = transparentBackground
        self.outputPath = outputPath
        self.clientRequestId = clientRequestId
    }
}

/// Request payload for `POST /api/media-gen/generate-video`.
public struct MediaGenerateVideoArgs: Sendable, Equatable, Hashable {
    public let prompt: String
    public let model: String
    public let provider: String?
    public let imagePath: String?
    public let referenceImages: [String]
    public let durationSeconds: Int?
    public let aspectRatio: String?
    public let resolution: String?
    public let audio: Bool?
    public let outputPath: String?
    public var clientRequestId: String?

    public init(
        prompt: String,
        model: String,
        provider: String? = nil,
        imagePath: String? = nil,
        referenceImages: [String] = [],
        durationSeconds: Int? = nil,
        aspectRatio: String? = nil,
        resolution: String? = nil,
        audio: Bool? = nil,
        outputPath: String? = nil,
        clientRequestId: String? = nil
    ) {
        self.prompt = prompt
        self.model = model
        self.provider = provider
        self.imagePath = imagePath
        self.referenceImages = referenceImages
        self.durationSeconds = durationSeconds
        self.aspectRatio = aspectRatio
        self.resolution = resolution
        self.audio = audio
        self.outputPath = outputPath
        self.clientRequestId = clientRequestId
    }
}

/// Discriminated union of Media Studio generation operations (`mediaStudioStore.ts:23-26`).
public enum MediaGenerateRequest: Sendable, Equatable, Hashable {
    case generateImage(MediaGenerateImageArgs)
    case editImage(MediaEditImageArgs)
    case generateVideo(MediaGenerateVideoArgs)

    public var operation: MediaOperation {
        switch self {
        case .generateImage: return .generateImage
        case .editImage: return .editImage
        case .generateVideo: return .generateVideo
        }
    }

    public var kind: MediaKind {
        operation == .generateVideo ? .video : .image
    }

    public var prompt: String {
        switch self {
        case .generateImage(let args): return args.prompt
        case .editImage(let args): return args.prompt
        case .generateVideo(let args): return args.prompt
        }
    }

    public var aspectRatio: String? {
        switch self {
        case .generateImage(let args): return args.aspectRatio
        case .editImage(let args): return args.aspectRatio
        case .generateVideo(let args): return args.aspectRatio
        }
    }

    public func withClientRequestId(_ id: String) -> MediaGenerateRequest {
        switch self {
        case .generateImage(var args):
            args.clientRequestId = id
            return .generateImage(args)
        case .editImage(var args):
            args.clientRequestId = id
            return .editImage(args)
        case .generateVideo(var args):
            args.clientRequestId = id
            return .generateVideo(args)
        }
    }
}

/// Result returned by Media Studio generation endpoints (`@goat2/contracts-rs` `MediaGenerationResult`).
public struct MediaGenerationResult: Sendable, Equatable, Hashable {
    public let libraryItemId: String?
    public let attachmentId: String?
    public let url: String?

    public init(libraryItemId: String? = nil, attachmentId: String? = nil, url: String? = nil) {
        self.libraryItemId = libraryItemId
        self.attachmentId = attachmentId
        self.url = url
    }
}

/// Result returned by `POST /api/media-gen/inputs` (`@goat2/contracts-rs` `MediaInputUploadResult`).
public struct MediaInputUploadResult: Sendable, Equatable, Hashable {
    public let path: String
    public let mimeType: String
    public let sizeBytes: Int

    public init(path: String, mimeType: String, sizeBytes: Int) {
        self.path = path
        self.mimeType = mimeType
        self.sizeBytes = sizeBytes
    }
}
