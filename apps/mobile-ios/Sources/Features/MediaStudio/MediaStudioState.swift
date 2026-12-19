import Foundation

/// High-level screen load state for Media Studio (supports loading, empty, error, and offline states).
public enum MediaStudioLoadState: Sendable, Equatable {
    case idle
    case loading
    case loaded
    case offline(String)
    case failed(String)
}

/// Editable draft used inside the Generate Media sheet.
public struct MediaGenerationDraft: Sendable, Equatable {
    public var provider: String
    public var modelId: String
    public var kind: MediaAssetKind
    public var aspectRatio: String
    public var prompt: String

    public static let supportedAspectRatios: [String] = ["1:1", "4:3", "3:4", "16:9", "9:16", "21:9"]

    public init(
        provider: String = "openai",
        modelId: String = "gpt-image-1",
        kind: MediaAssetKind = .image,
        aspectRatio: String = "16:9",
        prompt: String = ""
    ) {
        self.provider = provider
        self.modelId = modelId
        self.kind = kind
        self.aspectRatio = aspectRatio
        self.prompt = prompt
    }

    public var promptCharacterCount: Int {
        prompt.trimmingCharacters(in: .whitespacesAndNewlines).unicodeScalars.count
    }
}

/// Explicit delete confirmation lifecycle so destructive asset removal always requires confirmation.
public enum MediaDeleteConfirmationState: Sendable, Equatable {
    case none
    case pending(MediaAsset)
    case deleting(assetId: String)
    case deleted(MediaDeletePlan)

    public var pendingAsset: MediaAsset? {
        if case .pending(let asset) = self { return asset }
        return nil
    }

    public var pendingAssetId: String? {
        pendingAsset?.assetId
    }
}

/// Semantic banner message displayed for export, generation, or delete feedback.
public struct MediaStudioActionBanner: Sendable, Equatable {
    public enum Tone: Sendable, Equatable {
        case neutral, success, warning, danger
    }

    public let message: String
    public let tone: Tone

    public init(message: String, tone: Tone) {
        self.message = message
        self.tone = tone
    }
}

/// Validation helpers matching `goat2_client_core::domains::media_studio::validation`.
public enum MediaStudioValidation {
    public static func validatePrompt(_ prompt: String) throws {
        let trimmed = prompt.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.isEmpty {
            throw MediaStudioDomainError.invalidPrompt(reason: "prompt cannot be empty")
        }
        if trimmed.unicodeScalars.count > MAX_MEDIA_PROMPT_CHARS {
            throw MediaStudioDomainError.invalidPrompt(reason: "prompt exceeds \(MAX_MEDIA_PROMPT_CHARS) chars")
        }
    }

    public static func validateAspectRatio(_ aspect: String) throws {
        let parts = aspect.split(separator: ":", omittingEmptySubsequences: false)
        guard parts.count == 2 else {
            throw MediaStudioDomainError.invalidAspectRatio(aspect: aspect)
        }
        let wStr = String(parts[0])
        let hStr = String(parts[1])
        guard
            !wStr.isEmpty, !hStr.isEmpty,
            wStr.unicodeScalars.allSatisfy({ $0 >= "0" && $0 <= "9" }),
            hStr.unicodeScalars.allSatisfy({ $0 >= "0" && $0 <= "9" }),
            let width = UInt32(wStr), let height = UInt32(hStr),
            width >= 1, width <= 64, height >= 1, height <= 64
        else {
            throw MediaStudioDomainError.invalidAspectRatio(aspect: aspect)
        }
    }

    public static func validateCachePath(_ path: String) throws {
        if path.isEmpty || path.trimmingCharacters(in: .whitespacesAndNewlines) != path || path.contains("\0") {
            throw MediaStudioDomainError.invalidCachePath(
                path: path, reason: "cache path cannot be empty, have outer whitespace, or contain NUL"
            )
        }
        let bytes = Array(path.utf8)
        let hasDrivePrefix = bytes.count >= 2
            && ((bytes[0] >= 65 && bytes[0] <= 90) || (bytes[0] >= 97 && bytes[0] <= 122))
            && bytes[1] == 58
        if path.hasPrefix("/") || path.contains("\\") || hasDrivePrefix {
            throw MediaStudioDomainError.invalidCachePath(
                path: path, reason: "cache path must be a relative POSIX path inside the preview cache root"
            )
        }
        if path.split(separator: "/", omittingEmptySubsequences: false).contains(where: { $0.isEmpty || $0 == "." || $0 == ".." }) {
            throw MediaStudioDomainError.invalidCachePath(
                path: path, reason: "cache path cannot contain empty, '.', or '..' segments"
            )
        }
    }
}

/// Deterministic byte formatter for Media Studio asset cards and cache occupancy stats.
public enum MediaByteFormatter {
    public static func format(_ bytes: UInt64) -> String {
        if bytes < 1_024 { return "\(bytes) B" }
        let kb = Double(bytes) / 1_024.0
        if kb < 1_024.0 { return String(format: "%.1f KB", kb) }
        let mb = kb / 1_024.0
        if mb < 1_024.0 { return String(format: "%.1f MB", mb) }
        return String(format: "%.2f GB", mb / 1_024.0)
    }
}

public extension MediaAsset {
    static let previewCatalog: [MediaAsset] = [
        MediaAsset(
            assetId: "asset-studio-01", environmentId: "env-mac-studio", kind: .image, source: .generated,
            modelId: "gpt-image-1", aspectRatio: "16:9", mimeType: "image/png", width: 1920, height: 1080,
            byteSize: 2_458_624, prompt: "Minimalist industrial hardware workstation on matte aluminum desk",
            createdAtMs: 1_765_000_300_000, jobId: "mjob-seed-01", exportState: .idle
        ),
        MediaAsset(
            assetId: "asset-studio-02", environmentId: "env-mac-studio", kind: .video, source: .generated,
            modelId: "sora-2", aspectRatio: "9:16", mimeType: "video/mp4", width: 1080, height: 1920,
            byteSize: 14_680_064, prompt: "Slow studio orbit around brushed titanium telemetry enclosure",
            createdAtMs: 1_765_000_200_000, jobId: "mjob-seed-02", exportState: .exported(destination: "Photos Library")
        ),
        MediaAsset(
            assetId: "asset-studio-03", environmentId: "env-mac-studio", kind: .audio, source: .uploaded,
            modelId: nil, aspectRatio: "1:1", mimeType: "audio/wav", width: 0, height: 0,
            byteSize: 4_194_304, prompt: "Ambient telemetry chime master recording",
            createdAtMs: 1_765_000_100_000, jobId: nil, exportState: .idle
        ),
        MediaAsset(
            assetId: "asset-studio-04", environmentId: "env-mac-studio", kind: .image, source: .uploaded,
            modelId: nil, aspectRatio: "4:3", mimeType: "image/jpeg", width: 1600, height: 1200,
            byteSize: 1_120_400, prompt: "Architecture diagram capture for release review",
            createdAtMs: 1_765_000_050_000, jobId: nil, exportState: .idle
        ),
    ]
}

public extension MediaGenerationJob {
    static let previewJobs: [MediaGenerationJob] = [
        MediaGenerationJob(
            jobId: "mjob_preview_01", environmentId: "env-mac-studio", provider: "openai", modelId: "gpt-image-1",
            kind: .image, aspectRatio: "16:9", prompt: "High-contrast blueprint schematic of a distributed relay node",
            status: .running, progressPercent: 64, createdAtMs: 1_765_000_400_000, updatedAtMs: 1_765_000_412_000
        ),
        MediaGenerationJob(
            jobId: "mjob_preview_02", environmentId: "env-mac-studio", provider: "openai", modelId: "sora-2",
            kind: .video, aspectRatio: "16:9", prompt: "Clean neutral-monochrome screen transition reel for release notes",
            status: .queued, progressPercent: 0, createdAtMs: 1_765_000_420_000, updatedAtMs: 1_765_000_420_000
        ),
    ]
}
