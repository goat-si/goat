import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// What a person's message reads like. The host stores a message that picked `@Browser` with a marker
/// (`[Capability: Browser; ref=capability_browser]`) and, after the text, a `<goat_context version="1">` block of instructions
/// for the agent. Port of `extractCapabilityContextForDisplay` (`apps/web/src/composer/composerCapabilityContext.ts:332-421`).
enum ThreadUserMessageText {
    /// The message as its bubble draws it: `@Browser` for a capability or an app, and no instruction block. Links to threads
    /// stay links, so that they open.
    static func display(_ text: String) -> String {
        openingThreads(in: replacingApps(in: ComposerMentionText.collapse(ComposerReviewComments.display(draft(SentSecretReferences.split(text).body)), include: isCapabilityOrApp).text) { "@" + $0 })
    }

    /// The message where nothing draws markdown (a queued row, Copy, Find): every reference as `@label`.
    static func plain(_ text: String) -> String {
        replacingApps(in: ComposerMentionText.collapse(ComposerReviewComments.plain(draft(text))).text) { "@" + $0 }
    }

    /// The message as a composer draft: capabilities, apps and threads as links again, so sending it asks for them again.
    static func draft(_ text: String) -> String {
        SentSecretReferences.plain(threadReferences(in: appReferences(in: extractCapabilities(text) ?? text)))
    }

    // MARK: - Threads

    /// The title in `[Thread: title](thread:id)`.
    static func title(ofSentThreadLabel label: String) -> String {
        var title = label.trimmingCharacters(in: .whitespaces)
        for noun in ["Thread: ", "Bot: "] where title.hasPrefix(noun) { title.removeFirst(noun.count); break }
        return title.replacingOccurrences(of: "&#91;", with: "[").replacingOccurrences(of: "&#93;", with: "]")
            .replacingOccurrences(of: #"\\"#, with: #"\"#)
    }

    /// `[Thread: Fix login](thread:thr_1)`, what a sent mention reads like (`ComposerContextWire.prepare`).
    private static let threadLinkRegex = try? NSRegularExpression(pattern: #"(?<!!)\[(?:Thread|Bot): ([^\[\]\n]{1,512})\]\(thread:([^\s):/]+)\)"#)

    /// The form a picked thread has. A title with brackets and a thread that names its machine stay as sent: the composer reads
    /// those too.
    private static func threadReferences(in text: String) -> String {
        guard text.contains("](thread:") else { return text }
        return replacing(threadLinkRegex, in: text) { source, match in
            let title = title(ofSentThreadLabel: source.substring(with: match.range(at: 1)))
            let target = source.substring(with: match.range(at: 2))
            guard !title.contains(where: "[]".contains) else { return nil }
            return "[\(title)](goat-thread://v1/\(target.removingPercentEncoding ?? target))"
        }
    }

    private static let sentThreadLinkRegex = try? NSRegularExpression(pattern: #"(?<!!)\[(?:Thread|Bot): ([^\[\]\n]{1,512})\]\(thread:(?:([^\s):/]+):)?([^\s):/]+)\)"#)

    /// Every mention that is still in its sent form, as a link the bubble opens. The label keeps its escapes, which markdown reads.
    private static func openingThreads(in text: String) -> String {
        guard text.contains("](thread:") else { return text }
        return replacing(sentThreadLinkRegex, in: text) { source, match in
            let node = match.range(at: 2).location == NSNotFound ? nil : source.substring(with: match.range(at: 2))
            let thread = source.substring(with: match.range(at: 3))
            return "[\(source.substring(with: match.range(at: 1)))](goat-thread://v1/\(node.map { "goat2-remote:\($0):" } ?? "")\(thread))"
        }
    }

    // MARK: - Apps

    /// `[@Safari](app:com.apple.Safari)`. A web message can name one window of an app after a second colon.
    private static let appLinkRegex = try? NSRegularExpression(pattern: #"(?<!!)\[@((?:\\.|[^\[\]\\\n])+)\]\(app:([^()\s]+)\)"#)
    /// What new tasks started before Build 24 stored: `[App: Safari; ref=app_com_apple_Safari]`.
    private static let appMarkerRegex = try? NSRegularExpression(pattern: #"\[App: ([^\[\];\n]+); ref=app[A-Za-z0-9_-]*\]"#)

    private static func appReferences(in text: String) -> String {
        guard text.contains("](app:") else { return text }
        return replacing(appLinkRegex, in: text) { source, match in
            let target = source.substring(with: match.range(at: 2))
            // The composer has no reference for a single window, so that link stays as it is.
            guard !target.contains(":"), let id = composerAppContextId(appId: target.removingPercentEncoding ?? target) else { return nil }
            // The form `ComposerMentionSource` inserts for an app.
            return "[\(unescaped(source.substring(with: match.range(at: 1))))](goat-context://v1/capability/\(id))"
        }
    }

    /// Puts what `name` makes of an app's name in place of every app link and marker outside code.
    static func replacingApps(in text: String, _ name: (String) -> String) -> String {
        var result = text
        for (hint, regex) in [("](app:", appLinkRegex), ("[App: ", appMarkerRegex)] where result.contains(hint) {
            result = replacing(regex, in: result) { source, match in name(unescaped(source.substring(with: match.range(at: 1)))) }
        }
        return result
    }

    private static func unescaped(_ label: String) -> String {
        label.replacingOccurrences(of: #"\\(.)"#, with: "$1", options: .regularExpression)
    }

    /// Nil from `make` keeps the match. Code stays as written.
    private static func replacing(
        _ regex: NSRegularExpression?, in text: String, _ make: (NSString, NSTextCheckingResult) -> String?
    ) -> String {
        guard let regex else { return text }
        let source = text as NSString, code = ComposerContextWire.codeRanges(in: text)
        var result = "", cursor = 0
        for match in regex.matches(in: text, range: NSRange(location: 0, length: source.length)) {
            let start = match.range.location, end = NSMaxRange(match.range)
            guard !code.contains(where: { $0.start < end && start < $0.end }), let made = make(source, match) else { continue }
            result += source.substring(with: NSRange(location: cursor, length: start - cursor)) + made
            cursor = end
        }
        return result + source.substring(from: cursor)
    }

    private static func isCapabilityOrApp(_ target: String) -> Bool {
        target.hasPrefix("goat-context://v1/capability/") || target.hasPrefix("goat-context://v1/app/")
    }

    private static let envelopeOpen = #"<goat_context version="1">"#
    private static let envelopeClose = "</goat_context>"
    private static let markerRegex = try? NSRegularExpression(
        pattern: #"\[Capability: [^\[\];\n]*; ref=(capability_browser|capability_computer-use|capability_phone)\]"#
    )
    private static let reviewCommentsRegex = try? NSRegularExpression(
        pattern: #"^(?:\s*<review_comment\b[^>]*>[\s\S]*?</review_comment>\s*)+$"#
    )
    private static let links = [
        "capability_browser": "[Browser](goat-context://v1/capability/capability_browser)",
        "capability_computer-use": "[Computer](goat-context://v1/capability/capability_computer-use)",
        "capability_phone": "[Phone](goat-context://v1/phone-capability/capability_phone)",
    ]

    /// Nil unless the text ends in an instruction block that belongs to a marker in it. Other entries of the block, code
    /// and XML the person wrote stay as they are.
    static func extractCapabilities(_ text: String) -> String? {
        guard text.contains(envelopeOpen), let markerRegex else { return nil }
        let source = text as NSString
        let open = source.range(of: envelopeOpen, options: [.backwards, .literal])
        guard open.location != NSNotFound, open.location == 0 || source.character(at: open.location - 1) == 0x0A else { return nil }
        let innerStart = NSMaxRange(open)
        let close = source.range(
            of: envelopeClose, options: .literal, range: NSRange(location: innerStart, length: source.length - innerStart)
        )
        guard close.location != NSNotFound else { return nil }
        let suffix = source.substring(from: NSMaxRange(close)).trimmingCharacters(in: .whitespacesAndNewlines)
        guard suffix.isEmpty || matchesWhole(reviewCommentsRegex, suffix),
              let entries = entries(in: source.substring(with: NSRange(location: innerStart, length: close.location - innerStart)))
        else { return nil }
        let offered = Set(entries.compactMap(\.capabilityID))

        var body = source.substring(to: open.location)
        for separator in ["\r\n\r\n", "\n\n", "\n"] where body.utf16.count >= separator.utf16.count {
            let units = body as NSString
            guard units.hasSuffix(separator) else { continue }
            body = units.substring(to: units.length - separator.utf16.count)
            break
        }

        let bodySource = body as NSString
        let code = ComposerContextWire.codeRanges(in: body)
        var used: Set<String> = [], result = "", cursor = 0
        for match in markerRegex.matches(in: body, range: NSRange(location: 0, length: bodySource.length)) {
            let range = match.range, end = NSMaxRange(match.range), id = bodySource.substring(with: match.range(at: 1))
            guard offered.contains(id), let link = links[id],
                  !code.contains(where: { $0.start < end && range.location < $0.end }) else { continue }
            used.insert(id)
            result += bodySource.substring(with: NSRange(location: cursor, length: range.location - cursor)) + link
            cursor = end
        }
        guard !used.isEmpty else { return nil }
        result += bodySource.substring(from: cursor)

        let rest = entries.filter { entry in entry.capabilityID.map { !used.contains($0) } ?? true }
        let block = rest.isEmpty ? "" : "\(envelopeOpen)\n\(rest.map(\.raw).joined(separator: "\n"))\n\(envelopeClose)"
        return [result, block, suffix].filter { !$0.isEmpty }.joined(separator: "\n\n")
    }

    private struct Entry { let raw: String; let capabilityID: String? }

    /// The `<context …>` entries of a block, or nil when it holds anything else.
    private static func entries(in inner: String) -> [Entry]? {
        let source = inner as NSString
        guard source.hasPrefix("\n") || source.hasPrefix("\r\n"), source.hasSuffix("\n") else { return nil }
        var entries: [Entry] = []
        var position = 0
        while position < source.length {
            if source.character(at: position) == 0x0A || source.character(at: position) == 0x0D { position += 1; continue }
            let rest = NSRange(location: position, length: source.length - position)
            guard source.range(of: "<context ", options: [.anchored, .literal], range: rest).location != NSNotFound else { return nil }
            let headerEnd = source.range(of: ">", options: .literal, range: rest)
            guard headerEnd.location != NSNotFound else { return nil }
            let header = source.substring(with: NSRange(location: position, length: NSMaxRange(headerEnd) - position))
            var end = NSMaxRange(headerEnd)
            var capabilityID: String?
            if !header.hasSuffix("/>") {
                let close = source.range(of: "</context>", options: .literal, range: NSRange(location: end, length: source.length - end))
                guard close.location != NSNotFound else { return nil }
                end = NSMaxRange(close)
                if header.contains(#" kind="capability""#) {
                    capabilityID = links.keys.first { header.contains(#" id="\#($0)""#) }
                }
            }
            entries.append(Entry(raw: source.substring(with: NSRange(location: position, length: end - position)), capabilityID: capabilityID))
            position = end
        }
        return entries.isEmpty ? nil : entries
    }

    private static func matchesWhole(_ regex: NSRegularExpression?, _ text: String) -> Bool {
        regex?.firstMatch(in: text, range: NSRange(location: 0, length: (text as NSString).length)) != nil
    }
}
