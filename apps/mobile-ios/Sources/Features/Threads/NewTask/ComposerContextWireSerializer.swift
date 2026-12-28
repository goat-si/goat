import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Origin machine reference for a remote mentioned thread (`crates/goat2-contracts/src/context.rs` & `machine.rs`).
public struct ComposerContextWireMachine: Sendable, Equatable, Hashable {
    public let nodeID: String
    public let name: String

    public init(nodeID: String, name: String) {
        self.nodeID = nodeID
        self.name = name
    }

    public var wireObject: [String: Any]? {
        let trimmedNode = nodeID.trimmingCharacters(in: .whitespacesAndNewlines)
        let scalars = Array(trimmedNode.unicodeScalars)
        // `crates/goat2-contracts/src/machine.rs:248-254`: `^[A-Za-z0-9][A-Za-z0-9._-]*$`, 1..=256 scalars.
        guard let first = scalars.first,
              scalars.count <= 256,
              Self.isASCIIAlphaNumeric(first),
              scalars.allSatisfy({
                  Self.isASCIIAlphaNumeric($0) || $0 == "_" || $0 == "-" || $0 == "."
              })
        else { return nil }
        let cleanedName = ComposerContextWireSerializer.sanitizeMachineName(name)
        return ["nodeId": trimmedNode, "name": cleanedName.isEmpty ? trimmedNode : cleanedName]
    }

    private static func isASCIIAlphaNumeric(_ scalar: Unicode.Scalar) -> Bool {
        ("a"..."z").contains(scalar) || ("A"..."Z").contains(scalar) || ("0"..."9").contains(scalar)
    }
}

/// Typed representation of a Rust `ComposerContextRecord` (`crates/goat2-contracts/src/context.rs`).
public enum ComposerContextWireRecord: Sendable, Equatable, Hashable {
    case app(mentionID: String, appBundleID: String, name: String?)
    case window(mentionID: String, appBundleID: String, windowID: String, appName: String?, title: String?)
    case thread(mentionID: String, threadID: String, title: String?, machine: ComposerContextWireMachine?, bot: CrossThreadBot? = nil)
    case bot(mentionID: String, botID: String, name: String?)

    public var mentionID: String {
        switch self {
        case .app(let id, _, _), .window(let id, _, _, _, _), .thread(let id, _, _, _, _), .bot(let id, _, _):
            return id
        }
    }

    public var wireDictionary: [String: Any] {
        switch self {
        case .app(let mentionID, let bundleID, let name):
            var dict: [String: Any] = [
                "kind": "app",
                "mentionId": mentionID,
                "appBundleId": bundleID,
            ]
            if let name, !name.isEmpty { dict["name"] = name }
            return dict
        case .window(let mentionID, let bundleID, let windowID, let appName, let title):
            return ComposerWireContextRecord.window(
                mentionID: mentionID, appBundleID: bundleID, windowID: windowID, appName: appName, title: title
            ).wireDictionary()
        case .thread(let mentionID, let threadID, let title, let machine, let bot):
            var dict: [String: Any] = [
                "kind": "thread",
                "mentionId": mentionID,
                "threadId": threadID,
            ]
            if let title, !title.isEmpty { dict["title"] = title }
            if let machineObj = machine?.wireObject { dict["machine"] = machineObj }
            if let bot {
                dict["botId"] = bot.botID
                dict["botName"] = ComposerContextWireSerializer.sanitizeLabel(bot.name)
            }
            return dict
        case .bot(let mentionID, let botID, let name):
            var dict: [String: Any] = [
                "kind": "bot",
                "mentionId": mentionID,
                "botId": botID,
            ]
            if let name, !name.isEmpty { dict["name"] = name }
            return dict
        }
    }
}

/// Prepared wire payload returned by `ComposerContextWireSerializer.prepareForSend`.
public struct ComposerContextWirePrepared: Sendable, Equatable {
    public let text: String
    public let typedRecords: [ComposerContextWireRecord]

    public var contextRecords: [[String: Any]] {
        typedRecords.map(\.wireDictionary)
    }

    public init(text: String, typedRecords: [ComposerContextWireRecord]) {
        self.text = text
        self.typedRecords = typedRecords
    }
}

/// Canonical wire serializer for `start_thread` and `goatBotSend` (`send_input`) matching
/// `crates/goat2-contracts/src/context.rs` and `apps/web/src/composer/composerCapabilityContext.ts`.
public enum ComposerContextWireSerializer {
    public static let maxRecords = 32
    public static let maxMentionIDScalars = 128
    public static let maxLabelScalars = 200
    public static let maxFieldScalars = 2048
    public static let maxMachineNameUTF16 = 256

    private static let envelopeOpen = "<goat_context version=\"1\">"
    private static let envelopeClose = "</goat_context>"

    private enum CapabilitySlug: String, Hashable {
        case computerUse = "capability_computer-use"
        case browser = "capability_browser"
        case phone = "capability_phone"

        var marker: String {
            switch self {
            case .computerUse: "[Capability: Computer; ref=capability_computer-use]"
            case .browser: "[Capability: Browser; ref=capability_browser]"
            case .phone: "[Capability: Phone; ref=capability_phone]"
            }
        }

        var contextEntry: String {
            switch self {
            case .computerUse:
                return """
                <context kind="capability" id="capability_computer-use">
                capability: computer-use
                Use GOAT's Computer Use tools to see and use apps on this computer for this turn.
                </context>
                """
            case .browser:
                return """
                <context kind="capability" id="capability_browser">
                capability: browser
                Use GOAT's built-in Browser Use tools to view and interact with web pages for this turn.
                </context>
                """
            case .phone:
                return """
                <context kind="capability" id="capability_phone">
                capability: phone
                Use GOAT's Phone Use tools (device.list/device.open and screen.phone() in goat_screen_run) to see and operate a connected phone, iOS Simulator, or Android emulator for this turn.
                </context>
                """
            }
        }
    }

    /// Resolves a mentioned thread's logical origin machine relative to `targetEnvironmentID`.
    /// Returns `nil` when the thread already lives on `targetEnvironmentID` (even if relayed through a paired host).
    public static func resolveRemoteMachine(
        remoteMachineNodeID: String?,
        remoteMachineName: String?,
        transportEnvironmentID: String,
        transportLabel: String?,
        targetEnvironmentID: String
    ) -> ComposerContextWireMachine? {
        let trimmedRemote = remoteMachineNodeID?.trimmingCharacters(in: .whitespacesAndNewlines)
        let originNodeID = (trimmedRemote?.isEmpty == false ? trimmedRemote : nil) ?? transportEnvironmentID
        guard originNodeID != targetEnvironmentID else { return nil }
        let label: String
        if let trimmedRemote, !trimmedRemote.isEmpty {
            let trimmedRemoteName = remoteMachineName?.trimmingCharacters(in: .whitespacesAndNewlines)
            label = (trimmedRemoteName?.isEmpty == false ? trimmedRemoteName : nil) ?? originNodeID
        } else {
            let trimmedTransport = transportLabel?.trimmingCharacters(in: .whitespacesAndNewlines)
            label = (trimmedTransport?.isEmpty == false ? trimmedTransport : nil) ?? originNodeID
        }
        return ComposerContextWireMachine(nodeID: originNodeID, name: label)
    }

    /// Strips `goat-context://`, `goat-thread://`, and `capability:` links to plain labels for thread title seeding
    /// so raw `goat-context://v1/app/com.apple.Safari` links never leak into `start_thread.title`.
    public static func plainTextForTitleSeed(_ text: String) -> String {
        let text = ThreadUserMessageText.replacingApps(in: ThreadUserMessageText.draft(text)) { $0 }
        guard let regex = tokenRegex else { return text }
        let ns = text as NSString
        let matches = regex.matches(in: text, range: NSRange(location: 0, length: ns.length))
        guard !matches.isEmpty else { return text }
        var output = ""
        var cursor = 0
        for match in matches {
            let full = match.range
            if full.location > cursor {
                output += ns.substring(with: NSRange(location: cursor, length: full.location - cursor))
            }
            let label = ns.substring(with: match.range(at: 1))
            output += sanitizeLabel(label)
            cursor = full.location + full.length
        }
        if cursor < ns.length {
            output += ns.substring(from: cursor)
        }
        return output
    }

    /// Extracts canonical `ComposerContextRecord` wire objects (`bot`, `thread`, `app`) and expands
    /// capability mentions (`@Computer`, `@Browser`, `@Phone`) into the `<goat_context version="1">`
    /// envelope outside fenced and inline code. Guarantees zero leaked `goat-context://` URIs in `text`.
    public static func prepareForSend(
        text: String,
        remoteMachineForThread: (String) -> ComposerContextWireMachine? = { _ in nil },
        botTarget: GoatBotComposerTarget? = nil
    ) -> ComposerContextWirePrepared {
        var records: [ComposerContextWireRecord] = []
        var usedMentionIDs: Set<String> = []
        var mentionIDByTargetKey: [String: String] = [:]
        var seenCapabilities: [CapabilitySlug] = []

        func allocateMentionID(targetKey: String, prefix: String, seed: String) -> (mentionID: String, isNew: Bool)? {
            if let existing = mentionIDByTargetKey[targetKey] {
                return (existing, false)
            }
            guard records.count < maxRecords else { return nil }
            let base = makeMentionID(prefix: prefix, seed: seed)
            var candidate = base
            var suffix = 2
            while usedMentionIDs.contains(candidate) {
                let tag = "_\(suffix)"
                let maxBase = max(1, maxMentionIDScalars - tag.unicodeScalars.count)
                let trimmedBase = String(base.unicodeScalars.prefix(maxBase))
                candidate = trimmedBase + tag
                suffix += 1
            }
            usedMentionIDs.insert(candidate)
            mentionIDByTargetKey[targetKey] = candidate
            return (candidate, true)
        }

        if let botTarget {
            let record = botRecipientContextRecord(botId: botTarget.botID, name: botTarget.name)
            if let validBotID = sanitizeRequiredField(record.primaryId) {
                usedMentionIDs.insert(record.mentionId)
                mentionIDByTargetKey["bot:\(validBotID)"] = record.mentionId
                records.append(.bot(mentionID: record.mentionId, botID: validBotID, name: sanitizeOptionalLabel(record.label)))
            }
        }

        let rewritten = transformOutsideCode(text) { segment in
            rewriteSegment(
                segment,
                remoteMachineForThread: remoteMachineForThread,
                registerApp: { bundleID, cleanName in
                    guard let allocated = allocateMentionID(targetKey: "app:\(bundleID)", prefix: "app", seed: bundleID) else {
                        return nil
                    }
                    if allocated.isNew {
                        records.append(.app(mentionID: allocated.mentionID, appBundleID: bundleID, name: cleanName))
                    }
                    return allocated.mentionID
                },
                registerWindow: { window in
                    guard let bundleID = sanitizeRequiredField(window.appBundleID), let windowID = sanitizeRequiredField(window.windowID),
                          let allocated = allocateMentionID(targetKey: "window:\(window.seed)", prefix: "window", seed: window.seed),
                          allocated.isNew else { return }
                    records.append(.window(
                        mentionID: allocated.mentionID, appBundleID: bundleID, windowID: windowID,
                        appName: sanitizeOptionalLabel(window.appName), title: sanitizeOptionalLabel(window.title)
                    ))
                },
                registerThread: { threadID, cleanTitle, machine in
                    guard let allocated = allocateMentionID(targetKey: "thread:\(threadID)", prefix: "thread", seed: threadID) else {
                        return
                    }
                    if allocated.isNew {
                        records.append(.thread(
                            mentionID: allocated.mentionID,
                            threadID: threadID,
                            title: cleanTitle,
                            machine: machine,
                            bot: ComposerThreadMentionRegistry.shared.lookup(rawThreadID: threadID)?.bot
                        ))
                    }
                },
                onCapability: { slug in
                    if !seenCapabilities.contains(slug) {
                        seenCapabilities.append(slug)
                    }
                }
            )
        }

        var finalText = rewritten
        if !seenCapabilities.isEmpty {
            let entries = seenCapabilities.map(\.contextEntry).joined(separator: "\n")
            let envelope = "\(envelopeOpen)\n\(entries)\n\(envelopeClose)"
            finalText = finalText.isEmpty ? envelope : "\(finalText)\n\n\(envelope)"
        }

        return ComposerContextWirePrepared(text: finalText, typedRecords: records)
    }

    // MARK: - Segment rewriting

    private static let tokenRegex: NSRegularExpression? = try? NSRegularExpression(
        pattern: #"(?<!!)\[([^\[\]\n]*)\]\((goat-thread://v1/[^)\s]+|goat-context://v1/[^)\s]+|\#(ComposerWindowLink.targetPattern)|capability:(?:browser|computer-use|phone))\)"#
    )

    private static func rewriteSegment(
        _ segment: String,
        remoteMachineForThread: (String) -> ComposerContextWireMachine?,
        registerApp: (_ bundleID: String, _ name: String?) -> String?,
        registerWindow: (ComposerWindowLink.Target) -> Void,
        registerThread: (_ threadID: String, _ title: String?, _ machine: ComposerContextWireMachine?) -> Void,
        onCapability: (CapabilitySlug) -> Void
    ) -> String {
        guard let regex = tokenRegex else { return segment }
        let ns = segment as NSString
        let matches = regex.matches(in: segment, range: NSRange(location: 0, length: ns.length))
        guard !matches.isEmpty else { return segment }

        var output = ""
        var cursor = 0
        for match in matches {
            let fullRange = match.range
            if fullRange.location > cursor {
                output += ns.substring(with: NSRange(location: cursor, length: fullRange.location - cursor))
            }
            let rawLabel = ns.substring(with: match.range(at: 1))
            let rawHref = ns.substring(with: match.range(at: 2))
            let original = ns.substring(with: fullRange)

            if let cap = parseCapability(href: rawHref) {
                onCapability(cap)
                output += cap.marker
            } else if let decodedBundle = appBundleID(inHref: rawHref) {
                let cleanName = sanitizeOptionalLabel(rawLabel)
                if let validBundle = sanitizeRequiredField(decodedBundle),
                   registerApp(validBundle, cleanName) != nil {
                    output += appLink(name: cleanName ?? validBundle, bundleID: validBundle)
                } else {
                    output += cleanName ?? sanitizeLabel(rawLabel)
                }
            } else if rawHref.hasPrefix("goat-context://") {
                // Never leak unrecognized `goat-context://` URIs into wire `text`.
                output += sanitizeLabel(rawLabel)
            } else if rawHref.hasPrefix("goat-thread://v1/") {
                let rawIDPart = String(rawHref.dropFirst("goat-thread://v1/".count))
                let decodedID = rawIDPart.removingPercentEncoding ?? rawIDPart
                let rawThreadID = HostScopedThreadID.rawThreadID(from: decodedID)
                if let validThreadID = sanitizeRequiredField(rawThreadID) {
                    let cleanTitle = sanitizeOptionalLabel(rawLabel)
                    let machine = remoteMachineForThread(validThreadID)
                    registerThread(validThreadID, cleanTitle, machine)
                }
                output += original
            } else {
                if let window = ComposerWindowLink.parse(href: rawHref, label: rawLabel) { registerWindow(window) }
                output += original
            }
            cursor = fullRange.location + fullRange.length
        }
        if cursor < ns.length {
            output += ns.substring(from: cursor)
        }
        return output
    }

    /// New Task names an app by its bundle ID. The thread composer, which edits a queued new task, uses a context ID.
    private static func appBundleID(inHref href: String) -> String? {
        if href.hasPrefix("goat-context://v1/app/") {
            let bundleID = String(href.dropFirst("goat-context://v1/app/".count))
            return bundleID.removingPercentEncoding ?? bundleID
        }
        guard href.hasPrefix("goat-context://v1/capability/") else { return nil }
        return ComposerContextSerializer.appID(fromContextID: String(href.dropFirst("goat-context://v1/capability/".count)))
    }

    /// An app as every other composer writes it (`composerMarkdown.ts:363`), so that each client draws it as a mention.
    private static func appLink(name: String, bundleID: String) -> String {
        let label = name.hasPrefix("@") ? String(name.dropFirst()) : name
        return "[@\(label.replacingOccurrences(of: "\\", with: "\\\\"))](\(appLinkTarget(bundleID)))"
    }

    static func appLinkTarget(_ bundleID: String) -> String {
        let allowed = CharacterSet(charactersIn: "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_.~")
        return "app:" + (bundleID.addingPercentEncoding(withAllowedCharacters: allowed) ?? bundleID)
    }

    private static func parseCapability(href: String) -> CapabilitySlug? {
        switch href {
        case "capability:computer-use", "goat-context://v1/capability/capability_computer-use":
            return .computerUse
        case "capability:browser", "goat-context://v1/capability/capability_browser":
            return .browser
        case "capability:phone",
             "goat-context://v1/capability/capability_phone",
             "goat-context://v1/phone-capability/capability_phone":
            return .phone
        default:
            return nil
        }
    }

    // MARK: - Code-aware scanning (matches apps/web/src/composer/composerCapabilityContext.ts)

    private struct LineSpan {
        let start: String.Index
        let end: String.Index
        let content: Substring
    }

    private static func splitLineSpans(_ text: String) -> [LineSpan] {
        var spans: [LineSpan] = []
        var lineStart = text.startIndex
        var idx = text.startIndex
        while idx < text.endIndex {
            if text[idx] == "\n" {
                let contentEnd = (idx > lineStart && text[text.index(before: idx)] == "\r")
                    ? text.index(before: idx)
                    : idx
                let nextStart = text.index(after: idx)
                spans.append(LineSpan(start: lineStart, end: nextStart, content: text[lineStart..<contentEnd]))
                lineStart = nextStart
                idx = nextStart
            } else {
                idx = text.index(after: idx)
            }
        }
        if lineStart < text.endIndex {
            let contentEnd = (text.endIndex > lineStart && text[text.index(before: text.endIndex)] == "\r")
                ? text.index(before: text.endIndex)
                : text.endIndex
            spans.append(LineSpan(start: lineStart, end: text.endIndex, content: text[lineStart..<contentEnd]))
        }
        return spans
    }

    private static func parseFenceOpener(_ line: Substring) -> (char: Character, length: Int)? {
        let trimmed = line.drop(while: { $0 == " " || $0 == "\t" || $0 == ">" })
        guard let first = trimmed.first, first == "`" || first == "~" else { return nil }
        let fence = trimmed.prefix(while: { $0 == first })
        guard fence.count >= 3 else { return nil }
        let info = trimmed.dropFirst(fence.count)
        if first == "`", info.contains("`") { return nil }
        return (first, fence.count)
    }

    private static func isFenceCloser(_ line: Substring, char: Character, minLength: Int) -> Bool {
        let trimmed = line.drop(while: { $0 == " " || $0 == "\t" || $0 == ">" })
        let run = trimmed.prefix(while: { $0 == char })
        guard run.count >= minLength else { return false }
        let rest = trimmed.dropFirst(run.count)
        return rest.allSatisfy { $0 == " " || $0 == "\t" }
    }

    private static func findClosedFencedRanges(in text: String) -> [Range<String.Index>] {
        guard text.contains("```") || text.contains("~~~") else { return [] }
        let lines = splitLineSpans(text)
        var ranges: [Range<String.Index>] = []
        var i = 0
        while i < lines.count {
            if let opener = parseFenceOpener(lines[i].content) {
                var closeIdx: Int?
                for j in (i + 1)..<lines.count {
                    if isFenceCloser(lines[j].content, char: opener.char, minLength: opener.length) {
                        closeIdx = j
                        break
                    }
                }
                if let closeIdx {
                    ranges.append(lines[i].start..<lines[closeIdx].end)
                    i = closeIdx + 1
                    continue
                }
            }
            i += 1
        }
        return ranges
    }

    private static func transformOutsideInlineCode(_ chunk: String, _ transform: (String) -> String) -> String {
        guard chunk.contains("`") else { return transform(chunk) }
        var output = ""
        var segStart = chunk.startIndex
        var pos = chunk.startIndex

        while pos < chunk.endIndex {
            guard chunk[pos] == "`" else {
                pos = chunk.index(after: pos)
                continue
            }
            var tickEnd = pos
            while tickEnd < chunk.endIndex, chunk[tickEnd] == "`" {
                tickEnd = chunk.index(after: tickEnd)
            }
            let tickLen = chunk.distance(from: pos, to: tickEnd)
            var search = tickEnd
            var closeStart: String.Index?
            while search < chunk.endIndex {
                if chunk[search] == "\n" {
                    let next = chunk.index(after: search)
                    if next < chunk.endIndex, chunk[next] == "\n" { break }
                    if next < chunk.endIndex, chunk[next] == "\r" {
                        let next2 = chunk.index(after: next)
                        if next2 < chunk.endIndex, chunk[next2] == "\n" { break }
                    }
                }
                if chunk[search] == "`" {
                    var runEnd = search
                    while runEnd < chunk.endIndex, chunk[runEnd] == "`" {
                        runEnd = chunk.index(after: runEnd)
                    }
                    if chunk.distance(from: search, to: runEnd) == tickLen {
                        closeStart = search
                        break
                    }
                    search = runEnd
                    continue
                }
                search = chunk.index(after: search)
            }
            if let closeStart {
                if pos > segStart {
                    output += transform(String(chunk[segStart..<pos]))
                }
                let closeEnd = chunk.index(closeStart, offsetBy: tickLen)
                output += String(chunk[pos..<closeEnd])
                pos = closeEnd
                segStart = closeEnd
            } else {
                pos = tickEnd
            }
        }
        if segStart < chunk.endIndex {
            output += transform(String(chunk[segStart..<chunk.endIndex]))
        }
        return output
    }

    private static func transformOutsideCode(_ text: String, _ transform: (String) -> String) -> String {
        let fences = findClosedFencedRanges(in: text)
        if fences.isEmpty {
            return transformOutsideInlineCode(text, transform)
        }
        var output = ""
        var cursor = text.startIndex
        for fence in fences {
            if fence.lowerBound > cursor {
                output += transformOutsideInlineCode(String(text[cursor..<fence.lowerBound]), transform)
            }
            output += String(text[fence])
            cursor = fence.upperBound
        }
        if cursor < text.endIndex {
            output += transformOutsideInlineCode(String(text[cursor..<text.endIndex]), transform)
        }
        return output
    }

    // MARK: - Field validation & sanitization (matches crates/goat2-contracts/src/context.rs & machine.rs)

    public static func makeMentionID(prefix: String, seed: String) -> String {
        var sanitized = ""
        sanitized.reserveCapacity(min(seed.unicodeScalars.count, 96))
        var scalarCount = 0
        for scalar in seed.unicodeScalars {
            if ("a"..."z").contains(scalar) || ("A"..."Z").contains(scalar)
                || ("0"..."9").contains(scalar) || scalar == "_" || scalar == "-" {
                sanitized.unicodeScalars.append(scalar)
            } else {
                sanitized.append("_")
            }
            scalarCount += 1
            if scalarCount >= 96 { break }
        }
        let body = sanitized.isEmpty ? "ref" : sanitized
        let combined = "\(prefix)_\(body)"
        return String(combined.unicodeScalars.prefix(maxMentionIDScalars))
    }

    public static func sanitizeLabel(_ raw: String, maxScalars: Int = maxLabelScalars) -> String {
        let filtered = raw.unicodeScalars.filter { !CharacterSet.controlCharacters.contains($0) }
        return String(filtered.prefix(maxScalars))
    }

    public static func sanitizeMachineName(_ raw: String) -> String {
        let filtered = raw.unicodeScalars.filter { scalar in
            !CharacterSet.controlCharacters.contains(scalar)
                && scalar.value != 0x2028
                && scalar.value != 0x2029
        }
        var out = String.UnicodeScalarView()
        var utf16Count = 0
        for scalar in filtered {
            let width = scalar.utf16.count
            if utf16Count + width > maxMachineNameUTF16 { break }
            out.append(scalar)
            utf16Count += width
        }
        return String(out).trimmingCharacters(in: .whitespacesAndNewlines)
    }

    private static func sanitizeOptionalLabel(_ raw: String?) -> String? {
        guard let raw else { return nil }
        let clean = sanitizeLabel(raw, maxScalars: maxLabelScalars).trimmingCharacters(in: .whitespacesAndNewlines)
        return clean.isEmpty ? nil : clean
    }

    private static func sanitizeRequiredField(_ raw: String) -> String? {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }
        let filtered = trimmed.unicodeScalars.filter { !CharacterSet.controlCharacters.contains($0) }
        let clean = String(filtered).trimmingCharacters(in: .whitespacesAndNewlines)
        guard !clean.isEmpty, clean.unicodeScalars.count <= maxFieldScalars else { return nil }
        return clean
    }
}
