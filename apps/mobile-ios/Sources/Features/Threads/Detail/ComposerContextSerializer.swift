import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif
import SwiftUI

// MARK: - Remote Thread ID Parser (`<env>::goat2-remote:<node>:<raw>` / `goat2-remote:<node>:<raw>`)

/// Canonical parser splitting scoped (`<env>::<id>`) and relayed remote (`goat2-remote:<node>:<raw>`)
/// thread identifiers into `(remoteNodeID, rawThreadID)` so `$`, `@`, `/`, `prompt_suggestion`, and
/// `contextRecords` always route to the thread's real logical environment and wire `threadId`.
public enum ComposerRemoteThreadIDParser {
    public struct Parsed: Sendable, Equatable, Hashable {
        public let scopedEnvironmentID: String?
        public let remoteNodeID: String?
        public let rawThreadID: String

        public var logicalEnvironmentID: String? { remoteNodeID ?? scopedEnvironmentID }
    }

    public static func parse(_ value: String) -> Parsed {
        let trimmed = value.trimmingCharacters(in: .whitespacesAndNewlines)
        let scoped = HostScopedThreadID.parse(trimmed)
        let scopedEnv = scoped?.environmentID.trimmingCharacters(in: .whitespacesAndNewlines)
        let inner = (scoped?.threadID ?? trimmed).trimmingCharacters(in: .whitespacesAndNewlines)
        if inner.hasPrefix("goat2-remote:") {
            let parts = inner.split(separator: ":", maxSplits: 2, omittingEmptySubsequences: false)
            if parts.count == 3 {
                let node = String(parts[1]).trimmingCharacters(in: .whitespacesAndNewlines)
                let raw = String(parts[2]).trimmingCharacters(in: .whitespacesAndNewlines)
                if !node.isEmpty, !raw.isEmpty {
                    return Parsed(
                        scopedEnvironmentID: scopedEnv?.isEmpty == false ? scopedEnv : nil,
                        remoteNodeID: node,
                        rawThreadID: raw
                    )
                }
            }
        }
        return Parsed(
            scopedEnvironmentID: scopedEnv?.isEmpty == false ? scopedEnv : nil,
            remoteNodeID: nil,
            rawThreadID: inner
        )
    }
}

// MARK: - Rust Wire `ComposerContextRecord` (`crates/goat2-contracts/src/context.rs`)

/// Structured context record serialized into `contextRecords` on `send_input` & `create_side_chat`.
public struct ComposerWireContextRecord: Sendable, Equatable, Hashable {
    public enum Kind: String, Sendable, Equatable, Hashable { case app, thread }

    public struct MachineRef: Sendable, Equatable, Hashable {
        public let nodeID: String
        public let name: String
        public init(nodeID: String, name: String) { self.nodeID = nodeID; self.name = name }
    }

    public let kind: Kind
    public let mentionID: String
    public let appBundleID: String?
    public let name: String?
    public let threadID: String?
    public let title: String?
    public let machine: MachineRef?
    /// The bot whose own chat this thread is, when it was picked as a bot. The host reads it for display only.
    public var botID: String?
    public var botName: String?

    public static func app(mentionID: String, appBundleID: String, name: String?) -> ComposerWireContextRecord {
        ComposerWireContextRecord(
            kind: .app, mentionID: mentionID, appBundleID: appBundleID, name: name,
            threadID: nil, title: nil, machine: nil
        )
    }

    public static func thread(
        mentionID: String, threadID: String, title: String?, machine: MachineRef? = nil, botID: String? = nil, botName: String? = nil
    ) -> ComposerWireContextRecord {
        ComposerWireContextRecord(
            kind: .thread, mentionID: mentionID, appBundleID: nil, name: nil,
            threadID: threadID, title: title, machine: machine, botID: botID, botName: botName
        )
    }

    public func wireDictionary() -> [String: Any] {
        switch kind {
        case .app:
            var dict: [String: Any] = ["kind": "app", "mentionId": mentionID, "appBundleId": appBundleID ?? ""]
            if let name, !name.isEmpty { dict["name"] = name }
            return dict
        case .thread:
            var dict: [String: Any] = ["kind": "thread", "mentionId": mentionID, "threadId": threadID ?? ""]
            if let title, !title.isEmpty { dict["title"] = title }
            if let machine { dict["machine"] = ["nodeId": machine.nodeID, "name": machine.name] }
            if let botID { dict["botId"] = botID }
            if let botName { dict["botName"] = botName }
            return dict
        }
    }
}

/// Prepared payload ready for `send_input` or `create_side_chat`.
public struct PreparedComposerSendPayload: Sendable, Equatable {
    public let text: String
    public let contextRecords: [ComposerWireContextRecord]
    public var wireContextRecords: [[String: Any]] { contextRecords.map { $0.wireDictionary() } }
}

/// Visible composer chip derived from active context links in the draft text.
public struct ComposerDraftContextChip: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let label: String
    public let iconKind: GoatContextChipIconKind
    public let rangeUTF16Start: Int
    public let rangeUTF16End: Int
}

/// Thread-mention metadata registry preserving origin machine (`nodeId`/`name`) for remote `@thread:` picks.
public final class ComposerThreadMentionRegistry: @unchecked Sendable {
    public static let shared = ComposerThreadMentionRegistry()
    private static let maxEntries = 256

    public struct Entry: Sendable, Equatable {
        public let rawThreadID: String
        public let title: String
        public let machineID: String?
        public let machineName: String?
        /// The bot whose chat the thread is, once it was offered as one.
        public var bot: CrossThreadBot?
    }

    private let lock = NSLock()
    private var byRawID: [String: Entry] = [:]
    private var order: [String] = []

    public init() {}

    public func register(rawThreadID: String, title: String, machineID: String?, machineName: String?) {
        let parsed = ComposerRemoteThreadIDParser.parse(rawThreadID)
        let key = parsed.rawThreadID
        guard !key.isEmpty else { return }
        let resolvedMachineID = parsed.remoteNodeID ?? machineID?.trimmingCharacters(in: .whitespacesAndNewlines)
        lock.withLock {
            byRawID[key] = Entry(
                rawThreadID: key, title: title,
                machineID: resolvedMachineID?.isEmpty == false ? resolvedMachineID : nil,
                machineName: machineName?.trimmingCharacters(in: .whitespacesAndNewlines),
                bot: byRawID[key]?.bot
            )
            order.removeAll { $0 == key }
            order.append(key)
            while order.count > Self.maxEntries {
                byRawID.removeValue(forKey: order.removeFirst())
            }
        }
    }

    /// Offers `bot` as a mention of its chat, so that the sent record names the bot.
    func register(bot: CrossThreadBot, rawThreadID: String) {
        register(rawThreadID: rawThreadID, title: bot.name, machineID: bot.machineID, machineName: nil)
        lock.withLock { byRawID[ComposerRemoteThreadIDParser.parse(rawThreadID).rawThreadID]?.bot = bot }
    }

    public func lookup(rawThreadID: String) -> Entry? {
        let key = ComposerRemoteThreadIDParser.parse(rawThreadID).rawThreadID
        return lock.withLock { byRawID[key] }
    }
}

// MARK: - Canonical Serializer (`<goat_context version="1">` + `contextRecords`)

/// Canonical serializer matching Desktop `composerCapabilityContext.ts`, RN `turnCapabilities.ts` /
/// `commandMethod.ts`, and Rust `crates/goat2-contracts/src/context.rs`.
public enum ComposerContextSerializer {
    public static let maxContextRecords = 32
    public static let maxContextIDChars = 128
    public static let maxContextLabelChars = 200
    public static let maxContextFieldChars = 2048

    private static let appContextPrefix = "app_"
    /// Exact `APP_CONTEXT_ID_MAX_BYTES = (128 - 4) / 2 - 1 = 61` (`packages/shared/src/appContextId.ts:8`).
    public static let appContextIDMaxBytes = (maxContextIDChars - appContextPrefix.count) / 2 - 1

    private static let contextEnvelopeOpen = #"<goat_context version="1">"#
    private static let contextEnvelopeClose = "</goat_context>"

    private static let webPageRoutingNote =
        "Web pages, even in a browser the user names such as Chrome, go through GOAT's browser: screen.tab() or screen.openTab() in goat_screen_run, or the GOAT preview tools. screen.app() is for native apps and a browser's own dialogs, never for page content."

    private static let computerUseEnvelopeEntry = """
        <context kind="capability" id="capability_computer-use">
        capability: computer-use
        The user asked you to use computer use for this turn: see and operate apps on this computer with the computer use tools, following the computer use guidance in your instructions.
        \(webPageRoutingNote)
        If those tools are not in your tool list, do not work around it with scripts or other input tools. Tell the user computer use is unavailable for this turn and that they can set it up in Settings > Computer, or ask for admission with computer_use.request when this thread runs unattended.
        </context>
        """

    private static let browserEnvelopeEntry = """
        <context kind="capability" id="capability_browser">
        capability: browser
        The user asked you to use GOAT's built-in browser for this turn: open, read and operate web pages in it so the user can watch the page in the preview.
        \(webPageRoutingNote)
        If the preview tools are not in your tool list, tell the user the built-in browser is unavailable for this turn instead of using another browser.
        </context>
        """

    private static let phoneEnvelopeEntry = """
        <context kind="capability" id="capability_phone">
        capability: phone
        Use GOAT's Phone Use tools (device.list/device.open and screen.phone() in goat_screen_run) to see and operate a connected phone, iOS Simulator, or Android emulator for this turn.
        </context>
        """

    /// Encodes a desktop app identifier into `app_<hex>` matching `packages/shared/src/appContextId.ts`.
    public static func appContextID(forAppID id: String) -> String? {
        let trimmed = id.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }
        let bytes = Array(trimmed.utf8)
        guard bytes.count <= appContextIDMaxBytes else { return nil }
        return appContextPrefix + bytes.map { String(format: "%02x", $0) }.joined()
    }

    /// Decodes an `app_<hex>` context ID back to the canonical app identifier.
    public static func appID(fromContextID contextID: String) -> String? {
        guard contextID.hasPrefix(appContextPrefix) else { return nil }
        let hex = String(contextID.dropFirst(appContextPrefix.count))
        guard !hex.isEmpty, hex.count % 2 == 0, hex.count <= appContextIDMaxBytes * 2 else { return nil }
        var bytes: [UInt8] = []
        bytes.reserveCapacity(hex.count / 2)
        var idx = hex.startIndex
        while idx < hex.endIndex {
            let next = hex.index(idx, offsetBy: 2)
            let pair = hex[idx..<next]
            guard pair.allSatisfy({ ($0 >= "0" && $0 <= "9") || ($0 >= "a" && $0 <= "f") }),
                  let byte = UInt8(pair, radix: 16) else { return nil }
            bytes.append(byte)
            idx = next
        }
        return String(bytes: bytes, encoding: .utf8)
    }

    /// Serializes composer draft text into provider text (with inline readable references + trailing
    /// `<goat_context version="1">` for capabilities) and structured `contextRecords` (`app`, `thread`).
    public static func prepareForSend(
        text: String,
        currentEnvironmentID: String? = nil,
        threadRegistry: ComposerThreadMentionRegistry = .shared
    ) -> PreparedComposerSendPayload {
        guard mayHoldReferences(text) else {
            return PreparedComposerSendPayload(text: text, contextRecords: [])
        }
        let occurrences = collectOccurrencesOutsideCode(in: text)
        guard !occurrences.isEmpty else { return PreparedComposerSendPayload(text: text, contextRecords: []) }

        var capabilityOrder: [String] = []
        var seenCapabilities = Set<String>()
        var records: [ComposerWireContextRecord] = []
        var recordIndexByMentionID: [String: Int] = [:]
        var usedMentionIDs = Set<String>()
        var outParts: [String] = []
        var cursorUTF16 = 0
        let nsText = text as NSString

        for occ in occurrences {
            if occ.startUTF16 > cursorUTF16 {
                outParts.append(nsText.substring(with: NSRange(location: cursorUTF16, length: occ.startUTF16 - cursorUTF16)))
            }
            cursorUTF16 = occ.endUTF16
            switch occ.parsed {
            case .capability(let capID, let defaultLabel):
                if seenCapabilities.insert(capID).inserted { capabilityOrder.append(capID) }
                let cleanLabel = sanitizeProviderMarkerLabel(occ.label.isEmpty ? defaultLabel : occ.label)
                outParts.append("[Capability: \(cleanLabel); ref=\(capID)]")

            case .app(let contextID, let appID):
                let displayName = sanitizeLabel(occ.label.isEmpty ? appID : occ.label) ?? appID
                if let safeAppField = sanitizeField(appID), records.count < maxContextRecords {
                    let mentionID = makeValidMentionID(
                        raw: contextID, existingIndexByID: recordIndexByMentionID, records: records,
                        candidate: { .app(mentionID: $0, appBundleID: safeAppField, name: displayName) },
                        used: &usedMentionIDs, index: records.count
                    )
                    if recordIndexByMentionID[mentionID] == nil {
                        recordIndexByMentionID[mentionID] = records.count
                        records.append(.app(mentionID: mentionID, appBundleID: safeAppField, name: displayName))
                    }
                }
                outParts.append("[@\(escapeReadableMarkdownLabel(displayName))](app:\(percentEncodeURIComponent(appID)))")

            case .thread(let rawOrRemoteID, let contextIDHint):
                let parsedID = ComposerRemoteThreadIDParser.parse(rawOrRemoteID)
                let rawThreadID = parsedID.rawThreadID
                let registered = threadRegistry.lookup(rawThreadID: rawThreadID)
                let title = sanitizeLabel(occ.label.isEmpty ? (registered?.title ?? "") : occ.label) ?? GoatThreadTitle.untitled
                let candidateNodeID = parsedID.remoteNodeID ?? registered?.machineID
                let remoteMachine: ComposerWireContextRecord.MachineRef? = {
                    guard let nodeID = candidateNodeID?.trimmingCharacters(in: .whitespacesAndNewlines),
                          !nodeID.isEmpty,
                          MobileWireRoutingBridge.isValidHostEnvironmentID(nodeID) else { return nil }
                    let curEnv = currentEnvironmentID?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
                    // A link that names its machine keeps it when nobody says where the message goes.
                    guard curEnv.isEmpty ? parsedID.remoteNodeID != nil : nodeID != curEnv else { return nil }
                    return ComposerWireContextRecord.MachineRef(nodeID: nodeID, name: sanitizeLabel(registered?.machineName) ?? nodeID)
                }()
                let bot = registered?.bot.map { botChatContextRecord(botId: $0.botID, name: $0.name, chatThreadId: rawThreadID) }
                let botID = sanitizeField(bot?.botId ?? ""), botName = botID == nil ? nil : sanitizeLabel(bot?.botName)
                if let safeThreadID = sanitizeField(rawThreadID), records.count < maxContextRecords {
                    let mentionID = makeValidMentionID(
                        raw: contextIDHint ?? "thread_\(safeThreadID)",
                        existingIndexByID: recordIndexByMentionID, records: records,
                        candidate: { .thread(mentionID: $0, threadID: safeThreadID, title: title, machine: remoteMachine, botID: botID, botName: botName) },
                        used: &usedMentionIDs, index: records.count
                    )
                    if recordIndexByMentionID[mentionID] == nil {
                        recordIndexByMentionID[mentionID] = records.count
                        records.append(.thread(
                            mentionID: mentionID, threadID: safeThreadID, title: title, machine: remoteMachine, botID: botID, botName: botName
                        ))
                    }
                }
                let escapedTitle = escapeReadableMarkdownLabel(title)
                let encodedID = percentEncodeURIComponent(rawThreadID), noun = botID == nil ? "Thread" : "Bot"
                if let remoteMachine {
                    outParts.append("[\(noun): \(escapedTitle)](thread:\(percentEncodeURIComponent(remoteMachine.nodeID)):\(encodedID))")
                } else {
                    outParts.append("[\(noun): \(escapedTitle)](thread:\(encodedID))")
                }
            }
        }

        if cursorUTF16 < nsText.length { outParts.append(nsText.substring(from: cursorUTF16)) }
        var resultText = outParts.joined()
        if !capabilityOrder.isEmpty {
            let entries = capabilityOrder.compactMap { capID -> String? in
                switch capID {
                case "capability_computer-use": return computerUseEnvelopeEntry
                case "capability_browser": return browserEnvelopeEntry
                case "capability_phone": return phoneEnvelopeEntry
                default: return nil
                }
            }
            if !entries.isEmpty {
                resultText = "\(resultText)\n\n\(contextEnvelopeOpen)\n\(entries.joined(separator: "\n"))\n\(contextEnvelopeClose)"
            }
        }
        return PreparedComposerSendPayload(text: resultText, contextRecords: records)
    }

    public static func applyToSideChatPayload(
        _ payload: inout [String: Any], prompt: String, currentEnvironmentID: String?
    ) {
        let prepared = prepareForSend(text: prompt, currentEnvironmentID: currentEnvironmentID)
        payload["prompt"] = prepared.text
        if !prepared.wireContextRecords.isEmpty { payload["contextRecords"] = prepared.wireContextRecords }
    }

    /// Extracts visible composer context chips (outside closed code blocks & matched inline code spans).
    public static func extractChips(from text: String) -> [ComposerDraftContextChip] {
        guard mayHoldReferences(text) else {
            return []
        }
        return collectOccurrencesOutsideCode(in: text).enumerated().map { index, occ in
            let iconKind: GoatContextChipIconKind
            let fallbackLabel: String
            switch occ.parsed {
            case .capability(let id, let defaultLabel):
                fallbackLabel = defaultLabel
                iconKind = (id == "capability_browser") ? .globe : (id == "capability_phone" ? .smartphone : .monitor)
            case .app(_, let appID):
                iconKind = .monitor; fallbackLabel = appID
            case .thread(let rawID, _):
                iconKind = .messagesSquare; fallbackLabel = ComposerRemoteThreadIDParser.parse(rawID).rawThreadID
            }
            let display = occ.label.trimmingCharacters(in: .whitespacesAndNewlines)
            return ComposerDraftContextChip(
                id: "\(occ.startUTF16):\(occ.endUTF16):\(index)",
                label: display.isEmpty ? fallbackLabel : display,
                iconKind: iconKind, rangeUTF16Start: occ.startUTF16, rangeUTF16End: occ.endUTF16
            )
        }
    }

    /// Removes one context chip's markdown token (plus an adjacent space if present) from the draft text.
    public static func removingChip(_ chip: ComposerDraftContextChip, from text: String) -> String {
        let ns = text as NSString
        guard chip.rangeUTF16Start >= 0, chip.rangeUTF16End <= ns.length, chip.rangeUTF16Start < chip.rangeUTF16End else {
            return text
        }
        var end = chip.rangeUTF16End
        if end < ns.length, ns.character(at: end) == 32 { end += 1 }
        return ns.substring(to: chip.rangeUTF16Start) + ns.substring(from: end)
    }

    // MARK: - Closed Code Fence & Matched Inline Code Ranges (`composerCapabilityContext.ts:81-165`)

    struct UTF16Span { let start: Int; let end: Int }

    static func closedCodeRanges(in text: String) -> [UTF16Span] {
        guard text.contains("`") || text.contains("~") else { return [] }
        let units = Array(text.utf16)
        let fences = closedFencedCodeRanges(units: units)
        var spans: [UTF16Span] = []
        var cursor = 0
        for fence in fences {
            if fence.start > cursor { spans.append(contentsOf: matchedInlineCodeRanges(units: units, start: cursor, end: fence.start)) }
            spans.append(fence)
            cursor = fence.end
        }
        if cursor < units.count { spans.append(contentsOf: matchedInlineCodeRanges(units: units, start: cursor, end: units.count)) }
        return spans
    }

    private static func closedFencedCodeRanges(units: [UInt16]) -> [UTF16Span] {
        struct Line { let start: Int; let end: Int; let contentEnd: Int }
        var lines: [Line] = []
        var pos = 0
        while pos < units.count {
            var end = pos
            while end < units.count && units[end] != 10 { end += 1 }
            let contentEnd = (end > pos && units[end - 1] == 13) ? end - 1 : end
            let lineEnd = end < units.count ? end + 1 : end
            lines.append(Line(start: pos, end: lineEnd, contentEnd: contentEnd))
            pos = lineEnd
        }
        func stripLead(_ s: Int, _ e: Int) -> Int {
            var p = s
            while p < e, units[p] == 32 || units[p] == 9 || units[p] == 62 { p += 1 }
            return p
        }
        var ranges: [UTF16Span] = []
        var i = 0
        while i < lines.count {
            let line = lines[i]
            let p = stripLead(line.start, line.contentEnd)
            if p < line.contentEnd && (units[p] == 96 || units[p] == 126) {
                let marker = units[p]
                var run = 0
                while p + run < line.contentEnd && units[p + run] == marker { run += 1 }
                if run >= 3 {
                    let infoHasTick = marker == 96 && (p + run ..< line.contentEnd).contains { units[$0] == 96 }
                    if !infoHasTick {
                        var closeIdx = -1
                        for j in (i + 1) ..< lines.count {
                            let cLine = lines[j]
                            let cp = stripLead(cLine.start, cLine.contentEnd)
                            if cp < cLine.contentEnd && units[cp] == marker {
                                var cRun = 0
                                while cp + cRun < cLine.contentEnd && units[cp + cRun] == marker { cRun += 1 }
                                if cRun >= run {
                                    var tail = cp + cRun
                                    while tail < cLine.contentEnd && (units[tail] == 32 || units[tail] == 9) { tail += 1 }
                                    if tail == cLine.contentEnd { closeIdx = j; break }
                                }
                            }
                        }
                        if closeIdx != -1 {
                            ranges.append(UTF16Span(start: line.start, end: lines[closeIdx].end))
                            i = closeIdx + 1
                            continue
                        }
                    }
                }
            }
            i += 1
        }
        return ranges
    }

    private static func matchedInlineCodeRanges(units: [UInt16], start: Int, end: Int) -> [UTF16Span] {
        var ranges: [UTF16Span] = []
        var pos = start
        while pos < end {
            if units[pos] != 96 { pos += 1; continue }
            var tickEnd = pos + 1
            while tickEnd < end && units[tickEnd] == 96 { tickEnd += 1 }
            let tickLen = tickEnd - pos
            var search = tickEnd
            var closeStart = -1
            while search < end {
                if units[search] == 10 {
                    if search + 1 < end && units[search + 1] == 10 { break }
                    if search + 2 < end && units[search + 1] == 13 && units[search + 2] == 10 { break }
                }
                if units[search] == 96 {
                    var runEnd = search + 1
                    while runEnd < end && units[runEnd] == 96 { runEnd += 1 }
                    if runEnd - search == tickLen { closeStart = search; break }
                    search = runEnd
                    continue
                }
                search += 1
            }
            if closeStart != -1 {
                ranges.append(UTF16Span(start: pos, end: closeStart + tickLen))
                pos = closeStart + tickLen
            } else {
                pos = tickEnd
            }
        }
        return ranges
    }

    // MARK: - Threads as the host keeps them

    /// `thread:id` and `thread:machine:id`, what `prepareForSend` writes. A message that comes back to the composer has it.
    static let sentThreadPattern = #"thread:[^\s):/][^\s)]{0,511}"#

    static func mayHoldReferences(_ text: String) -> Bool {
        text.contains("](goat-context://") || text.contains("](goat-thread://") || text.contains("](capability:") || text.contains("](thread:")
    }

    /// The title in `[Thread: title](thread:id)`.
    static func title(ofSentThreadLabel label: String) -> String {
        var title = label.trimmingCharacters(in: .whitespaces)
        for noun in ["Thread: ", "Bot: "] where title.hasPrefix(noun) { title.removeFirst(noun.count); break }
        return title.replacingOccurrences(of: "&#91;", with: "[").replacingOccurrences(of: "&#93;", with: "]")
            .replacingOccurrences(of: "\\\\", with: "\\")
    }

    // MARK: - Parsing & Escaping Internals

    private enum ParsedToken {
        case capability(id: String, defaultLabel: String)
        case app(contextID: String, appID: String)
        case thread(rawOrRemoteID: String, contextIDHint: String?)
    }

    private struct TokenOccurrence {
        let startUTF16: Int
        let endUTF16: Int
        let label: String
        let parsed: ParsedToken
    }

    /// ICU-escaped character class disallowing `[`, `]`, and `\n` in labels (`composerContextReferences.ts:44`).
    private static let linkRegex: NSRegularExpression? = try? NSRegularExpression(
        pattern: #"(?<!!)\[([^\[\]\n]{0,512})\]\(((?:goat-context://v1/[a-z][a-z0-9-]{0,39}/[A-Za-z0-9_-]{1,128})|(?:goat-thread://v1/[^\s)]{1,256})|(?:\#(sentThreadPattern))|(?:capability:(?:browser|computer-use|phone)))\)"#,
        options: []
    )

    private static func collectOccurrencesOutsideCode(in text: String) -> [TokenOccurrence] {
        guard let regex = linkRegex else { return [] }
        let ns = text as NSString
        let matches = regex.matches(in: text, range: NSRange(location: 0, length: ns.length))
        guard !matches.isEmpty else { return [] }
        let codeSpans = closedCodeRanges(in: text)
        var spanIdx = 0
        var results: [TokenOccurrence] = []
        for match in matches {
            let mStart = match.range.location
            let mEnd = mStart + match.range.length
            while spanIdx < codeSpans.count && codeSpans[spanIdx].end <= mStart { spanIdx += 1 }
            if spanIdx < codeSpans.count && mEnd > codeSpans[spanIdx].start { continue }
            let href = ns.substring(with: match.range(at: 2))
            let written = ns.substring(with: match.range(at: 1))
            let label = href.hasPrefix("thread:") ? title(ofSentThreadLabel: written) : written
            guard let parsed = parseHref(href) else { continue }
            results.append(TokenOccurrence(startUTF16: mStart, endUTF16: mEnd, label: label, parsed: parsed))
        }
        return results
    }

    private static func parseHref(_ href: String) -> ParsedToken? {
        switch href {
        case "capability:browser": return .capability(id: "capability_browser", defaultLabel: "Browser")
        case "capability:computer-use": return .capability(id: "capability_computer-use", defaultLabel: "Computer")
        case "capability:phone": return .capability(id: "capability_phone", defaultLabel: "Phone")
        default: break
        }
        if href.hasPrefix("thread:") {
            let parts = href.dropFirst("thread:".count).split(separator: ":", maxSplits: 1, omittingEmptySubsequences: false)
                .map { $0.removingPercentEncoding ?? String($0) }
            guard parts.allSatisfy({ !$0.isEmpty }) else { return nil }
            return .thread(rawOrRemoteID: parts.count == 2 ? "goat2-remote:\(parts[0]):\(parts[1])" : parts[0], contextIDHint: nil)
        }
        if href.hasPrefix("goat-thread://v1/") {
            let rawID = String(href.dropFirst("goat-thread://v1/".count)).trimmingCharacters(in: .whitespacesAndNewlines)
            return rawID.isEmpty ? nil : .thread(rawOrRemoteID: rawID, contextIDHint: nil)
        }
        guard href.hasPrefix("goat-context://v1/") else { return nil }
        let parts = String(href.dropFirst("goat-context://v1/".count)).split(separator: "/", maxSplits: 1, omittingEmptySubsequences: false)
        guard parts.count == 2 else { return nil }
        let kind = String(parts[0]), contextID = String(parts[1])
        switch kind {
        case "capability":
            if contextID == "capability_computer-use" { return .capability(id: "capability_computer-use", defaultLabel: "Computer") }
            if contextID == "capability_browser" { return .capability(id: "capability_browser", defaultLabel: "Browser") }
            if contextID == "capability_phone" { return .capability(id: "capability_phone", defaultLabel: "Phone") }
            return appID(fromContextID: contextID).map { .app(contextID: contextID, appID: $0) }
        case "phone-capability":
            return contextID == "capability_phone" ? .capability(id: "capability_phone", defaultLabel: "Phone") : nil
        case "thread":
            let rawID = contextID.hasPrefix("thread_") ? String(contextID.dropFirst("thread_".count)) : contextID
            return rawID.isEmpty ? nil : .thread(rawOrRemoteID: rawID, contextIDHint: contextID)
        default: return nil
        }
    }

    private static func makeValidMentionID(
        raw: String, existingIndexByID: [String: Int], records: [ComposerWireContextRecord],
        candidate: (String) -> ComposerWireContextRecord, used: inout Set<String>, index: Int
    ) -> String {
        var sanitized = String(raw.unicodeScalars.map { scalar -> Character in
            let v = scalar.value
            let ok = (v >= 48 && v <= 57) || (v >= 65 && v <= 90) || (v >= 97 && v <= 122) || v == 95 || v == 45
            return ok ? Character(scalar) : "_"
        })
        if sanitized.unicodeScalars.count > maxContextIDChars {
            sanitized = truncateScalars(sanitized, maxScalars: maxContextIDChars)
        }
        if sanitized.isEmpty { sanitized = "ctx_\(index + 1)" }
        if let existingIdx = existingIndexByID[sanitized], records[existingIdx] == candidate(sanitized) { return sanitized }
        var unique = sanitized, suffix = 2
        while used.contains(unique) {
            let tail = "_\(suffix)"; suffix += 1
            unique = truncateScalars(sanitized, maxScalars: maxContextIDChars - tail.count) + tail
        }
        used.insert(unique)
        return unique
    }

    private static func truncateScalars(_ value: String, maxScalars: Int) -> String {
        guard value.unicodeScalars.count > maxScalars else { return value }
        return String(String.UnicodeScalarView(value.unicodeScalars.prefix(maxScalars)))
    }

    private static func sanitizeField(_ raw: String?) -> String? {
        guard let raw else { return nil }
        let cleaned = String(String.UnicodeScalarView(raw.unicodeScalars.filter { !CharacterSet.controlCharacters.contains($0) }))
            .trimmingCharacters(in: .whitespacesAndNewlines)
        return cleaned.isEmpty ? nil : truncateScalars(cleaned, maxScalars: maxContextFieldChars)
    }

    private static func sanitizeLabel(_ raw: String?) -> String? {
        guard let raw else { return nil }
        let cleaned = String(String.UnicodeScalarView(raw.unicodeScalars.filter { !CharacterSet.controlCharacters.contains($0) }))
            .trimmingCharacters(in: .whitespacesAndNewlines)
        return cleaned.isEmpty ? nil : truncateScalars(cleaned, maxScalars: maxContextLabelChars)
    }

    private static func sanitizeProviderMarkerLabel(_ raw: String) -> String {
        raw.replacingOccurrences(of: #"[\r\n;\[\]]"#, with: " ", options: .regularExpression)
            .replacingOccurrences(of: #"\s+"#, with: " ", options: .regularExpression)
            .trimmingCharacters(in: .whitespacesAndNewlines)
            .replacingOccurrences(of: #"<(?=/?(?:goat_context|t3_context|context)\b)"#, with: "&lt;", options: [.regularExpression, .caseInsensitive])
    }

    private static func escapeReadableMarkdownLabel(_ label: String) -> String {
        label.replacingOccurrences(of: #"\s+"#, with: " ", options: .regularExpression)
            .trimmingCharacters(in: .whitespacesAndNewlines)
            .replacingOccurrences(of: "\\", with: "\\\\")
            .replacingOccurrences(of: "[", with: "&#91;")
            .replacingOccurrences(of: "]", with: "&#93;")
    }

    private static func percentEncodeURIComponent(_ value: String) -> String {
        let allowed = CharacterSet(charactersIn: "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_.~")
        return value.addingPercentEncoding(withAllowedCharacters: allowed) ?? value
    }
}

// MARK: - Visible Composer Context Chip Strip (`GoatContextChipGlyph`)

struct ComposerContextChipsStripView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let chips: [ComposerDraftContextChip]
    let onRemove: (ComposerDraftContextChip) -> Void

    var body: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 6) {
                ForEach(chips) { chip in
                    HStack(spacing: 5) {
                        GoatContextChipGlyph(kind: chip.iconKind, size: 13)
                        Text(chip.label)
                            .agentText(size: 12, weight: .medium, relativeTo: .caption)
                            .foregroundStyle(palette.foreground.color)
                            .lineLimit(1)
                            .truncationMode(.tail)
                            .frame(maxWidth: 160, alignment: .leading)
                        Button { onRemove(chip) } label: {
                            Image(systemName: "xmark")
                                .font(.system(size: 10, weight: .semibold))
                                .foregroundStyle(palette.iconMuted.color)
                                .frame(width: 22, height: 22)
                                .contentShape(Rectangle().inset(by: -4))
                        }
                        .buttonStyle(.plain)
                        .accessibilityLabel(GoatL10n.sourceText("Remove \(chip.label) context", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
                    }
                    .padding(.leading, 8).padding(.trailing, 3).frame(height: 26)
                    .background(palette.recessedTray.color, in: Capsule())
                    .overlay(Capsule().strokeBorder(palette.border.color.opacity(0.75), lineWidth: GoatTokens.Layout.hairlineWidth))
                }
            }
            .padding(.horizontal, ComposerCapsuleStyle.expandedEditorHorizontalPadding)
            .padding(.top, 8).padding(.bottom, 2)
        }
    }
}
