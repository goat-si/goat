import CryptoKit
import Foundation

// Wave 12C split for the 600-line charter cap. Behavior and names are unchanged.
// RN source of truth: origin/goat2 e9ddb6dbec.

// MARK: - Incoming share

public enum IncomingSharePayloadKind: String, Sendable, Equatable, Codable {
    case text
    case url
    case image
    case file
    case audio
    case video
}

public struct IncomingSharePayload: Sendable, Equatable, Codable {
    public var shareType: IncomingSharePayloadKind
    public var value: String
    public var mimeType: String?
    public var originalName: String?
    public var sizeBytes: Int?

    public init(
        shareType: IncomingSharePayloadKind,
        value: String,
        mimeType: String? = nil,
        originalName: String? = nil,
        sizeBytes: Int? = nil
    ) {
        self.shareType = shareType
        self.value = value
        self.mimeType = mimeType
        self.originalName = originalName
        self.sizeBytes = sizeBytes
    }
}

public struct IncomingShareDestination: Sendable, Equatable, Codable {
    public var environmentId: String
    public var projectId: String

    public init(environmentId: String, projectId: String) {
        self.environmentId = environmentId
        self.projectId = projectId
    }
}

public struct IncomingShareAttachment: Identifiable, Sendable, Equatable, Codable {
    public var id: String
    public var type: String
    public var name: String
    public var mimeType: String
    public var sizeBytes: Int
    public var fileURI: String?
    /// Image bytes as `data:<mime>;base64,...` (RN dataUrl); outlives the share extension's temporary files.
    public var dataURL: String?
    /// RN previewUri: the same data URL for images.
    public var previewURI: String?

    public init(
        id: String,
        type: String,
        name: String,
        mimeType: String,
        sizeBytes: Int,
        fileURI: String? = nil,
        dataURL: String? = nil,
        previewURI: String? = nil
    ) {
        self.id = id
        self.type = type
        self.name = name
        self.mimeType = mimeType
        self.sizeBytes = sizeBytes
        self.fileURI = fileURI
        self.dataURL = dataURL
        self.previewURI = previewURI
    }
}

public struct IncomingShareDraft: Identifiable, Sendable, Equatable, Codable {
    public var schemaVersion: Int
    public var id: String
    public var createdAtMs: Int64
    public var destination: IncomingShareDestination?
    public var text: String
    public var attachments: [IncomingShareAttachment]
    public var warnings: [String]

    public init(
        schemaVersion: Int = 1,
        id: String,
        createdAtMs: Int64,
        destination: IncomingShareDestination? = nil,
        text: String,
        attachments: [IncomingShareAttachment] = [],
        warnings: [String] = []
    ) {
        self.schemaVersion = schemaVersion
        self.id = id
        self.createdAtMs = createdAtMs
        self.destination = destination
        self.text = text
        self.attachments = attachments
        self.warnings = warnings
    }
}

public enum IncomingShareIngestResult: Sendable, Equatable {
    case inserted(String)
    case replayed(String)

    public var id: String {
        switch self {
        case .inserted(let id), .replayed(let id): id
        }
    }
}

public enum IncomingShareError: Error, Sendable, Equatable, LocalizedError {
    case unsupported(String)
    case unavailable(String)

    public var errorDescription: String? {
        switch self {
        case .unsupported(let message), .unavailable(let message): message
        }
    }
}

public struct IncomingSharePresentationState: Sendable, Equatable {
    public var presentedShareID: String?
    public var dismissedShareID: String?

    public init(presentedShareID: String? = nil, dismissedShareID: String? = nil) {
        self.presentedShareID = presentedShareID
        self.dismissedShareID = dismissedShareID
    }

    public static let empty = IncomingSharePresentationState()
}

public struct IncomingSharePresentationTransition: Sendable, Equatable {
    public var state: IncomingSharePresentationState
    public var presentShareID: String?

    public init(state: IncomingSharePresentationState, presentShareID: String?) {
        self.state = state
        self.presentShareID = presentShareID
    }
}

public enum IncomingShareCopy {
    public static var unsupportedComposer: String { GoatL10n.sourceText("The shared content is not supported by the composer.") }
    public static var noLongerAvailable: String { GoatL10n.sourceText("The shared content is no longer available.") }
    public static var reservedElsewhere: String { GoatL10n.sourceText("The shared content is already reserved for another project draft.") }
    public static var reservationChanged: String { GoatL10n.sourceText("The shared content reservation changed before it could be released.") }
    public static var importTitle: String { GoatL10n.sourceText("Could not import shared content") }
    public static var dismiss: String { GoatL10n.sourceText("Dismiss") }
    public static var retry: String { GoatL10n.sourceText("Retry") }
    public static let imageByteLimit = 10 * 1024 * 1024
    public static let fileByteLimit = 50 * 1024 * 1024
    public static let attachmentLimit = 100
    public static let imageMimes: Set<String> = ["image/gif", "image/jpeg", "image/png", "image/webp"]
}

public protocol IncomingShareStore: Sendable {
    func load() async throws -> [IncomingShareDraft]
    func write(_ draft: IncomingShareDraft) async throws
    func remove(id: String) async throws
}

/// The share extension handoff (RN incoming-share-native.ts + incomingShareRuntime.ts).
public protocol IncomingShareNativeSource: Sendable {
    func pendingPayloads() async throws -> [IncomingSharePayload]
    /// Acknowledges the handoff after the draft is written. Contract (RN incomingShareRuntime.ts:62-112,
    /// incoming-share-model.ts:58-120): it clears the handoff list only and never deletes a file that a written
    /// draft references through `IncomingShareAttachment.fileURI`; only app-owned temporary copies that no draft
    /// kept may be released. The platform implementation that the trunk keeper wires must honour this.
    func clear() async
}

/// A handoff that says which shared files it left out. Asked right after `pendingPayloads()`.
public protocol IncomingShareOmissionReporting: Sendable {
    func omittedFiles() async -> ShareExtensionOmittedFiles?
}

// RN: apps/mobile/src/features/sharing/incomingShareRuntime.ts:40-49
// JSON.stringify key order is shareType, mimeType, value. mimeType null stays null. "/" is not escaped.
public func incomingShareID(for payloads: [IncomingSharePayload]) -> String {
    let body = payloads.map { payload -> String in
        let mime = payload.mimeType.map { jsJSONString($0) } ?? "null"
        return "{" + "\"shareType\":" + jsJSONString(payload.shareType.rawValue) + ",\"mimeType\":" + mime + ",\"value\":" + jsJSONString(payload.value) + "}"
    }.joined(separator: ",")
    let fingerprint = "[" + body + "]"
    let digest = SHA256.hash(data: Data(fingerprint.utf8))
    let hex = digest.map { String(format: "%02x", $0) }.joined()
    return "share-" + hex
}

// RN: apps/mobile/src/features/sharing/incoming-share-model.ts:195-467
// Limits: packages/contracts/src/chatAttachment.ts:14-23 (100 items, 10 MB images, 50 MB files, gif/jpeg/png/webp).
public func buildIncomingShareDraft(id: String, createdAtMs: Int64, payloads: [IncomingSharePayload]) throws -> IncomingShareDraft {
    var seen = Set<String>()
    var textParts: [String] = []
    for payload in payloads where payload.shareType == .text || payload.shareType == .url {
        let value = payload.value.trimmingCharacters(in: .whitespacesAndNewlines)
        if value.isEmpty || seen.contains(value) { continue }
        seen.insert(value)
        textParts.append(value)
    }
    var attachments: [IncomingShareAttachment] = []
    var warnings: [String] = []
    var warnedLimit = false
    for (index, payload) in payloads.enumerated() {
        guard payload.shareType == .image || payload.shareType == .file || payload.shareType == .audio || payload.shareType == .video else {
            continue
        }
        if attachments.count >= IncomingShareCopy.attachmentLimit {
            if !warnedLimit {
                warnings.append(payload.shareType == .image
                    ? GoatL10n.sourceText("Only the first \(IncomingShareCopy.attachmentLimit) shared images were attached.")
                    : GoatL10n.sourceText("Only the first \(IncomingShareCopy.attachmentLimit) shared files were attached."))
                warnedLimit = true
            }
            continue
        }
        let mime = resolvedShareMime(payload)
        let name = shareDisplayName(payload, index: index, mimeType: mime)
        if payload.shareType == .image {
            if !mime.hasPrefix("image/") {
                warnings.append(GoatL10n.sourceText("One shared item was not a supported image."))
                continue
            }
            if !IncomingShareCopy.imageMimes.contains(mime) {
                warnings.append(GoatL10n.sourceText("'\(name)' is not a supported image type."))
                continue
            }
            guard let size = payload.sizeBytes else {
                warnings.append(GoatL10n.sourceText("Could not read '\(name)'."))
                continue
            }
            if size <= 0 || size > IncomingShareCopy.imageByteLimit {
                warnings.append(GoatL10n.sourceText("'\(name)' exceeds the 10 MB attachment limit."))
                continue
            }
            // RN: apps/mobile/src/features/sharing/incoming-share-model.ts:415-445
            // No image reader is available here; retain the source URI.
            attachments.append(IncomingShareAttachment(id: "\(id)-image-\(index)", type: "image", name: name, mimeType: mime, sizeBytes: size, fileURI: payload.value))
            continue
        }
        guard let size = payload.sizeBytes else {
            warnings.append(GoatL10n.sourceText("The size of '\(name)' could not be determined."))
            continue
        }
        if size <= 0 {
            warnings.append(GoatL10n.sourceText("'\(name)' is empty or could not be read."))
            continue
        }
        if size > IncomingShareCopy.fileByteLimit {
            warnings.append(GoatL10n.sourceText("'\(name)' exceeds the 50 MB attachment limit."))
            continue
        }
        // RN: apps/mobile/src/features/sharing/incoming-share-model.ts:369-376
        attachments.append(IncomingShareAttachment(id: "\(id)-file-\(index)", type: "file", name: name, mimeType: mime, sizeBytes: size, fileURI: payload.value))
    }
    let text = textParts.joined(separator: "\n\n")
    if text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && attachments.isEmpty {
        throw IncomingShareError.unsupported(warnings.first ?? IncomingShareCopy.unsupportedComposer)
    }
    return IncomingShareDraft(id: id, createdAtMs: createdAtMs, text: text, attachments: attachments, warnings: warnings)
}

public struct IncomingShareInbox: Sendable, Equatable {
    public private(set) var drafts: [IncomingShareDraft]

    public init(drafts: [IncomingShareDraft] = []) {
        self.drafts = Self.sorted(drafts)
    }

    public var pending: IncomingShareDraft? { drafts.first }

    public mutating func ingest(payloads: [IncomingSharePayload], nowMs: Int64) throws -> IncomingShareIngestResult {
        let id = incomingShareID(for: payloads)
        if drafts.contains(where: { $0.id == id }) {
            return .replayed(id)
        }
        let draft = try buildIncomingShareDraft(id: id, createdAtMs: nowMs, payloads: payloads)
        drafts.append(draft)
        drafts = Self.sorted(drafts)
        return .inserted(id)
    }

    public mutating func consume(id: String) {
        drafts.removeAll { $0.id == id }
    }

    public mutating func reserve(id: String, destination: IncomingShareDestination) throws {
        guard let index = drafts.firstIndex(where: { $0.id == id }) else {
            throw IncomingShareError.unavailable(IncomingShareCopy.noLongerAvailable)
        }
        if let existing = drafts[index].destination {
            if existing != destination {
                throw IncomingShareError.unavailable(IncomingShareCopy.reservedElsewhere)
            }
            return
        }
        drafts[index].destination = destination
    }

    public mutating func release(id: String, destination: IncomingShareDestination) throws {
        guard let index = drafts.firstIndex(where: { $0.id == id }) else { return }
        guard let existing = drafts[index].destination else { return }
        if existing != destination {
            throw IncomingShareError.unavailable(IncomingShareCopy.reservationChanged)
        }
        drafts[index].destination = nil
    }

    private static func sorted(_ drafts: [IncomingShareDraft]) -> [IncomingShareDraft] {
        drafts.sorted { $0.createdAtMs > $1.createdAtMs }
    }
}

// RN: apps/mobile/src/features/sharing/incoming-share-presentation.ts:16-65
public func nextIncomingSharePresentation(
    state: IncomingSharePresentationState,
    pendingShareID: String?,
    isSheetOpen: Bool
) -> IncomingSharePresentationTransition {
    if isSheetOpen {
        if state.presentedShareID != nil && pendingShareID != state.presentedShareID {
            return IncomingSharePresentationTransition(state: .empty, presentShareID: nil)
        }
        return IncomingSharePresentationTransition(state: state, presentShareID: nil)
    }
    var nextState = state
    if state.presentedShareID != nil {
        if pendingShareID == state.presentedShareID {
            return IncomingSharePresentationTransition(
                state: IncomingSharePresentationState(presentedShareID: nil, dismissedShareID: state.presentedShareID),
                presentShareID: nil
            )
        }
        nextState.presentedShareID = nil
    }
    if pendingShareID == nil {
        return IncomingSharePresentationTransition(state: .empty, presentShareID: nil)
    }
    if nextState.dismissedShareID == pendingShareID {
        return IncomingSharePresentationTransition(state: nextState, presentShareID: nil)
    }
    return IncomingSharePresentationTransition(
        state: IncomingSharePresentationState(presentedShareID: pendingShareID, dismissedShareID: nil),
        presentShareID: pendingShareID
    )
}

func resolvedShareMime(_ payload: IncomingSharePayload) -> String {
    if let mime = payload.mimeType?.trimmingCharacters(in: .whitespacesAndNewlines), !mime.isEmpty {
        return mime.lowercased()
    }
    return payload.shareType == .image ? "image/png" : "application/octet-stream"
}

func shareDisplayName(_ payload: IncomingSharePayload, index: Int, mimeType: String) -> String {
    if let original = payload.originalName?.trimmingCharacters(in: .whitespacesAndNewlines), !original.isEmpty {
        return original
    }
    return shareFallbackName(uri: payload.value, index: index, mimeType: mimeType)
}

// RN: apps/mobile/src/features/sharing/incoming-share-model.ts:251-263
private func shareFallbackName(uri: String, index: Int, mimeType: String) -> String {
    if let url = URL(string: uri) {
        let last = url.path.split(separator: "/").last.map(String.init) ?? ""
        if !last.isEmpty {
            return last.removingPercentEncoding ?? last
        }
    }
    let family = mimeType.split(separator: "/").first.map { $0.lowercased() } ?? ""
    let kind = (family == "image" || family == "audio" || family == "video") ? family : "file"
    let rawExtension = mimeType.split(separator: "/").dropFirst().first.map(String.init) ?? ""
    let cleaned = String(rawExtension.unicodeScalars.filter { scalar in
        let value = scalar.value
        let digit = value >= 48 && value <= 57
        let lower = value >= 97 && value <= 122
        let upper = value >= 65 && value <= 90
        return digit || lower || upper || scalar == "." || scalar == "+" || scalar == "-"
    }).lowercased()
    let ext = cleaned.isEmpty ? (kind == "image" ? "png" : "bin") : cleaned
    return "shared-\(kind)-\(index + 1).\(ext)"
}

private func jsJSONString(_ value: String) -> String {
    var units: [Character] = ["\""]
    for scalar in value.unicodeScalars {
        switch scalar.value {
        case 0x22:
            units.append(contentsOf: ["\\", "\""])
        case 0x5C:
            units.append(contentsOf: ["\\", "\\"])
        case 0x08:
            units.append(contentsOf: ["\\", "b"])
        case 0x0C:
            units.append(contentsOf: ["\\", "f"])
        case 0x0A:
            units.append(contentsOf: ["\\", "n"])
        case 0x0D:
            units.append(contentsOf: ["\\", "r"])
        case 0x09:
            units.append(contentsOf: ["\\", "t"])
        case 0..<0x20:
            units.append(contentsOf: String(format: "\\u%04x", scalar.value))
        default:
            units.append(Character(scalar))
        }
    }
    units.append("\"")
    return String(units)
}



