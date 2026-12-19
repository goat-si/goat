import Foundation

/// Discriminator mirroring RN `ChatAttachment.type` (`packages/contracts/src/chatAttachment.ts:148-206`).
public enum ThreadMessageAttachmentKind: Sendable, Equatable, Hashable, Codable {
    case image
    case file
    /// Forward-compatible unknown attachment type (`ChatUnknownAttachment`), keeping the raw wire type string.
    case unknown(String)

    public var rawType: String {
        switch self {
        case .image: "image"
        case .file: "file"
        case .unknown(let value): value
        }
    }

    public init(rawType: String) {
        switch rawType {
        case "image": self = .image
        case "file": self = .file
        default: self = .unknown(rawType)
        }
    }

    public init(from decoder: any Decoder) throws {
        let container = try decoder.singleValueContainer()
        let raw = try container.decode(String.self)
        self.init(rawType: raw)
    }

    public func encode(to encoder: any Encoder) throws {
        var container = encoder.singleValueContainer()
        try container.encode(rawType)
    }
}

/// Optional provenance metadata on a `ThreadMessageAttachment`, mirroring RN `SnapShotSource` and
/// `PastedTextAttachmentSource` (`packages/contracts/src/chatAttachment.ts:127-170`).
public enum ThreadMessageAttachmentSource: Sendable, Equatable, Hashable, Codable {
    case snapShot(
        capturedAt: String,
        appName: String,
        windowTitle: String,
        accessibleText: String? = nil,
        appIdentifier: String? = nil
    )
    case pastedText
}

/// A sent message attachment mirroring RN `ChatAttachment` (`packages/contracts/src/chatAttachment.ts:148-206`).
public struct ThreadMessageAttachment: Identifiable, Sendable, Equatable, Hashable, Codable {
    public let id: String
    public let kind: ThreadMessageAttachmentKind
    public let name: String
    public let mimeType: String
    public let sizeBytes: Int
    public let source: ThreadMessageAttachmentSource?
    /// Optional local preview image bytes; nil renders RN's placeholder without fetching over the network.
    public let localPreviewData: Data?

    public init(
        id: String,
        kind: ThreadMessageAttachmentKind,
        name: String,
        mimeType: String,
        sizeBytes: Int,
        source: ThreadMessageAttachmentSource? = nil,
        localPreviewData: Data? = nil
    ) {
        self.id = id
        self.kind = kind
        self.name = name
        self.mimeType = mimeType
        self.sizeBytes = sizeBytes
        self.source = source
        self.localPreviewData = localPreviewData
    }
}
