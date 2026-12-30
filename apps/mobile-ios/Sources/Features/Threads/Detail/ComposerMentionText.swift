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

    /// Review comments are chips above the editor, so its text leaves them out.
    func shown(for draft: String) -> Shown {
        Self.collapse(ComposerReviewComments.split(draft).text, known: draft == written ? links : [:], inEditor: true)
    }

    /// The draft to store after an edit of the shown text. A mention that was changed is plain text from then on.
    mutating func draft(forShown shown: String, replacing current: String) -> String {
        let now = self.shown(for: current)
        // Focus writes the text back as it is, and the draft stays as it is.
        if shown == now.text, !shown.isEmpty {
            if current != written { links = [:] }
            links.merge(now.links) { _, newer in newer }
            written = current
            return current
        }
        let before = now.links, comments = ComposerReviewComments.split(current).comments
        if current != written || shown.isEmpty { links = [:] }
        links.merge(before) { _, newer in newer }
        let text = Self.expand(shown, links: links)
        links.merge(Self.collapse(text, known: links, inEditor: true).links) { _, newer in newer }
        // The editor can still hold a comment that was just pasted.
        let draft = ComposerReviewComments.join(text, comments.filter { !text.contains($0) })
        if draft.isEmpty { links = [:] }
        written = draft
        return draft
    }

    /// The caret in the shown text for the end of `head`, a start of the text just stored.
    func caret(afterHead head: String) -> Int {
        Self.collapse(Self.expand(head, links: links), known: links, inEditor: true).text.utf16.count
    }

    /// The person removed a reference: what is left in the draft is all that still stands for a link.
    mutating func keepOnly(linksIn draft: String) {
        links = shown(for: draft).links
        written = draft
    }

    /// What Delete takes away behind a reference: all of it, because a part of it stands for nothing.
    static func deletion(selection: NSRange, mentions: [NSRange]) -> NSRange? {
        guard selection.length == 0 else { return nil }
        return mentions.first { $0.length > 0 && NSMaxRange($0) == selection.location }
    }

    // MARK: - Links to mentions

    private static let linkRegex = try? NSRegularExpression(
        pattern: #"(?<!!)\[([^\[\]\n]{0,512})\]\((goat-context://v1/[^\s)]+|goat-thread://v1/[^\s)]+|thread:[^\s):/][^\s)]{0,511}|capability:(?:browser|computer-use|phone))\)"#
    )
    /// Links to files, pull requests and issues, and to one window of an app. Their targets decide which of them the editor names.
    private static let anyLinkRegex = try? NSRegularExpression(pattern: #"(?<!!)\[([^\[\]\n]{0,512})\]\(([^\s()]+)\)"#)
    /// The longest thread name the editor shows. Its chip and the sent message hold the whole title.
    static let maxThreadNameLength = 24

    /// Replaces reference links outside code with `@label`. `include` picks the links by their target. A link in `known`
    /// keeps the text it has there. `inEditor` cuts long thread titles and names files, pull requests and issues as well.
    static func collapse(
        _ text: String, known: [String: String] = [:], inEditor: Bool = false, include: (String) -> Bool = { _ in true }
    ) -> Shown {
        guard inEditor ? text.contains("](") : mayHoldReferences(text),
              let linkRegex = inEditor ? anyLinkRegex : linkRegex else { return (text, [:], []) }
        let source = text as NSString
        let code = ComposerContextWire.codeRanges(in: text)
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
            let link = source.substring(with: range)
            var sign = "@"
            if inEditor, !isReference(link) {
                guard let named = name(of: link, label: label, href: href) else { continue }
                (sign, label) = named
            }
            if href.hasPrefix("thread:") { label = ThreadUserMessageText.title(ofSentThreadLabel: label) }
            if label.hasPrefix("@") { label.removeFirst() }
            if label.isEmpty { label = defaultLabel(for: target) }
            if inEditor, isThread(target) { label = shortened(label) }
            var token = tokens[link] ?? sign + label, number = 2
            // Two threads can share a title. The second one shows a number, and its link keeps the title.
            while let taken = targets[token], taken != target {
                token = "\(sign)\(label) (\(number))"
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

    private static func mayHoldReferences(_ text: String) -> Bool {
        ["goat-context://", "goat-thread://", "capability:", "thread:", "app:"].contains { text.contains("](" + $0) }
    }

    private static func isReference(_ link: String) -> Bool {
        linkRegex?.firstMatch(in: link, range: NSRange(location: 0, length: link.utf16.count)) != nil
    }

    /// What stands for a picked file, pull request or issue. Nil for a link the person wrote, which stays as it is.
    private static func name(of link: String, label: String, href: String) -> (sign: String, label: String)? {
        if label.first == "#", let number = Int(label.dropFirst()), number > 0, let url = URL(string: href), ThreadForgeLink(url) != nil {
            return ("#", String(number))
        }
        // A window of an app, from a message the web sent. Its link names the window, so it stays the link.
        if href.hasPrefix("app:"), label.hasPrefix("@"), label.count > 1 { return ("@", String(label.dropFirst())) }
        guard href.hasPrefix("./") || !href.contains(":"), let path = href.removingPercentEncoding else { return nil }
        for picked in Set([path, path.hasPrefix("./") ? String(path.dropFirst(2)) : path]) where serializeComposerFileLink(picked) == link {
            let name = picked.split(whereSeparator: { "/\\".contains($0) }).last.map(String.init) ?? picked
            return name.contains(where: \.isNewline) ? nil : ("@", name)
        }
        return nil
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
        guard !links.isEmpty, text.contains(where: { "@#".contains($0) }) else { return text }
        let source = text as NSString
        let code = ComposerContextWire.codeRanges(in: text)
        // The longest first: "@Fix" must not take the start of "@Fix login".
        let tokens = links.keys.sorted { ($0.utf16.count, $0) > ($1.utf16.count, $1) }
        var out = ""
        var cursor = 0, index = 0
        while index < source.length {
            guard [0x40, 0x23].contains(source.character(at: index)),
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

    /// Where the references stand in the shown text.
    func mentionRanges(inShown text: String) -> [NSRange] {
        let shown = composerMentions.shown(for: storedDraft)
        return shown.text == text ? shown.mentions : []
    }

    /// Puts in text that may hold a picked reference as a link, and returns the caret for the shown text.
    @discardableResult
    func applyComposerText(_ text: String, cursorUTF16: Int) -> Int {
        composerText = text
        let source = text as NSString
        let head = source.substring(to: min(max(cursorUTF16, 0), source.length))
        return min(composerMentions.caret(afterHead: head), composerText.utf16.count)
    }

    /// Takes a reference out of the draft: its chip, its mention and what it would have sent.
    func removeComposerChip(_ chip: ComposerDraftContextChip) {
        let next = chip.removed(from: storedDraft)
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
