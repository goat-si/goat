import Foundation

/// One `web_search` or `file_search` result parsed from `item["results"]` (RN `itemDetail.ts:288-339`).
public enum ThreadFeedSearchResult: Sendable, Equatable, Hashable {
    case file(fileName: String, line: Int?, column: Int?, preview: String?)
    case web(title: String?, url: String?, snippet: String?)
}

public enum ThreadScreenCellStatus: String, Sendable, Equatable, Hashable {
    case running, completed, failed, blocked, cancelled
}

public enum ThreadScreenCellTargetKind: String, Sendable, Equatable, Hashable {
    case browser, desktop, site, app, phone
}

public struct ThreadScreenCellImage: Sendable, Equatable, Hashable {
    public let attachmentID: String
    public let mimeType: String
    public let width: Int
    public let height: Int
    public let byteLen: Int?

    public init(attachmentID: String, mimeType: String = "image/png", width: Int = 1280, height: Int = 800, byteLen: Int? = nil) {
        self.attachmentID = attachmentID
        self.mimeType = mimeType
        self.width = max(1, width)
        self.height = max(1, height)
        self.byteLen = byteLen
    }
}

public struct ThreadScreenCellReceipt: Sendable, Equatable, Hashable {
    public let action: String
    public let target: String?
    public let status: String?
    public let detail: String?

    public init(action: String, target: String? = nil, status: String? = nil, detail: String? = nil) {
        self.action = action
        self.target = target
        self.status = status
        self.detail = detail
    }
}

/// Structured ScreenCell / CUA metadata matching RN `ScreenCellTimelineModel` (`screenCellPresentation.ts`).
public struct ThreadScreenCellData: Sendable, Equatable, Hashable {
    public let title: String
    public let usesActionFallbackTitle: Bool
    public let targetLabel: String?
    public let targetKind: ThreadScreenCellTargetKind?
    public let activityLabel: String?
    public let actionCount: Int?
    public let action: String
    public let status: ThreadScreenCellStatus
    public let durationMs: Int?
    public let durationLabel: String?
    public let images: [ThreadScreenCellImage]
    public let receipts: [ThreadScreenCellReceipt]
    public let diagnosticNote: String?
    public let engineLabel: String?
    public let engineReason: String?
    /// SHA-256 of the target's cached icon on the host (`ScreenTargetLabel.iconHash`), drawn by `WorkLogSurfaceIconView`.
    public let iconHash: String?

    public init(
        title: String, usesActionFallbackTitle: Bool = false, targetLabel: String? = nil,
        targetKind: ThreadScreenCellTargetKind? = nil, activityLabel: String? = nil, actionCount: Int? = nil,
        action: String = "run", status: ThreadScreenCellStatus = .completed, durationMs: Int? = nil,
        durationLabel: String? = nil, images: [ThreadScreenCellImage] = [], receipts: [ThreadScreenCellReceipt] = [],
        diagnosticNote: String? = nil, engineLabel: String? = nil, engineReason: String? = nil, iconHash: String? = nil
    ) {
        self.title = title; self.usesActionFallbackTitle = usesActionFallbackTitle
        self.targetLabel = targetLabel; self.targetKind = targetKind; self.activityLabel = activityLabel
        self.actionCount = actionCount; self.action = action; self.status = status
        self.durationMs = durationMs; self.durationLabel = durationLabel; self.images = images
        self.receipts = receipts; self.diagnosticNote = diagnosticNote
        self.engineLabel = engineLabel; self.engineReason = engineReason; self.iconHash = iconHash
    }

    public var canExpand: Bool {
        !images.isEmpty || !receipts.isEmpty || diagnosticNote != nil || engineReason != nil
    }

    /// RN `formatScreenCellInlineRow` (`screenCellPresentation.ts:680-715`).
    public var inlinePrimary: String {
        if let targetLabel, let activityLabel { return "\(targetLabel) · \(activityLabel)" }
        if let targetLabel {
            return (usesActionFallbackTitle || title == targetLabel) ? targetLabel : "\(targetLabel) · \(title)"
        }
        return activityLabel ?? title
    }

    public var inlineMeta: String? {
        var parts: [String] = []
        if let count = actionCount, count > 0 { parts.append(count == 1 ? "1 action" : "\(count) actions") }
        let hideSubsecondRunning = status == .running && (durationMs ?? 0) < 1000
        if !hideSubsecondRunning, let durationLabel { parts.append(Self.compactDuration(durationLabel)) }
        switch status {
        case .failed: parts.append("Failed")
        case .blocked: parts.append("Blocked")
        case .cancelled: parts.append("Cancelled")
        case .running, .completed: break
        }
        return parts.isEmpty ? nil : parts.joined(separator: " · ")
    }

    /// RN `compactDurationLabel` (`screenCellText.ts:264-270`): removes space before trailing `ms`/`s` only when single-unit (`"420 ms"` -> `"420ms"`, `"2.4 s"` -> `"2.4s"`, keeping `"2m 5s"` intact).
    private static func compactDuration(_ text: String) -> String {
        guard !text.contains("m ") else { return text }
        if text.hasSuffix(" ms") { return String(text.dropLast(3)) + "ms" }
        if text.hasSuffix(" s") { return String(text.dropLast(2)) + "s" }
        return text
    }
}

/// RN-parity secret, metacopy, stack-frame, JSON-dump, and hostname sanitizer (`screenCellText.ts` & `screenCellPresentation.ts`).
public enum ThreadScreenCellSanitizer {
    private static let metaTokens = [
        "screen_run", "goat_screen_run", "mcp__goat__goat_screen_run",
        "screen_cell", "dynamic_tool", "cua-driver", "cua_driver", "turn_item", "tool_call", "structuredcontent",
    ]
    private static let secretPatterns: [String] = [
        #"(?i)\b(?:password|passwd|secret|token|api[_-]key|authorization|typed[_-]text|auth[_-]token|pty[_-]auth[_-]token|trace[_-]auth[_-]token)\s*[:=]\s*\S"#,
        #"(?i)\bbearer\s+[A-Za-z0-9._~+/=-]{8,}"#,
        #"\bsk-[A-Za-z0-9_-]{10,}\b"#,
        #"\bghp_[A-Za-z0-9]{10,}\b"#,
        #"\bxox[baprs]-[A-Za-z0-9-]{10,}\b"#,
        #"(?i)\bakia[A-Za-z0-9]{12,}\b"#,
        #"(?i)\beyj[A-Za-z0-9_-]{12,}\.[A-Za-z0-9_-]{8,}\b"#,
    ]
    private static let stackFramePattern = #"\s+at\s+(?:[A-Za-z0-9_$.<>]+\s+\(|/|[A-Za-z]:\\).*$"#
    private static let truncatedJSONPattern = #"^\{\s*"[^"]+"\s*:"#

    public static func hasSecretValue(_ text: String) -> Bool {
        secretPatterns.contains { text.range(of: $0, options: .regularExpression) != nil }
    }

    public static func looksLikeJSONDump(_ text: String) -> Bool {
        let t = text.trimmingCharacters(in: .whitespacesAndNewlines)
        return (t.hasPrefix("{") && t.hasSuffix("}"))
            || (t.hasPrefix("[") && t.hasSuffix("]"))
            || t.range(of: truncatedJSONPattern, options: .regularExpression) != nil
    }

    public static func removeStackFrame(_ text: String) -> String {
        text.replacingOccurrences(of: stackFramePattern, with: "", options: .regularExpression)
            .trimmingCharacters(in: .whitespacesAndNewlines)
    }

    public static func extractSafeHostname(_ raw: String?) -> String? {
        guard let trimmed = raw?.trimmingCharacters(in: .whitespacesAndNewlines),
              !trimmed.isEmpty, trimmed.count <= 2048, !hasSecretValue(trimmed),
              let comps = URLComponents(string: trimmed),
              let scheme = comps.scheme?.lowercased(), scheme == "http" || scheme == "https",
              (comps.user ?? "").isEmpty, (comps.password ?? "").isEmpty,
              let host = comps.host?.trimmingCharacters(in: .whitespacesAndNewlines),
              !host.isEmpty, host.count <= 120 else { return nil }
        return host
    }

    public static func sanitizeText(_ raw: String?, maxLen: Int, stripStackFrame: Bool = false) -> String? {
        guard let raw else { return nil }
        var first = raw.components(separatedBy: .newlines).first ?? raw
        if stripStackFrame { first = removeStackFrame(first) }
        let cleaned = first.unicodeScalars.filter { !CharacterSet.controlCharacters.contains($0) }.map(String.init).joined()
            .replacingOccurrences(of: "\u{2014}", with: " - ")
            .components(separatedBy: .whitespacesAndNewlines).filter { !$0.isEmpty }.joined(separator: " ")
            .trimmingCharacters(in: .whitespacesAndNewlines)
        guard !cleaned.isEmpty, !looksLikeJSONDump(cleaned) else { return nil }
        let lower = cleaned.lowercased()
        guard !metaTokens.contains(where: { lower.contains($0) }), !hasSecretValue(cleaned) else { return nil }
        return cleaned.count <= maxLen ? cleaned : "\(String(cleaned.prefix(maxLen - 1)).trimmingCharacters(in: .whitespaces))…"
    }
}

/// Resource link returned in `dynamic_tool` output blocks (`itemDetail.ts:25-46`).
public struct ThreadWorkItemOutputLink: Identifiable, Sendable, Equatable, Hashable {
    public let uri: String
    public let name: String
    public var id: String { "\(uri)\u{0}\(name)" }
    public init(uri: String, name: String) { self.uri = uri; self.name = name }
}

/// Image extracted from lazy `get_turn_item` output (base64 raster block or attachment ref).
public enum ThreadWorkItemOutputImage: Identifiable, Sendable, Equatable, Hashable {
    case base64(id: String, mimeType: String, data: Data)
    case attachment(ThreadScreenCellImage)
    public var id: String { switch self { case .base64(let id, _, _): id; case .attachment(let img): img.attachmentID } }
}

/// Full parsed payload returned from lazy `get_turn_item` fetch for an expanded work-log row.
public struct ThreadWorkItemFetchedDetail: Sendable, Equatable {
    public let callText: String?
    public let outputText: String?
    public let links: [ThreadWorkItemOutputLink]
    public let images: [ThreadWorkItemOutputImage]
    public let screenCell: ThreadScreenCellData?
    public let exitCode: Int?

    public init(
        callText: String? = nil, outputText: String? = nil, links: [ThreadWorkItemOutputLink] = [],
        images: [ThreadWorkItemOutputImage] = [], screenCell: ThreadScreenCellData? = nil, exitCode: Int? = nil
    ) {
        self.callText = callText; self.outputText = outputText; self.links = links
        self.images = images; self.screenCell = screenCell; self.exitCode = exitCode
    }

    public var hasRenderableContent: Bool {
        let hasCall = !(callText?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ?? true)
        let hasOut = !(outputText?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ?? true)
        return hasCall || hasOut || !links.isEmpty || !images.isEmpty || (screenCell?.canExpand == true) || (exitCode ?? 0) != 0
    }
}
