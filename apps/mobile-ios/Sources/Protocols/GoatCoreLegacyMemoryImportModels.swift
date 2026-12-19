import Foundation

// packages/contracts/src/memory.ts:2079-2214.
public struct GoatCoreLegacyMemoryImportProfile: Codable, Equatable, Sendable, CustomStringConvertible, CustomDebugStringConvertible {
    public let sourceId: String
    public let format: String
    public let parserVersion: String
    public let profile: String
    public let label: String
    public init(sourceId: String, format: String, parserVersion: String, profile: String, label: String) {
        self.sourceId = sourceId; self.format = format; self.parserVersion = parserVersion; self.profile = profile; self.label = label
    }
    public var description: String { "Memory import profile (details redacted)" }
    public var debugDescription: String { description }
    private var valid: Bool {
        GoatCoreMemoryWireValidation.isMemoryID(sourceId) && ["codex", "claude", "omo", "aside"].contains(format) &&
            [parserVersion, profile, label].allSatisfy(GoatCoreMemoryWireValidation.isCanonical)
    }
    private enum Keys: String, CodingKey { case sourceId, format, parserVersion, profile, label }
    public init(from decoder: any Decoder) throws {
        try GoatCoreMemoryWireValidation.rejectUnknown(decoder, allowed: ["sourceId", "format", "parserVersion", "profile", "label"])
        let c = try decoder.container(keyedBy: Keys.self)
        sourceId = try c.decode(String.self, forKey: .sourceId); format = try c.decode(String.self, forKey: .format)
        parserVersion = try c.decode(String.self, forKey: .parserVersion); profile = try c.decode(String.self, forKey: .profile)
        label = try c.decode(String.self, forKey: .label)
        guard valid else { throw DecodingError.dataCorruptedError(forKey: .sourceId, in: c, debugDescription: "Invalid Memory import profile") }
    }
    public func encode(to encoder: any Encoder) throws {
        guard valid else { throw EncodingError.invalidValue(description, .init(codingPath: encoder.codingPath, debugDescription: "Invalid Memory import profile")) }
        var c = encoder.container(keyedBy: Keys.self)
        try c.encode(sourceId, forKey: .sourceId); try c.encode(format, forKey: .format); try c.encode(parserVersion, forKey: .parserVersion)
        try c.encode(profile, forKey: .profile); try c.encode(label, forKey: .label)
    }
}
public struct GoatCoreLegacyMemoryImportPreviewItem: Codable, Equatable, Sendable {
    public let sourceItemKey: String
    public let sourceFingerprint: String?
    public let byteCount: Int
    public let mappingRequired: Bool
    public let title: String?
    public let priorOutcome: String?
    public let issue: String?
    public let memoryId: String?
    public let revisionId: String?
    public let tooLargeForTurnStart: Bool?
    public init(sourceItemKey: String, sourceFingerprint: String?, byteCount: Int, mappingRequired: Bool, title: String?,
                priorOutcome: String? = nil, issue: String? = nil, memoryId: String? = nil, revisionId: String? = nil,
                tooLargeForTurnStart: Bool? = nil) {
        self.sourceItemKey = sourceItemKey; self.sourceFingerprint = sourceFingerprint; self.byteCount = byteCount
        self.mappingRequired = mappingRequired; self.title = title; self.priorOutcome = priorOutcome; self.issue = issue
        self.memoryId = memoryId; self.revisionId = revisionId; self.tooLargeForTurnStart = tooLargeForTurnStart
    }
    private enum CodingKeys: String, CodingKey { case sourceItemKey, sourceFingerprint, byteCount, mappingRequired, title, priorOutcome, issue, memoryId, revisionId, tooLargeForTurnStart }
    private var valid: Bool {
        GoatCoreMemoryWireValidation.isKey(sourceItemKey) && byteCount >= 0 &&
            (sourceFingerprint.map(GoatCoreMemoryWireValidation.isDigest) ?? true) &&
            (title.map { GoatCoreMemoryWireValidation.isCanonical($0) && $0.unicodeScalars.count <= 256 } ?? true) &&
            (priorOutcome.map { ["created", "revised", "noop", "aliased", "suppressed", "rejected", "conflicted"].contains($0) } ?? true) &&
            (issue.map { GoatCoreLegacyMemoryImportError.Issue(rawValue: $0) != nil } ?? true) &&
            (memoryId.map(GoatCoreMemoryWireValidation.isMemoryID) ?? true) &&
            (revisionId.map(GoatCoreMemoryWireValidation.isMemoryID) ?? true) &&
            (tooLargeForTurnStart == nil || tooLargeForTurnStart == true) &&
            ((priorOutcome != "suppressed" && issue != "secret_detected") || title == nil)
    }
    public init(from decoder: any Decoder) throws {
        try GoatCoreMemoryWireValidation.rejectUnknown(decoder, allowed: ["sourceItemKey", "sourceFingerprint", "byteCount", "mappingRequired", "title", "priorOutcome", "issue", "memoryId", "revisionId", "tooLargeForTurnStart"])
        let c = try decoder.container(keyedBy: CodingKeys.self)
        sourceItemKey = try c.decode(String.self, forKey: .sourceItemKey); byteCount = try c.decode(Int.self, forKey: .byteCount)
        mappingRequired = try c.decode(Bool.self, forKey: .mappingRequired)
        if c.contains(.sourceFingerprint) { sourceFingerprint = try c.decode(String.self, forKey: .sourceFingerprint) } else { sourceFingerprint = nil }
        if c.contains(.title) { title = try c.decode(String.self, forKey: .title) } else { title = nil }
        if c.contains(.priorOutcome) { priorOutcome = try c.decode(String.self, forKey: .priorOutcome) } else { priorOutcome = nil }
        if c.contains(.issue) { issue = try c.decode(String.self, forKey: .issue) } else { issue = nil }
        if c.contains(.memoryId) { memoryId = try c.decode(String.self, forKey: .memoryId) } else { memoryId = nil }
        if c.contains(.revisionId) { revisionId = try c.decode(String.self, forKey: .revisionId) } else { revisionId = nil }
        if c.contains(.tooLargeForTurnStart) { tooLargeForTurnStart = try c.decode(Bool.self, forKey: .tooLargeForTurnStart) } else { tooLargeForTurnStart = nil }
        guard valid else { throw DecodingError.dataCorruptedError(forKey: .title, in: c, debugDescription: "Invalid import preview item") }
    }
    public func encode(to encoder: any Encoder) throws {
        guard valid else { throw EncodingError.invalidValue("Memory import item", .init(codingPath: encoder.codingPath, debugDescription: "Invalid import preview item")) }
        var c = encoder.container(keyedBy: CodingKeys.self)
        try c.encode(sourceItemKey, forKey: .sourceItemKey); try c.encode(byteCount, forKey: .byteCount); try c.encode(mappingRequired, forKey: .mappingRequired)
        try c.encodeIfPresent(sourceFingerprint, forKey: .sourceFingerprint); try c.encodeIfPresent(title, forKey: .title)
        try c.encodeIfPresent(priorOutcome, forKey: .priorOutcome); try c.encodeIfPresent(issue, forKey: .issue)
        try c.encodeIfPresent(memoryId, forKey: .memoryId); try c.encodeIfPresent(revisionId, forKey: .revisionId)
        try c.encodeIfPresent(tooLargeForTurnStart, forKey: .tooLargeForTurnStart)
    }
}
public struct GoatCoreLegacyMemoryImportSelector: Codable, Equatable, Sendable {
    public let sourceItemKey: String
    public let sourceFingerprint: String
    public let scope: GoatCoreLegacyMemoryScope
    public let project: GoatCoreLegacyMemoryProjectRef?
    public init(sourceItemKey: String, sourceFingerprint: String, scope: GoatCoreLegacyMemoryScope, project: GoatCoreLegacyMemoryProjectRef? = nil) {
        self.sourceItemKey = sourceItemKey; self.sourceFingerprint = sourceFingerprint; self.scope = scope; self.project = project
    }
    private var valid: Bool {
        guard GoatCoreMemoryWireValidation.isKey(sourceItemKey), GoatCoreMemoryWireValidation.isDigest(sourceFingerprint) else { return false }
        switch scope {
        case .project: return project != nil
        case .user: return project == nil
        case .thread: return true
        }
    }
    private enum Keys: String, CodingKey { case sourceItemKey, sourceFingerprint, scope, project }
    public init(from decoder: any Decoder) throws {
        try GoatCoreMemoryWireValidation.rejectUnknown(decoder, allowed: ["sourceItemKey", "sourceFingerprint", "scope", "project"])
        let c = try decoder.container(keyedBy: Keys.self)
        sourceItemKey = try c.decode(String.self, forKey: .sourceItemKey); sourceFingerprint = try c.decode(String.self, forKey: .sourceFingerprint)
        scope = try c.decode(GoatCoreLegacyMemoryScope.self, forKey: .scope)
        if c.contains(.project) { project = try c.decode(GoatCoreLegacyMemoryProjectRef.self, forKey: .project) } else { project = nil }
        guard valid else { throw DecodingError.dataCorruptedError(forKey: .scope, in: c, debugDescription: "Invalid Memory import selector") }
    }
    public func encode(to encoder: any Encoder) throws {
        guard valid else { throw EncodingError.invalidValue("Memory import selector", .init(codingPath: encoder.codingPath, debugDescription: "Invalid Memory import selector")) }
        var c = encoder.container(keyedBy: Keys.self)
        try c.encode(sourceItemKey, forKey: .sourceItemKey); try c.encode(sourceFingerprint, forKey: .sourceFingerprint)
        try c.encode(scope, forKey: .scope); try c.encodeIfPresent(project, forKey: .project)
    }
}
public struct GoatCoreLegacyMemoryImportItemResult: Codable, Equatable, Sendable {
    public let sourceItemKey: String
    public let outcome: String
    public let issue: String?
    public let capacity: GoatCoreLegacyMemoryCapacityExceeded?
    public let memoryId: String?
    public let revisionId: String?
    public init(sourceItemKey: String, outcome: String, issue: String? = nil, capacity: GoatCoreLegacyMemoryCapacityExceeded? = nil,
                memoryId: String?, revisionId: String?) {
        self.sourceItemKey = sourceItemKey; self.outcome = outcome; self.issue = issue; self.capacity = capacity
        self.memoryId = memoryId; self.revisionId = revisionId
    }
    private enum CodingKeys: String, CodingKey { case sourceItemKey, outcome, issue, capacity, memoryId, revisionId }
    private var valid: Bool {
        GoatCoreMemoryWireValidation.isKey(sourceItemKey) &&
            (memoryId.map(GoatCoreMemoryWireValidation.isMemoryID) ?? true) &&
            (revisionId.map(GoatCoreMemoryWireValidation.isMemoryID) ?? true) &&
            ["created", "revised", "noop", "aliased", "suppressed", "rejected", "conflicted"].contains(outcome) &&
            (issue.map { GoatCoreLegacyMemoryImportError.Issue(rawValue: $0) != nil } ?? true) &&
            (outcome != "rejected" || issue != nil) && ((issue == "capacity_exceeded") == (capacity != nil)) &&
            (capacity == nil || capacity?.isValid == true)
    }
    public init(from decoder: any Decoder) throws {
        try GoatCoreMemoryWireValidation.rejectUnknown(decoder, allowed: ["sourceItemKey", "outcome", "issue", "capacity", "memoryId", "revisionId"])
        let c = try decoder.container(keyedBy: CodingKeys.self)
        sourceItemKey = try c.decode(String.self, forKey: .sourceItemKey); outcome = try c.decode(String.self, forKey: .outcome)
        if c.contains(.issue) { issue = try c.decode(String.self, forKey: .issue) } else { issue = nil }
        if c.contains(.capacity) { capacity = try c.decode(GoatCoreLegacyMemoryCapacityExceeded.self, forKey: .capacity) } else { capacity = nil }
        memoryId = try c.decode(String?.self, forKey: .memoryId); revisionId = try c.decode(String?.self, forKey: .revisionId)
        guard valid else { throw DecodingError.dataCorruptedError(forKey: .outcome, in: c, debugDescription: "Invalid import item result") }
    }
    public func encode(to encoder: any Encoder) throws {
        guard valid else { throw EncodingError.invalidValue(outcome, .init(codingPath: encoder.codingPath, debugDescription: "Invalid import item result")) }
        var c = encoder.container(keyedBy: CodingKeys.self)
        try c.encode(sourceItemKey, forKey: .sourceItemKey); try c.encode(outcome, forKey: .outcome)
        try c.encodeIfPresent(issue, forKey: .issue); try c.encodeIfPresent(capacity, forKey: .capacity)
        try c.encode(memoryId, forKey: .memoryId); try c.encode(revisionId, forKey: .revisionId)
    }
}
public struct GoatCoreLegacyMemoryImportReceipt: Codable, Equatable, Sendable {
    public let operationId: String
    public let sourceId: String
    public let sessionId: String
    public let sessionNewItems: Int
    public let sessionBodyBytes: Int
    public let state: String
    public let items: [GoatCoreLegacyMemoryImportItemResult]
    public let remaining: Int
    public init(operationId: String, sourceId: String, sessionId: String, sessionNewItems: Int, sessionBodyBytes: Int,
                state: String, items: [GoatCoreLegacyMemoryImportItemResult], remaining: Int) {
        self.operationId = operationId; self.sourceId = sourceId; self.sessionId = sessionId; self.sessionNewItems = sessionNewItems
        self.sessionBodyBytes = sessionBodyBytes; self.state = state; self.items = items; self.remaining = remaining
    }
    private enum CodingKeys: String, CodingKey { case operationId, sourceId, sessionId, sessionNewItems, sessionBodyBytes, state, items, remaining }
    private var valid: Bool {
        GoatCoreMemoryWireValidation.isMemoryID(operationId) && GoatCoreMemoryWireValidation.isMemoryID(sourceId) &&
            !sessionId.isEmpty && sessionId == sessionId.trimmingCharacters(in: .whitespacesAndNewlines) &&
            sessionNewItems >= 0 && sessionBodyBytes >= 0 && remaining >= 0 && items.count <= 32 &&
            ["partial", "completed"].contains(state) && ((state == "completed") == (remaining == 0)) && sessionId.utf8.count <= 64
    }
    public init(from decoder: any Decoder) throws {
        try GoatCoreMemoryWireValidation.rejectUnknown(decoder, allowed: ["operationId", "sourceId", "sessionId", "sessionNewItems", "sessionBodyBytes", "state", "items", "remaining"])
        let c = try decoder.container(keyedBy: CodingKeys.self)
        operationId = try c.decode(String.self, forKey: .operationId); sourceId = try c.decode(String.self, forKey: .sourceId)
        sessionId = try c.decode(String.self, forKey: .sessionId); sessionNewItems = try c.decode(Int.self, forKey: .sessionNewItems)
        sessionBodyBytes = try c.decode(Int.self, forKey: .sessionBodyBytes); state = try c.decode(String.self, forKey: .state)
        items = try c.decode([GoatCoreLegacyMemoryImportItemResult].self, forKey: .items); remaining = try c.decode(Int.self, forKey: .remaining)
        guard valid else { throw DecodingError.dataCorruptedError(forKey: .state, in: c, debugDescription: "Invalid import receipt") }
    }
    public func encode(to encoder: any Encoder) throws {
        guard valid else { throw EncodingError.invalidValue(state, .init(codingPath: encoder.codingPath, debugDescription: "Invalid import receipt")) }
        var c = encoder.container(keyedBy: CodingKeys.self)
        try c.encode(operationId, forKey: .operationId); try c.encode(sourceId, forKey: .sourceId); try c.encode(sessionId, forKey: .sessionId)
        try c.encode(sessionNewItems, forKey: .sessionNewItems); try c.encode(sessionBodyBytes, forKey: .sessionBodyBytes)
        try c.encode(state, forKey: .state); try c.encode(items, forKey: .items); try c.encode(remaining, forKey: .remaining)
    }
}
public struct GoatCoreLegacyMemoryImportBaseline: Codable, Equatable, Sendable, CustomStringConvertible, CustomDebugStringConvertible {
    public let sourceItemKey: String
    public let sourceFingerprint: String
    public let scope: GoatCoreLegacyMemoryScope
    public let locallyEdited: Bool
    public init(sourceItemKey: String, sourceFingerprint: String, scope: GoatCoreLegacyMemoryScope, locallyEdited: Bool) {
        self.sourceItemKey = sourceItemKey; self.sourceFingerprint = sourceFingerprint; self.scope = scope; self.locallyEdited = locallyEdited
    }
    public var description: String { "Memory import baseline (details redacted)" }
    public var debugDescription: String { description }
    private var valid: Bool { GoatCoreMemoryWireValidation.isKey(sourceItemKey) && GoatCoreMemoryWireValidation.isDigest(sourceFingerprint) }
    private enum Keys: String, CodingKey { case sourceItemKey, sourceFingerprint, scope, locallyEdited }
    public init(from decoder: any Decoder) throws {
        try GoatCoreMemoryWireValidation.rejectUnknown(decoder, allowed: ["sourceItemKey", "sourceFingerprint", "scope", "locallyEdited"])
        let c = try decoder.container(keyedBy: Keys.self)
        sourceItemKey = try c.decode(String.self, forKey: .sourceItemKey); sourceFingerprint = try c.decode(String.self, forKey: .sourceFingerprint)
        scope = try c.decode(GoatCoreLegacyMemoryScope.self, forKey: .scope); locallyEdited = try c.decode(Bool.self, forKey: .locallyEdited)
        guard valid else { throw DecodingError.dataCorruptedError(forKey: .sourceFingerprint, in: c, debugDescription: "Invalid Memory import baseline") }
    }
    public func encode(to encoder: any Encoder) throws {
        guard valid else { throw EncodingError.invalidValue(description, .init(codingPath: encoder.codingPath, debugDescription: "Invalid Memory import baseline")) }
        var c = encoder.container(keyedBy: Keys.self)
        try c.encode(sourceItemKey, forKey: .sourceItemKey); try c.encode(sourceFingerprint, forKey: .sourceFingerprint)
        try c.encode(scope, forKey: .scope); try c.encode(locallyEdited, forKey: .locallyEdited)
    }
}
public enum GoatCoreLegacyMemoryImportInput: Equatable, Sendable, CustomStringConvertible, CustomDebugStringConvertible {
    public var description: String { "Memory import request (details redacted)" }
    public var debugDescription: String { description }
    case baseline(memorySpaceId: String, after: String?)
    case compare(memorySpaceId: String, sourceId: String, sessionId: String, sourceItemKey: String, sourceFingerprint: String)
    case discover(memorySpaceId: String, format: String)
    case preview(memorySpaceId: String, sourceId: String, includeTurnStartFit: Bool?)
    case apply(memorySpaceId: String, sourceId: String, sessionId: String, operationId: String, items: [GoatCoreLegacyMemoryImportSelector])
    case status(memorySpaceId: String, operationId: String)
}
public enum GoatCoreLegacyMemoryImportResult: Equatable, Sendable, CustomStringConvertible, CustomDebugStringConvertible {
    public var description: String { "Memory import result (content redacted)" }
    public var debugDescription: String { description }
    case baseline(sourceId: String?, items: [GoatCoreLegacyMemoryImportBaseline], next: String?)
    case compare(sourceText: String, savedText: String)
    case discover(sources: [GoatCoreLegacyMemoryImportProfile])
    case preview(sourceId: String, sessionId: String, items: [GoatCoreLegacyMemoryImportPreviewItem])
    case apply(receipt: GoatCoreLegacyMemoryImportReceipt, syncStatus: GoatCoreLegacyMemorySyncStatus)
    case status(receipt: GoatCoreLegacyMemoryImportReceipt, syncStatus: GoatCoreLegacyMemorySyncStatus)
}

extension GoatCoreLegacyMemoryImportInput: Codable {
    private enum Keys: String, CodingKey { case memorySpaceId, action, after, sourceId, sessionId, sourceItemKey, sourceFingerprint, format, includeTurnStartFit, operationId, items }

    private struct UncheckedEncoding: Encodable {
        let value: GoatCoreLegacyMemoryImportInput
        func encode(to encoder: any Encoder) throws { try value.encodeFields(to: encoder) }
    }
    private var withinByteLimit: Bool {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.withoutEscapingSlashes]
        guard let bytes = try? encoder.encode(UncheckedEncoding(value: self)) else { return false }
        return bytes.count <= 65536
    }
    public init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: Keys.self)
        let space = try c.decode(String.self, forKey: .memorySpaceId)
        let kind = try c.decode(String.self, forKey: .action)
        var allowed: Set<String> = ["memorySpaceId", "action"]
        switch kind {
        case "codexBaseline": allowed.insert("after")
        case "compareCodex": allowed.formUnion(["sourceId", "sessionId", "sourceItemKey", "sourceFingerprint"])
        case "discover": allowed.insert("format")
        case "preview": allowed.formUnion(["sourceId", "includeTurnStartFit"])
        case "apply": allowed.formUnion(["sourceId", "sessionId", "operationId", "items"])
        case "status": allowed.insert("operationId")
        default: break
        }
        try GoatCoreMemoryWireValidation.rejectUnknown(decoder, allowed: allowed)
        switch kind {
        case "codexBaseline":
            let after: String?
            if c.contains(.after) { after = try c.decode(String.self, forKey: .after) } else { after = nil }
            self = .baseline(memorySpaceId: space, after: after)
        case "compareCodex": self = .compare(memorySpaceId: space, sourceId: try c.decode(String.self, forKey: .sourceId), sessionId: try c.decode(String.self, forKey: .sessionId), sourceItemKey: try c.decode(String.self, forKey: .sourceItemKey), sourceFingerprint: try c.decode(String.self, forKey: .sourceFingerprint))
        case "discover": self = .discover(memorySpaceId: space, format: try c.decode(String.self, forKey: .format))
        case "preview":
            let fit: Bool?
            if c.contains(.includeTurnStartFit) { fit = try c.decode(Bool.self, forKey: .includeTurnStartFit) } else { fit = nil }
            self = .preview(memorySpaceId: space, sourceId: try c.decode(String.self, forKey: .sourceId), includeTurnStartFit: fit)
        case "apply": self = .apply(memorySpaceId: space, sourceId: try c.decode(String.self, forKey: .sourceId), sessionId: try c.decode(String.self, forKey: .sessionId), operationId: try c.decode(String.self, forKey: .operationId), items: try c.decode([GoatCoreLegacyMemoryImportSelector].self, forKey: .items))
        case "status": self = .status(memorySpaceId: space, operationId: try c.decode(String.self, forKey: .operationId))
        default: throw DecodingError.dataCorruptedError(forKey: .action, in: c, debugDescription: "Unknown memory import action")
        }
        guard valid && withinByteLimit else { throw DecodingError.dataCorruptedError(forKey: .action, in: c, debugDescription: "Invalid memory import input") }
    }
    private var valid: Bool {
        func uuid(_ value: String) -> Bool {
            GoatCoreMemoryWireValidation.isMemoryID(value)
        }
        func key(_ value: String) -> Bool {
            !value.isEmpty && value == value.trimmingCharacters(in: .whitespacesAndNewlines) && value.utf8.count <= 512
        }
        func digest(_ value: String) -> Bool {
            value.count == 64 && value.allSatisfy { ("0"..."9").contains($0) || ("a"..."f").contains($0) }
        }
        func selectorValid(_ item: GoatCoreLegacyMemoryImportSelector) -> Bool {
            guard key(item.sourceItemKey), digest(item.sourceFingerprint) else { return false }
            switch item.scope {
            case .project: return item.project != nil
            case .user: return item.project == nil
            case .thread: return true
            }
        }
        switch self {
        case .baseline(let space, let after): return uuid(space) && (after.map(key) ?? true)
        case .compare(let space, let source, let session, let item, let fingerprint):
            return uuid(space) && uuid(source) && key(session) && key(item) && digest(fingerprint)
        case .discover(let space, let format): return uuid(space) && ["codex", "claude", "omo", "aside"].contains(format)
        case .preview(let space, let source, let fit): return uuid(space) && uuid(source) && (fit == nil || fit == true)
        case .apply(let space, let source, let session, let operation, let items):
            return uuid(space) && uuid(source) && uuid(operation) && key(session) && session.utf8.count <= 64 &&
                (1...32).contains(items.count) && items.allSatisfy(selectorValid)
        case .status(let space, let operation): return uuid(space) && uuid(operation)
        }
    }
    public func encode(to encoder: any Encoder) throws {
        guard valid && withinByteLimit else { throw EncodingError.invalidValue("Memory import request", .init(codingPath: encoder.codingPath, debugDescription: "Invalid memory import input")) }
        try encodeFields(to: encoder)
    }
    private func encodeFields(to encoder: any Encoder) throws {
        var c = encoder.container(keyedBy: Keys.self)
        switch self {
        case .baseline(let space, let after):
            try c.encode(space, forKey: .memorySpaceId); try c.encode("codexBaseline", forKey: .action); try c.encodeIfPresent(after, forKey: .after)
        case .compare(let space, let source, let session, let item, let fingerprint):
            try c.encode(space, forKey: .memorySpaceId); try c.encode("compareCodex", forKey: .action); try c.encode(source, forKey: .sourceId); try c.encode(session, forKey: .sessionId); try c.encode(item, forKey: .sourceItemKey); try c.encode(fingerprint, forKey: .sourceFingerprint)
        case .discover(let space, let format):
            try c.encode(space, forKey: .memorySpaceId); try c.encode("discover", forKey: .action); try c.encode(format, forKey: .format)
        case .preview(let space, let source, let fit):
            try c.encode(space, forKey: .memorySpaceId); try c.encode("preview", forKey: .action); try c.encode(source, forKey: .sourceId); try c.encodeIfPresent(fit, forKey: .includeTurnStartFit)
        case .apply(let space, let source, let session, let operation, let items):
            try c.encode(space, forKey: .memorySpaceId); try c.encode("apply", forKey: .action); try c.encode(source, forKey: .sourceId); try c.encode(session, forKey: .sessionId); try c.encode(operation, forKey: .operationId); try c.encode(items, forKey: .items)
        case .status(let space, let operation):
            try c.encode(space, forKey: .memorySpaceId); try c.encode("status", forKey: .action); try c.encode(operation, forKey: .operationId)
        }
    }
}

extension GoatCoreLegacyMemoryImportResult: Codable {
    private enum Keys: String, CodingKey { case action, sourceId, items, next, sourceText, savedText, sources, sessionId, receipt, syncStatus }

    private struct UncheckedEncoding: Encodable {
        let value: GoatCoreLegacyMemoryImportResult
        func encode(to encoder: any Encoder) throws { try value.encodeFields(to: encoder) }
    }
    private var withinByteLimit: Bool {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.withoutEscapingSlashes]
        guard let bytes = try? encoder.encode(UncheckedEncoding(value: self)) else { return false }
        return bytes.count <= 65536
    }
    private var valid: Bool {
        switch self {
        case .baseline(let source, let items, let next):
            return (source.map(GoatCoreMemoryWireValidation.isMemoryID) ?? true) && items.count <= 64 &&
                (next.map(GoatCoreMemoryWireValidation.isKey) ?? true)
        case .compare(let source, let saved):
            return !source.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && source.utf8.count <= 16384 &&
                !saved.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && saved.utf8.count <= 16384
        case .discover(let sources): return sources.count <= 128
        case .preview(let source, let session, let items):
            return GoatCoreMemoryWireValidation.isMemoryID(source) && GoatCoreMemoryWireValidation.isCanonical(session) && items.count <= 128
        case .apply, .status: return true
        }
    }
    public init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: Keys.self)
        let kind = try c.decode(String.self, forKey: .action)
        var allowed: Set<String> = ["action"]
        switch kind {
        case "codexBaseline": allowed.formUnion(["sourceId", "items", "next"])
        case "compareCodex": allowed.formUnion(["sourceText", "savedText"])
        case "discover": allowed.insert("sources")
        case "preview": allowed.formUnion(["sourceId", "sessionId", "items"])
        case "apply", "status": allowed.formUnion(["receipt", "syncStatus"])
        default: break
        }
        try GoatCoreMemoryWireValidation.rejectUnknown(decoder, allowed: allowed)
        switch kind {
        case "codexBaseline": self = .baseline(sourceId: try c.decode(String?.self, forKey: .sourceId), items: try c.decode([GoatCoreLegacyMemoryImportBaseline].self, forKey: .items), next: try c.decode(String?.self, forKey: .next))
        case "compareCodex": self = .compare(sourceText: try c.decode(String.self, forKey: .sourceText), savedText: try c.decode(String.self, forKey: .savedText))
        case "discover": self = .discover(sources: try c.decode([GoatCoreLegacyMemoryImportProfile].self, forKey: .sources))
        case "preview": self = .preview(sourceId: try c.decode(String.self, forKey: .sourceId), sessionId: try c.decode(String.self, forKey: .sessionId), items: try c.decode([GoatCoreLegacyMemoryImportPreviewItem].self, forKey: .items))
        case "apply": self = .apply(receipt: try c.decode(GoatCoreLegacyMemoryImportReceipt.self, forKey: .receipt), syncStatus: try c.decode(GoatCoreLegacyMemorySyncStatus.self, forKey: .syncStatus))
        case "status": self = .status(receipt: try c.decode(GoatCoreLegacyMemoryImportReceipt.self, forKey: .receipt), syncStatus: try c.decode(GoatCoreLegacyMemorySyncStatus.self, forKey: .syncStatus))
        default: throw DecodingError.dataCorruptedError(forKey: .action, in: c, debugDescription: "Unknown memory import result")
        }
        guard valid && withinByteLimit else { throw DecodingError.dataCorruptedError(forKey: .action, in: c, debugDescription: "Invalid memory import result") }
    }
    public func encode(to encoder: any Encoder) throws {
        guard valid && withinByteLimit else { throw EncodingError.invalidValue(description, .init(codingPath: encoder.codingPath, debugDescription: "Invalid memory import result")) }
        try encodeFields(to: encoder)
    }
    private func encodeFields(to encoder: any Encoder) throws {
        var c = encoder.container(keyedBy: Keys.self)
        switch self {
        case .baseline(let source, let items, let next):
            try c.encode("codexBaseline", forKey: .action); try c.encode(source, forKey: .sourceId); try c.encode(items, forKey: .items); try c.encode(next, forKey: .next)
        case .compare(let source, let saved):
            try c.encode("compareCodex", forKey: .action); try c.encode(source, forKey: .sourceText); try c.encode(saved, forKey: .savedText)
        case .discover(let sources):
            try c.encode("discover", forKey: .action); try c.encode(sources, forKey: .sources)
        case .preview(let source, let session, let items):
            try c.encode("preview", forKey: .action); try c.encode(source, forKey: .sourceId); try c.encode(session, forKey: .sessionId); try c.encode(items, forKey: .items)
        case .apply(let receipt, let status):
            try c.encode("apply", forKey: .action); try c.encode(receipt, forKey: .receipt); try c.encode(status, forKey: .syncStatus)
        case .status(let receipt, let status):
            try c.encode("status", forKey: .action); try c.encode(receipt, forKey: .receipt); try c.encode(status, forKey: .syncStatus)
        }
    }
}
