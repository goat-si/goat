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

/// Bounds of a `SnapShotAccessibilityNode` (`packages/contracts/src/chatAttachment.ts:44-49`).
public struct ThreadMessageAttachmentSnapShotBounds: Sendable, Equatable, Hashable, Codable {
    public let x: Int
    public let y: Int
    public let width: Int
    public let height: Int

    public init(x: Int, y: Int, width: Int, height: Int) {
        self.x = x
        self.y = y
        self.width = width
        self.height = height
    }
}

/// Pixel dimensions of a captured image in `SnapShotAccessibility` (`packages/contracts/src/chatAttachment.ts:102`).
public struct ThreadMessageAttachmentSnapShotImageSize: Sendable, Equatable, Hashable, Codable {
    public let width: Int
    public let height: Int

    public init(width: Int, height: Int) {
        self.width = width
        self.height = height
    }
}

/// Checked state of a `SnapShotAccessibilityNode` (`packages/contracts/src/chatAttachment.ts:54`).
public enum ThreadMessageAttachmentSnapShotCheckedState: String, Sendable, Equatable, Hashable, Codable {
    case on
    case off
    case mixed
}

/// Accessibility state flags on a `SnapShotAccessibilityNode` (`packages/contracts/src/chatAttachment.ts:51-61`).
public struct ThreadMessageAttachmentSnapShotAccessibilityState: Sendable, Equatable, Hashable, Codable {
    public let active: Bool?
    public let busy: Bool?
    public let checked: ThreadMessageAttachmentSnapShotCheckedState?
    public let editable: Bool?
    public let enabled: Bool?
    public let expanded: Bool?
    public let focused: Bool?
    public let selected: Bool?
    public let visible: Bool?

    public init(
        active: Bool? = nil,
        busy: Bool? = nil,
        checked: ThreadMessageAttachmentSnapShotCheckedState? = nil,
        editable: Bool? = nil,
        enabled: Bool? = nil,
        expanded: Bool? = nil,
        focused: Bool? = nil,
        selected: Bool? = nil,
        visible: Bool? = nil
    ) {
        self.active = active
        self.busy = busy
        self.checked = checked
        self.editable = editable
        self.enabled = enabled
        self.expanded = expanded
        self.focused = focused
        self.selected = selected
        self.visible = visible
    }
}

/// Accessibility tree node in `SnapShotAccessibility` (`packages/contracts/src/chatAttachment.ts:63-91`).
public struct ThreadMessageAttachmentSnapShotAccessibilityNode: Sendable, Equatable, Hashable, Codable {
    public let role: String
    public let name: String?
    public let value: String?
    public let description: String?
    public let bounds: ThreadMessageAttachmentSnapShotBounds?
    public let state: ThreadMessageAttachmentSnapShotAccessibilityState?
    public let actions: [String]?
    public let children: [ThreadMessageAttachmentSnapShotAccessibilityNode]

    public init(
        role: String,
        name: String? = nil,
        value: String? = nil,
        description: String? = nil,
        bounds: ThreadMessageAttachmentSnapShotBounds? = nil,
        state: ThreadMessageAttachmentSnapShotAccessibilityState? = nil,
        actions: [String]? = nil,
        children: [ThreadMessageAttachmentSnapShotAccessibilityNode] = []
    ) {
        self.role = role
        self.name = name
        self.value = value
        self.description = description
        self.bounds = bounds
        self.state = state
        self.actions = actions
        self.children = children
    }

    private enum CodingKeys: String, CodingKey {
        case role
        case name
        case value
        case description
        case bounds
        case state
        case actions
        case children
    }

    public init(from decoder: any Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        role = try container.decode(String.self, forKey: .role)
        name = try container.decodeIfPresent(String.self, forKey: .name)
        value = try container.decodeIfPresent(String.self, forKey: .value)
        description = try container.decodeIfPresent(String.self, forKey: .description)
        bounds = try container.decode(ThreadMessageAttachmentSnapShotBounds?.self, forKey: .bounds)
        state = try container.decodeIfPresent(ThreadMessageAttachmentSnapShotAccessibilityState.self, forKey: .state)
        actions = try container.decodeIfPresent([String].self, forKey: .actions)
        children = try container.decode([ThreadMessageAttachmentSnapShotAccessibilityNode].self, forKey: .children)
    }

    public func encode(to encoder: any Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encode(role, forKey: .role)
        try container.encodeIfPresent(name, forKey: .name)
        try container.encodeIfPresent(value, forKey: .value)
        try container.encodeIfPresent(description, forKey: .description)
        if let bounds {
            try container.encode(bounds, forKey: .bounds)
        } else {
            try container.encodeNil(forKey: .bounds)
        }
        try container.encodeIfPresent(state, forKey: .state)
        try container.encodeIfPresent(actions, forKey: .actions)
        try container.encode(children, forKey: .children)
    }
}

/// Structured accessibility payload on `SnapShotSource` (`packages/contracts/src/chatAttachment.ts:93-105`).
public enum ThreadMessageAttachmentSnapShotAccessibility: Sendable, Equatable, Hashable, Codable {
    case flatText(text: String, truncated: Bool)
    case elementTree(
        coordinateSpace: String = "captured-image",
        imageSize: ThreadMessageAttachmentSnapShotImageSize,
        truncated: Bool,
        root: ThreadMessageAttachmentSnapShotAccessibilityNode
    )

    private enum CodingKeys: String, CodingKey {
        case format
        case text
        case truncated
        case coordinateSpace
        case imageSize
        case root
    }

    public init(from decoder: any Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        let format = try container.decode(String.self, forKey: .format)
        switch format {
        case "flat-text":
            let text = try container.decode(String.self, forKey: .text)
            let truncated = try container.decode(Bool.self, forKey: .truncated)
            self = .flatText(text: text, truncated: truncated)
        case "element-tree":
            let coordinateSpace = try container.decode(String.self, forKey: .coordinateSpace)
            guard coordinateSpace == "captured-image" else {
                throw DecodingError.dataCorruptedError(
                    forKey: .coordinateSpace,
                    in: container,
                    debugDescription: "Unsupported SnapShotAccessibility coordinateSpace: \(coordinateSpace)"
                )
            }
            let imageSize = try container.decode(ThreadMessageAttachmentSnapShotImageSize.self, forKey: .imageSize)
            let truncated = try container.decode(Bool.self, forKey: .truncated)
            let root = try container.decode(ThreadMessageAttachmentSnapShotAccessibilityNode.self, forKey: .root)
            self = .elementTree(
                coordinateSpace: coordinateSpace,
                imageSize: imageSize,
                truncated: truncated,
                root: root
            )
        default:
            throw DecodingError.dataCorruptedError(
                forKey: .format,
                in: container,
                debugDescription: "Unsupported SnapShotAccessibility format: \(format)"
            )
        }
    }

    public func encode(to encoder: any Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case .flatText(let text, let truncated):
            try container.encode("flat-text", forKey: .format)
            try container.encode(text, forKey: .text)
            try container.encode(truncated, forKey: .truncated)
        case .elementTree(let coordinateSpace, let imageSize, let truncated, let root):
            try container.encode("element-tree", forKey: .format)
            try container.encode(coordinateSpace, forKey: .coordinateSpace)
            try container.encode(imageSize, forKey: .imageSize)
            try container.encode(truncated, forKey: .truncated)
            try container.encode(root, forKey: .root)
        }
    }
}

/// Optional provenance metadata on a `ThreadMessageAttachment`, mirroring RN `SnapShotSource` and
/// `PastedTextAttachmentSource` (`packages/contracts/src/chatAttachment.ts:129-145, 158-159`).
public enum ThreadMessageAttachmentSource: Sendable, Equatable, Hashable, Codable {
    case snapShot(
        capturedAt: String,
        appName: String,
        windowTitle: String,
        accessibleText: String? = nil,
        appIdentifier: String? = nil,
        accessibility: ThreadMessageAttachmentSnapShotAccessibility? = nil,
        appIconDataUrl: String? = nil
    )
    case pastedText

    private enum CodingKeys: String, CodingKey {
        case tag = "_tag"
        case kind
        case capturedAt
        case appName
        case windowTitle
        case accessibleText
        case accessibility
        case appIdentifier
        case appIconDataUrl
    }

    public init(from decoder: any Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        if let tag = try container.decodeIfPresent(String.self, forKey: .tag) {
            guard tag == "pasted-text" else {
                throw DecodingError.dataCorruptedError(
                    forKey: .tag,
                    in: container,
                    debugDescription: "Unsupported ChatAttachment source _tag: \(tag)"
                )
            }
            self = .pastedText
            return
        }
        if let kind = try container.decodeIfPresent(String.self, forKey: .kind) {
            guard kind == "snap-shot" else {
                throw DecodingError.dataCorruptedError(
                    forKey: .kind,
                    in: container,
                    debugDescription: "Unsupported ChatAttachment source kind: \(kind)"
                )
            }
            let capturedAt = try container.decode(String.self, forKey: .capturedAt)
            let appName = try container.decode(String.self, forKey: .appName)
            let windowTitle = try container.decode(String.self, forKey: .windowTitle)
            let accessibleText = try container.decodeIfPresent(String.self, forKey: .accessibleText)
            let accessibility = try container.decodeIfPresent(
                ThreadMessageAttachmentSnapShotAccessibility.self,
                forKey: .accessibility
            )
            let appIdentifier = try container.decodeIfPresent(String.self, forKey: .appIdentifier)
            let appIconDataUrl = try container.decodeIfPresent(String.self, forKey: .appIconDataUrl)
            self = .snapShot(
                capturedAt: capturedAt,
                appName: appName,
                windowTitle: windowTitle,
                accessibleText: accessibleText,
                appIdentifier: appIdentifier,
                accessibility: accessibility,
                appIconDataUrl: appIconDataUrl
            )
            return
        }
        throw DecodingError.dataCorruptedError(
            forKey: .tag,
            in: container,
            debugDescription: "ChatAttachment source must specify _tag or kind"
        )
    }

    public func encode(to encoder: any Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case .pastedText:
            try container.encode("pasted-text", forKey: .tag)
        case .snapShot(
            let capturedAt,
            let appName,
            let windowTitle,
            let accessibleText,
            let appIdentifier,
            let accessibility,
            let appIconDataUrl
        ):
            try container.encode("snap-shot", forKey: .kind)
            try container.encode(capturedAt, forKey: .capturedAt)
            try container.encode(appName, forKey: .appName)
            try container.encode(windowTitle, forKey: .windowTitle)
            try container.encodeIfPresent(accessibleText, forKey: .accessibleText)
            try container.encodeIfPresent(accessibility, forKey: .accessibility)
            try container.encodeIfPresent(appIdentifier, forKey: .appIdentifier)
            try container.encodeIfPresent(appIconDataUrl, forKey: .appIconDataUrl)
        }
    }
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

    private enum CodingKeys: String, CodingKey {
        case id
        case attachmentId
        case kind = "type"
        case name
        case filename
        case mimeType
        case sizeBytes
        case blob
        case source
    }

    private struct BlobSizeContainer: Decodable {
        let sizeBytes: Int?
    }

    public init(from decoder: any Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        let rawID = (try container.decodeIfPresent(String.self, forKey: .id)
            ?? container.decodeIfPresent(String.self, forKey: .attachmentId))?
            .trimmingCharacters(in: .whitespacesAndNewlines)
        guard let decodedID = rawID, !decodedID.isEmpty else {
            throw DecodingError.keyNotFound(
                CodingKeys.id,
                DecodingError.Context(codingPath: decoder.codingPath, debugDescription: "Missing attachment id/attachmentId")
            )
        }
        id = decodedID

        let rawName = (try container.decodeIfPresent(String.self, forKey: .name)
            ?? container.decodeIfPresent(String.self, forKey: .filename))?
            .trimmingCharacters(in: .whitespacesAndNewlines)
        guard let decodedName = rawName, !decodedName.isEmpty else {
            throw DecodingError.keyNotFound(
                CodingKeys.name,
                DecodingError.Context(codingPath: decoder.codingPath, debugDescription: "Missing attachment name/filename")
            )
        }
        name = decodedName

        let decodedMime = (try container.decodeIfPresent(String.self, forKey: .mimeType))?
            .trimmingCharacters(in: .whitespacesAndNewlines)
        mimeType = (decodedMime?.isEmpty == false) ? decodedMime! : "application/octet-stream"

        if let explicitKind = try container.decodeIfPresent(ThreadMessageAttachmentKind.self, forKey: .kind) {
            kind = explicitKind
        } else {
            let lowerMime = mimeType
                .split(separator: ";", maxSplits: 1, omittingEmptySubsequences: false)
                .first?
                .trimmingCharacters(in: .whitespacesAndNewlines)
                .lowercased() ?? ""
            let ext = URL(fileURLWithPath: name).pathExtension.lowercased()
            let imageExts: Set<String> = ["png", "jpg", "jpeg", "heic", "heif", "webp", "gif"]
            kind = (lowerMime.hasPrefix("image/") || imageExts.contains(ext)) ? .image : .file
        }

        if let explicitSize = try container.decodeIfPresent(Int.self, forKey: .sizeBytes) {
            sizeBytes = max(0, explicitSize)
        } else if let blob = try? container.decodeIfPresent(BlobSizeContainer.self, forKey: .blob),
                  let blobSize = blob.sizeBytes {
            sizeBytes = max(0, blobSize)
        } else {
            sizeBytes = 0
        }

        source = try container.decodeIfPresent(ThreadMessageAttachmentSource.self, forKey: .source)
        localPreviewData = nil
    }

    public func encode(to encoder: any Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encode(kind, forKey: .kind)
        try container.encode(id, forKey: .id)
        try container.encode(name, forKey: .name)
        try container.encode(mimeType, forKey: .mimeType)
        try container.encode(sizeBytes, forKey: .sizeBytes)
        try container.encodeIfPresent(source, forKey: .source)
    }
}
