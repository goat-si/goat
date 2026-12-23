import Foundation

/// The text a composer shows for a stored draft. The stored draft keeps each picked reference as a markdown link
/// (`[Browser](goat-context://v1/capability/capability_browser)`); the editor shows it as `@Browser`, in plain text, so an
/// input method never meets an attachment. Turning one into the other and back gives the same text again, so typing
/// never makes the editor replace its text.
struct ComposerMentionText {
    typealias Shown = (text: String, links: [String: String], mentions: [NSRange])

    /// The links of this draft, by the text that stands for them.
    private var links: [String: String] = [:]
    /// The draft the links belong to. Any other draft (after a send, a restore) starts without them, so that typing
    /// `@Browser` by hand asks for nothing.
    private var written: String?

    func shown(for draft: String) -> Shown { Self.collapse(draft, known: draft == written ? links : [:], shortensThreads: true) }

    /// The draft to store after an edit of the shown text. A mention that was changed is plain text from then on.
    mutating func draft(forShown shown: String, replacing current: String) -> String {
        let before = self.shown(for: current).links
        if current != written || shown.isEmpty { links = [:] }
        links.merge(before) { _, newer in newer }
        let draft = Self.expand(shown, links: links)
        links.merge(Self.collapse(draft, known: links, shortensThreads: true).links) { _, newer in newer }
        if draft.isEmpty { links = [:] }
        written = draft
        return draft
    }

    /// The caret in the shown text for the end of `head`, a start of the text just stored.
    func caret(afterHead head: String) -> Int {
        Self.collapse(Self.expand(head, links: links), known: links, shortensThreads: true).text.utf16.count
    }

    /// The person removed a reference: what is left in the draft is all that still stands for a link.
    mutating func keepOnly(linksIn draft: String) {
        links = shown(for: draft).links
        written = draft
    }

    // MARK: - Links to mentions

    private static let linkRegex = try? NSRegularExpression(
        pattern: #"(?<!!)\[([^\[\]\n]{0,512})\]\((goat-context://v1/[^\s)]+|goat-thread://v1/[^\s)]+|\#(ComposerContextSerializer.sentThreadPattern)|capability:(?:browser|computer-use|phone))\)"#
    )
    /// The longest thread name the editor shows. Its chip and the sent message hold the whole title.
    static let maxThreadNameLength = 24

    /// Replaces reference links outside code with `@label`. `include` picks the links by their target. A link in `known`
    /// keeps the text it has there. `shortensThreads` cuts long thread titles, for the editor.
    static func collapse(
        _ text: String, known: [String: String] = [:], shortensThreads: Bool = false, include: (String) -> Bool = { _ in true }
    ) -> Shown {
        guard ComposerContextSerializer.mayHoldReferences(text), let linkRegex else { return (text, [:], []) }
        let source = text as NSString
        let code = ComposerContextSerializer.closedCodeRanges(in: text)
        var links: [String: String] = [:]
        var targets: [String: String] = [:]
        var tokens: [String: String] = [:]
        for (token, link) in known where text.contains(link) {
            targets[token] = target(ofLink: link)
            tokens[link] = token
        }
        var mentions: [NSRange] = []
        var out = ""
        var cursor = 0
        for match in linkRegex.matches(in: text, range: NSRange(location: 0, length: source.length)) {
            let range = match.range, end = NSMaxRange(match.range)
            let href = source.substring(with: match.range(at: 2)), target = target(of: href)
            guard include(target), !code.contains(where: { $0.start < end && range.location < $0.end }) else { continue }
            var label = source.substring(with: match.range(at: 1)).trimmingCharacters(in: .whitespaces)
            if href.hasPrefix("thread:") { label = ComposerContextSerializer.title(ofSentThreadLabel: label) }
            if label.hasPrefix("@") { label.removeFirst() }
            if label.isEmpty { label = defaultLabel(for: target) }
            if shortensThreads, isThread(target) { label = shortened(label) }
            let link = source.substring(with: range)
            var token = tokens[link] ?? "@" + label, number = 2
            // Two threads can share a title. The second one shows a number, and its link keeps the title.
            while let taken = targets[token], taken != target {
                token = "@\(label) (\(number))"
                number += 1
            }
            targets[token] = target
            links[token] = links[token] ?? link
            out += source.substring(with: NSRange(location: cursor, length: range.location - cursor))
            // A mention needs a gap on both sides to be read back.
            if let last = out.utf16.last, !canPrecedeMention(last) { out += " " }
            mentions.append(NSRange(location: out.utf16.count, length: token.utf16.count))
            out += token
            if !canFollowMention(source, at: end) { out += " " }
            cursor = end
        }
        return (out + source.substring(from: cursor), links, mentions)
    }

    private static func target(ofLink link: String) -> String {
        target(of: String(link[(link.range(of: "](")?.upperBound ?? link.startIndex)...].dropLast()))
    }

    private static func target(of href: String) -> String {
        switch href {
        case "capability:browser": "goat-context://v1/capability/capability_browser"
        case "capability:computer-use": "goat-context://v1/capability/capability_computer-use"
        case "capability:phone", "goat-context://v1/phone-capability/capability_phone": "goat-context://v1/capability/capability_phone"
        default: href
        }
    }

    private static func isThread(_ target: String) -> Bool {
        ["goat-thread://", "goat-context://v1/thread/", "thread:"].contains(where: target.hasPrefix)
    }

    /// Cuts at a word when one ends in the second half.
    private static func shortened(_ title: String) -> String {
        guard title.count > maxThreadNameLength else { return title }
        var head = title.prefix(maxThreadNameLength - 1)
        if let space = head.lastIndex(of: " "), head.distance(from: head.startIndex, to: space) >= maxThreadNameLength / 2 { head = head[..<space] }
        return head.trimmingCharacters(in: .whitespaces) + "…"
    }

    private static func defaultLabel(for target: String) -> String {
        switch target {
        case "goat-context://v1/capability/capability_browser": "Browser"
        case "goat-context://v1/capability/capability_computer-use": "Computer"
        case "goat-context://v1/capability/capability_phone": "Phone"
        default: isThread(target) ? "thread" : "context"
        }
    }

    // MARK: - Mentions to links

    private static func expand(_ text: String, links: [String: String]) -> String {
        guard !links.isEmpty, text.contains("@") else { return text }
        let source = text as NSString
        let code = ComposerContextSerializer.closedCodeRanges(in: text)
        // The longest first: "@Fix" must not take the start of "@Fix login".
        let tokens = links.keys.sorted { ($0.utf16.count, $0) > ($1.utf16.count, $1) }
        var out = ""
        var cursor = 0, index = 0
        while index < source.length {
            guard source.character(at: index) == 0x40,
                  index == 0 || canPrecedeMention(source.character(at: index - 1)),
                  !code.contains(where: { $0.start <= index && index < $0.end }),
                  let token = tokens.first(where: { token in
                      let end = index + token.utf16.count
                      return end <= source.length && canFollowMention(source, at: end)
                          && source.compare(token, options: .literal, range: NSRange(location: index, length: end - index)) == .orderedSame
                  }), let link = links[token] else { index += 1; continue }
            out += source.substring(with: NSRange(location: cursor, length: index - cursor)) + link
            index += token.utf16.count
            cursor = index
        }
        return out + source.substring(from: cursor)
    }

    private static func isWordUnit(_ unit: unichar) -> Bool {
        (0x30...0x39).contains(unit) || (0x41...0x5A).contains(unit) || (0x61...0x7A).contains(unit) || unit == 0x5F
    }

    /// No letter, digit, `_`, `!` (an image), `@`, `/` or `.` before it. A Korean syllable may touch it.
    private static func canPrecedeMention(_ unit: unichar) -> Bool {
        !isWordUnit(unit) && ![0x21, 0x40, 0x2F, 0x2E].contains(unit)
    }

    /// Korean particles follow a name without a space. A path or a longer name ("@Browser.md") is another word.
    private static func canFollowMention(_ source: NSString, at index: Int) -> Bool {
        guard index < source.length else { return true }
        let unit = source.character(at: index)
        if unit == 0x2E || unit == 0x3A { return index + 1 >= source.length || !isWordUnit(source.character(at: index + 1)) }
        return !isWordUnit(unit) && unit != 0x2D && unit != 0x2F
    }
}

/// A composer whose stored draft keeps references as links while its editor shows `@mentions`.
@MainActor
protocol ComposerMentionDrafting: AnyObject {
    var storedDraft: String { get set }
    var composerMentions: ComposerMentionText { get set }
}

extension ComposerMentionDrafting {
    /// What the editor shows and edits. Carets and trigger ranges are offsets in this text.
    var composerText: String {
        get { composerMentions.shown(for: storedDraft).text }
        set { storedDraft = composerMentions.draft(forShown: newValue, replacing: storedDraft) }
    }

    /// The shown text for finding what is being typed. Tabs cover the mentions, because a picked `@Browser` followed by words is
    /// no longer a search. Offsets are those of `composerText`.
    var composerTriggerText: String {
        let shown = composerMentions.shown(for: storedDraft)
        guard !shown.mentions.isEmpty else { return shown.text }
        let text = NSMutableString(string: shown.text)
        for range in shown.mentions { text.replaceCharacters(in: range, with: String(repeating: "\t", count: range.length)) }
        return text as String
    }

    /// Puts in text that may hold a picked reference as a link, and returns the caret for the shown text.
    func mentionRanges(inShown text: String) -> [NSRange] {
        let shown = composerMentions.shown(for: storedDraft)
        return shown.text == text ? shown.mentions : []
    }

    @discardableResult
    func applyComposerText(_ text: String, cursorUTF16: Int) -> Int {
        composerText = text
        let source = text as NSString
        let head = source.substring(to: min(max(cursorUTF16, 0), source.length))
        return min(composerMentions.caret(afterHead: head), composerText.utf16.count)
    }

    /// Takes a reference out of the draft: its chip, its mention and what it would have sent.
    func removeComposerChip(_ chip: ComposerDraftContextChip) {
        let next = ComposerContextSerializer.removingChip(chip, from: storedDraft)
        composerMentions.keepOnly(linksIn: next)
        storedDraft = next
    }
}

extension ThreadDetailViewModel: ComposerMentionDrafting {
    var storedDraft: String {
        get { draftText }
        set { draftText = newValue }
    }
}

extension NewTaskDraftViewModel: ComposerMentionDrafting {
    var storedDraft: String {
        get { text }
        set { text = newValue }
    }
}

/// The sheet that edits an earlier message.
extension ThreadBranchState: ComposerMentionDrafting {
    var storedDraft: String {
        get { rewindEditedText }
        set { rewindEditedText = newValue }
    }
}
