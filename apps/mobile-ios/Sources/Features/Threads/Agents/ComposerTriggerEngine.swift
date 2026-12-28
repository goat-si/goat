import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

public enum ComposerTriggerKind: String, Sendable, Equatable { case path; case pullRequest = "pull-request"; case slashCommand = "slash-command"; case skill }
public struct ComposerTrigger: Sendable, Equatable { public var kind: ComposerTriggerKind; public var query: String; public var rangeStart: Int; public var rangeEnd: Int }
public enum ComposerMentionPrefix: String, Sendable, Equatable { case capability, skill, app, window, tab, file, thread, bot }
public struct ParsedComposerMentionQuery: Sendable, Equatable { public var prefix: ComposerMentionPrefix?; public var query: String; public var rawQuery: String }
public enum ComposerTriggerAction: Sendable, Equatable { case insert(String); case insertPrefix(String); case clearToken(command: String) }
public enum ComposerTriggerRowKind: String, Sendable, Equatable { case category, bot, skill, app, window, tab, thread, file, model, capability, slashCommand, pullRequest }
public struct ComposerTriggerCandidate: Identifiable, Sendable, Equatable {
    public var id: String
    public var kind: ComposerTriggerRowKind
    public var title: String
    public var subtitle: String?
    public var symbol: String
    public var aliases: [String]
    public var action: ComposerTriggerAction
    public var isInactive: Bool
    public var isInert: Bool
    public var trailingBadge: String?
    /// Whose face the row shows, for a bot.
    public var bot: CrossThreadBot?
    /// What the ranking knows of a skill.
    var skill: FfiSkillRankInput?
    /// What a pick of the row is kept under, when that is not its id.
    var pickID: String?
    /// The badge for a screen reader, which cannot make sense of "+2".
    var spokenBadge: String?

    public init(
        id: String,
        kind: ComposerTriggerRowKind,
        title: String,
        subtitle: String?,
        symbol: String,
        aliases: [String],
        action: ComposerTriggerAction,
        isInactive: Bool = false,
        isInert: Bool = false,
        trailingBadge: String? = nil
    ) {
        self.id = id
        self.kind = kind
        self.title = title
        self.subtitle = subtitle
        self.symbol = symbol
        self.aliases = aliases
        self.action = action
        self.isInactive = isInactive
        self.isInert = isInert
        self.trailingBadge = trailingBadge
    }
}

public struct ComposerTriggerRow: Identifiable, Sendable, Equatable {
    public var id: String
    public var section: String?
    public var title: String
    public var subtitle: String?
    public var symbol: String
    public var action: ComposerTriggerAction
    public var isInactive: Bool
    public var isInert: Bool
    public var trailingBadge: String?
    /// Whose face the row shows, for a bot.
    public var bot: CrossThreadBot?
    var pickID: String?
    var spokenBadge: String?

    public init(
        id: String,
        section: String?,
        title: String,
        subtitle: String?,
        symbol: String,
        action: ComposerTriggerAction,
        isInactive: Bool = false,
        isInert: Bool = false,
        trailingBadge: String? = nil
    ) {
        self.id = id
        self.section = section
        self.title = title
        self.subtitle = subtitle
        self.symbol = symbol
        self.action = action
        self.isInactive = isInactive
        self.isInert = isInert
        self.trailingBadge = trailingBadge
    }
}

let posix = Locale(identifier: "en_US_POSIX")

private let extensionlessFileNames: Set<String> = ["Makefile","makefile","GNUmakefile","Dockerfile","Containerfile","Justfile","justfile","Rakefile","Gemfile","Procfile","Brewfile","Caddyfile","Vagrantfile","Jenkinsfile","Podfile","Fastfile","BUILD","WORKSPACE","LICENSE","LICENCE","COPYING","NOTICE","AUTHORS","CONTRIBUTORS","CHANGELOG","README","CODEOWNERS"]
private let posixFileRoots = ["/Users/","/home/","/tmp/","/var/","/etc/","/opt/","/mnt/","/Volumes/","/private/","/root/","/usr/","/bin/","/sbin/","/lib/","/lib64/","/srv/","/dev/","/proc/","/sys/","/run/","/boot/","/media/","/workspace/","/workspaces/"]

func utf16Units(_ text: String) -> [UInt16] { Array(text.utf16) }
func utf16Slice(_ units: [UInt16], _ start: Int, _ end: Int) -> String {
    let lower = min(max(start, 0), units.count); let upper = min(max(end, lower), units.count)
    guard lower < upper else { return "" }
    return String(decoding: units[lower..<upper], as: UTF16.self)
}
func regex(_ pattern: String, _ options: NSRegularExpression.Options = []) -> NSRegularExpression? { try? NSRegularExpression(pattern: pattern, options: options) }
func regexTest(_ pattern: String, _ text: String, _ options: NSRegularExpression.Options = []) -> Bool {
    guard let expression = regex(pattern, options) else { return false }
    return expression.firstMatch(in: text, range: NSRange(text.startIndex..., in: text)) != nil
}
func regexFirst(_ pattern: String, _ text: String, group: Int = 1) -> String? {
    guard let expression = regex(pattern), let match = expression.firstMatch(in: text, range: NSRange(text.startIndex..., in: text)), match.numberOfRanges > group else { return nil }
    let found = match.range(at: group)
    guard found.location != NSNotFound, let swift = Range(found, in: text) else { return nil }
    return String(text[swift])
}
func regexReplace(_ pattern: String, _ text: String, _ template: String, _ options: NSRegularExpression.Options = []) -> String {
    guard let expression = regex(pattern, options) else { return text }
    return expression.stringByReplacingMatches(in: text, range: NSRange(text.startIndex..., in: text), withTemplate: template)
}
func trimStart(_ text: String) -> String {
    let scalars = Array(text.unicodeScalars); var index = 0
    while index < scalars.count, CharacterSet.whitespacesAndNewlines.contains(scalars[index]) { index += 1 }
    return String(String.UnicodeScalarView(scalars[index...]))
}
func trimEnd(_ text: String) -> String {
    var scalars = Array(text.unicodeScalars)
    while let last = scalars.last, CharacterSet.whitespacesAndNewlines.contains(last) { scalars.removeLast() }
    return String(String.UnicodeScalarView(scalars))
}

private func isLetter(_ scalar: Unicode.Scalar) -> Bool {
    switch scalar.properties.generalCategory { case .uppercaseLetter, .lowercaseLetter, .titlecaseLetter, .modifierLetter, .otherLetter: true; default: false }
}
private func isNumber(_ scalar: Unicode.Scalar) -> Bool {
    switch scalar.properties.generalCategory { case .decimalNumber, .letterNumber, .otherNumber: true; default: false }
}


private enum U {
    static let sp: UInt16 = 32, tab: UInt16 = 9, lf: UInt16 = 10, cr: UInt16 = 13
    static let tick: UInt16 = 96, tilde: UInt16 = 126, slash: UInt16 = 47, back: UInt16 = 92
    static let at: UInt16 = 64, hash: UInt16 = 35, paren: UInt16 = 40, gt: UInt16 = 62
    static func isWS(_ unit: UInt16) -> Bool { unit == sp || unit == tab || unit == lf || unit == cr }
}

private func boundaryBefore(_ units: [UInt16], _ index: Int) -> Bool {
    if index <= 0 { return true }
    let ch = units[index - 1]
    return U.isWS(ch) || ch == U.paren
}

public func isCursorInMarkdownCode(text: String, cursorUTF16: Int) -> Bool {
    let units = utf16Units(text)
    let cursor = min(max(cursorUTF16, 0), units.count)
    if cursor <= 0 { return false }
    var fenceChar: UInt16 = 0, fenceLength = 0, fenceQuoteDepth = 0, fenceListIndent = 0, inline = 0, i = 0
    func unit(_ index: Int) -> UInt16 { index >= 0 && index < units.count ? units[index] : 0 }
    func strip(_ lineStart: Int, _ lineEnd: Int, _ lists: Bool, _ listIndent: Int) -> (Int, Int, Int) {
        var p = lineStart, quoteDepth = 0, nextIndent = 0
        let maxLead = lists ? 3 : listIndent + 3
        while p < lineEnd {
            var s = p, spaces = 0
            let limit = p == lineStart ? maxLead : 3
            while s < lineEnd, unit(s) == U.sp, spaces < limit { s += 1; spaces += 1 }
            if s < lineEnd, unit(s) == U.gt {
                quoteDepth += 1; p = s + 1
                if p < lineEnd, unit(p) == U.sp || unit(p) == U.tab { p += 1 }
                continue
            }
            if lists, s < lineEnd, unit(s) == 45 || unit(s) == 42 || unit(s) == 43, s + 1 < lineEnd, unit(s + 1) == U.sp || unit(s + 1) == U.tab {
                p = s + 2; nextIndent = p - lineStart; continue
            }
            if lists, s < lineEnd, unit(s) >= 48, unit(s) <= 57 {
                var d = s
                while d < lineEnd, d - s < 9, unit(d) >= 48, unit(d) <= 57 { d += 1 }
                if d < lineEnd, unit(d) == 46 || unit(d) == 41, d + 1 < lineEnd, unit(d + 1) == U.sp || unit(d + 1) == U.tab {
                    p = d + 2; nextIndent = p - lineStart; continue
                }
            }
            return (s, quoteDepth, nextIndent)
        }
        return (p, quoteDepth, nextIndent)
    }
    while i < cursor {
        let atLine = i == 0 || unit(i - 1) == U.lf
        if atLine {
            var lineEnd = i
            while lineEnd < units.count, unit(lineEnd) != U.lf { lineEnd += 1 }
            if fenceChar == 0, inline > 0, i > 0 {
                var p = i
                while p < lineEnd, unit(p) == U.sp || unit(p) == U.tab || unit(p) == U.cr { p += 1 }
                if p == lineEnd, lineEnd < cursor { inline = 0; i = lineEnd + 1; continue }
            }
            if inline == 0 {
                var stripped = strip(i, lineEnd, fenceChar == 0, fenceListIndent)
                if fenceChar != 0, fenceQuoteDepth > 0, stripped.1 < fenceQuoteDepth {
                    fenceChar = 0; fenceLength = 0; fenceQuoteDepth = 0; fenceListIndent = 0
                    stripped = strip(i, lineEnd, true, 0)
                }
                let p = stripped.0
                let marker = unit(p)
                if fenceChar != 0 {
                    if marker == fenceChar {
                        var run = 0
                        while p + run < lineEnd, unit(p + run) == fenceChar { run += 1 }
                        if run >= fenceLength {
                            var tail = p + run
                            while tail < lineEnd, unit(tail) == U.sp || unit(tail) == U.tab || unit(tail) == U.cr { tail += 1 }
                            if tail == lineEnd {
                                if lineEnd >= cursor { return true }
                                fenceChar = 0; fenceLength = 0; fenceQuoteDepth = 0; fenceListIndent = 0
                                i = lineEnd + 1; continue
                            }
                        }
                    }
                    if lineEnd >= cursor { return true }
                    i = lineEnd + 1; continue
                } else if marker == U.tick || marker == U.tilde {
                    var run = 0
                    while p + run < lineEnd, unit(p + run) == marker { run += 1 }
                    if run >= 3 {
                        var infoHasTick = false
                        if marker == U.tick { var q = p + run; while q < lineEnd { if unit(q) == U.tick { infoHasTick = true; break }; q += 1 } }
                        if !infoHasTick {
                            fenceChar = marker; fenceLength = run; fenceQuoteDepth = stripped.1; fenceListIndent = stripped.2
                            if lineEnd >= cursor { return true }
                            i = lineEnd + 1; continue
                        }
                    }
                }
            }
        }
        let ch = unit(i)
        if inline == 0 {
            if ch == U.back, i + 1 < cursor { i += 2; continue }
            if ch == U.tick {
                var run = 0
                while i + run < cursor, unit(i + run) == U.tick { run += 1 }
                inline = run; i += run; continue
            }
        } else if ch == U.tick {
            var run = 0
            while i + run < cursor, unit(i + run) == U.tick { run += 1 }
            if run == inline { inline = 0 }
            i += run; continue
        }
        i += 1
    }
    return fenceChar != 0 || inline > 0
}

private func isCurrencyAmount(_ query: String) -> Bool { regexTest(#"^\.?[0-9][0-9,._]*(?:[kKmMbBtT]|[eE][0-9]+)?[.,;:!?)]*$"#, query) }
public func isCurrencyAmountQuery(_ query: String) -> Bool { isCurrencyAmount(query) }

private func detectPullRequest(_ token: String, _ cursor: Int) -> ComposerTrigger? {
    let scalars = Array(token.unicodeScalars)
    guard let first = scalars.first else { return nil }
    if first == "@" || first.properties.generalCategory == .currencySymbol { return nil }
    guard let hashAt = scalars.lastIndex(of: "#") else { return nil }
    if hashAt > 0, scalars[hashAt - 1].properties.generalCategory != .openPunctuation, hashAt != 0 { return nil }
    if hashAt != 0, scalars[hashAt - 1].properties.generalCategory != .openPunctuation { return nil }
    let body = Array(scalars[(hashAt + 1)...])
    if let head = body.first, !(isLetter(head) || isNumber(head)) { return nil }
    if body.dropFirst().contains(where: { !(isLetter($0) || isNumber($0) || $0 == "_" || $0 == "-") }) { return nil }
    let query = String(String.UnicodeScalarView(body))
    return ComposerTrigger(kind: .pullRequest, query: query, rangeStart: cursor - query.utf16.count - 1, rangeEnd: cursor)
}

private func isPathWord(_ units: [UInt16], _ wordStart: Int, _ cursor: Int) -> Bool {
    var wordEnd = cursor
    while wordEnd < units.count, !U.isWS(units[wordEnd]) { wordEnd += 1 }
    let slice = utf16Slice(units, wordStart + 1, wordEnd)
    return slice.contains("/") || slice.contains("\\")
}

private func detectBaseTrigger(_ units: [UInt16], _ cursor: Int) -> ComposerTrigger? {
    var tokenIdx = cursor - 1
    while tokenIdx >= 0, !U.isWS(units[tokenIdx]) { tokenIdx -= 1 }
    let tokenStart = tokenIdx + 1
    let token = utf16Slice(units, tokenStart, cursor)
    if token.hasPrefix("/") {
        if isPathWord(units, tokenStart, cursor) { return nil }
        return ComposerTrigger(kind: .slashCommand, query: String(token.dropFirst()), rangeStart: tokenStart, rangeEnd: cursor)
    }
    if let pull = detectPullRequest(token, cursor) { return pull }
    return nil
}

public func detectComposerTrigger(text: String, cursorUTF16: Int) -> ComposerTrigger? {
    let units = utf16Units(text)
    let cursor = min(max(cursorUTF16, 0), units.count)
    if cursor <= 0 || isCursorInMarkdownCode(text: text, cursorUTF16: cursor) { return nil }
    var scan = cursor - 1, spaces = 0, prevSpace = false
    while scan >= 0, cursor - scan <= 33 {
        let ch = units[scan]
        if ch == U.lf || ch == U.cr || ch == U.tab { break }
        if ch == U.sp {
            if prevSpace { break }
            spaces += 1
            if spaces > 2 { break }
            prevSpace = true; scan -= 1; continue
        }
        prevSpace = false
        if ch == U.at, boundaryBefore(units, scan) {
            let query = utf16Slice(units, scan + 1, cursor)
            if !query.contains("  ") { return ComposerTrigger(kind: .path, query: query, rangeStart: scan, rangeEnd: cursor) }
            break
        }
        scan -= 1
    }
    var tok = cursor - 1
    while tok >= 0 {
        let ch = units[tok]
        if U.isWS(ch) || ch == U.paren { break }
        tok -= 1
    }
    let tokenStart = tok + 1
    let token = utf16Slice(units, tokenStart, cursor)
    if let first = token.unicodeScalars.first, first.properties.generalCategory == .currencySymbol, boundaryBefore(units, tokenStart) {
        let query = String(token.unicodeScalars.dropFirst())
        if isCurrencyAmount(query) { return nil }
        if let head = query.unicodeScalars.first, !(isLetter(head) || head.value == 95) { return nil }
        return ComposerTrigger(kind: .skill, query: query, rangeStart: tokenStart, rangeEnd: cursor)
    }
    if let fallback = detectBaseTrigger(units, cursor), fallback.kind == .slashCommand || fallback.kind == .pullRequest { return fallback }
    return nil
}

public func replaceTriggerRange(text: String, start: Int, end: Int, insertion: String, appendSpace: Bool = true, swallowTrailingSpace: Bool? = nil) -> (text: String, cursorUTF16: Int) {
    let units = utf16Units(text)
    let safeStart = min(max(start, 0), units.count)
    let safeEnd = min(max(end, safeStart), units.count)
    let swallow = swallowTrailingSpace ?? appendSpace
    let swallowEnd = swallow && safeEnd < units.count && units[safeEnd] == U.sp ? safeEnd + 1 : safeEnd
    let replacement = appendSpace ? insertion + " " : insertion
    let next = utf16Slice(units, 0, safeStart) + replacement + utf16Slice(units, swallowEnd, units.count)
    return (next, safeStart + replacement.utf16.count)
}

public func applyComposerTriggerAction(_ action: ComposerTriggerAction, trigger: ComposerTrigger, text: String) -> (text: String, cursorUTF16: Int, command: String?) {
    switch action {
    case .insert(let value):
        let replaced = replaceTriggerRange(text: text, start: trigger.rangeStart, end: trigger.rangeEnd, insertion: value)
        return (replaced.text, replaced.cursorUTF16, nil)
    case .insertPrefix(let value):
        let replaced = replaceTriggerRange(text: text, start: trigger.rangeStart, end: trigger.rangeEnd, insertion: value, appendSpace: false, swallowTrailingSpace: false)
        return (replaced.text, replaced.cursorUTF16, nil)
    case .clearToken(let command):
        let replaced = replaceTriggerRange(text: text, start: trigger.rangeStart, end: trigger.rangeEnd, insertion: "", appendSpace: false, swallowTrailingSpace: true)
        return (replaced.text, replaced.cursorUTF16, command)
    }
}


private func encodeURILike(_ value: String) -> String {
    let allowed = CharacterSet(charactersIn: "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789;,/?:@&=+$-_.!~*'()#")
    var out = ""
    for scalar in value.unicodeScalars {
        if scalar.isASCII, allowed.contains(scalar) { out.unicodeScalars.append(scalar); continue }
        for byte in String(scalar).utf8 { out += String(format: "%%%02X", byte) }
    }
    return out.replacingOccurrences(of: "(", with: "%28").replacingOccurrences(of: ")", with: "%29").replacingOccurrences(of: "&", with: "%26").replacingOccurrences(of: "#", with: "%23").replacingOccurrences(of: "?", with: "%3F").replacingOccurrences(of: "\\", with: "%5C")
}
private func composerPercentDecode(_ value: String) -> String { value.removingPercentEncoding ?? value }
private func isWindowsDrive(_ value: String) -> Bool { regexTest(#"^[A-Za-z]:([/\\]|$)"#, value) }
private func isWindowsAbsolute(_ value: String) -> Bool { value.hasPrefix("\\\\") || isWindowsDrive(value) }
private func hasExternalScheme(_ path: String) -> Bool {
    if isWindowsAbsolute(path) { return false }
    guard let expression = regex(#"^([A-Za-z][A-Za-z0-9+.-]*):(.*)$"#), let match = expression.firstMatch(in: path, range: NSRange(path.startIndex..., in: path)), match.numberOfRanges > 2, let restRange = Range(match.range(at: 2), in: path) else { return false }
    let rest = String(path[restRange])
    if rest.hasPrefix("//") { return true }
    return !regexTest(#"^\d+(?::\d+|-\d+)?$"#, rest)
}
private func splitPosition(_ path: String) -> String {
    guard let expression = regex(#":(\d+)(?::(\d+)|-(\d+))?$"#), let match = expression.firstMatch(in: path, range: NSRange(path.startIndex..., in: path)), match.range(at: 1).location != NSNotFound, let whole = Range(match.range, in: path) else { return path }
    return String(path[..<whole.lowerBound])
}
private func looksLikePosix(_ path: String) -> Bool {
    guard path.hasPrefix("/") else { return false }
    if posixFileRoots.contains(where: { path.hasPrefix($0) }) || regexTest(#":\d+(?::\d+|-\d+)?$"#, path) { return true }
    let basename = path.split(separator: "/", omittingEmptySubsequences: false).last.map(String.init) ?? path
    return extensionlessFileNames.contains(basename) || regexTest(#"\.[A-Za-z0-9_-]+$"#, basename)
}
private func looksLikeFilePath(_ path: String, _ authored: String) -> Bool {
    if isWindowsAbsolute(path) || regexTest(#"^(?:~/|\.{1,2}/)"#, path) { return true }
    if path.hasPrefix("/") { return looksLikePosix(authored) }
    if extensionlessFileNames.contains(path) { return true }
    return regexTest(#"^(?:[\p{L}\p{M}\p{N}._$+@()\[\]-]+(?: +[\p{L}\p{M}\p{N}._$+@()\[\]-]+)*/)+(?:[\p{L}\p{M}\p{N}._$+@()\[\]-]+(?: +[\p{L}\p{M}\p{N}._$+@()\[\]-]+)*(?::\d+(?::\d+|-\d+)?)?)?$"#, authored) || regexTest(#"^[\p{L}\p{M}\p{N}._$+()\[\]-]+(?: +[\p{L}\p{M}\p{N}._$+()\[\]-]+)*\.[\p{L}\p{M}\p{N}_-]+(?::\d+(?::\d+|-\d+)?)?$"#, path)
}
private func parsesFileLink(_ href: String) -> Bool {
    let normalized = href.trimmingCharacters(in: .whitespacesAndNewlines)
    if normalized.isEmpty || normalized.hasPrefix("#") || normalized.hasPrefix("//") { return false }
    let hash = normalized.firstIndex(of: "#").map { normalized[..<$0] } ?? Substring(normalized)
    let pathPart = hash.firstIndex(of: "?").map { hash[..<$0] } ?? hash
    let path = composerPercentDecode(String(pathPart).trimmingCharacters(in: .whitespacesAndNewlines))
    if path.isEmpty || hasExternalScheme(path) { return false }
    let position = splitPosition(path)
    if regexTest(#"(?:^|[\\/])(?:\.{3,}|…)(?:[\\/]|$)"#, position) { return false }
    return looksLikeFilePath(position, path)
}
private func needsDotSlash(_ path: String) -> Bool {
    !path.isEmpty && !regexTest(#"^(?:[A-Za-z]:[\\/]|[\\/])"#, path) && (regexTest(#"^[A-Za-z][A-Za-z0-9+.-]*:"#, path) || !parsesFileLink(encodeURILike(path)))
}
private func escapeLabel(_ label: String) -> String {
    var out = ""
    for scalar in label.unicodeScalars {
        switch scalar {
        case "[": out += "&#91;"
        case "]": out += "&#93;"
        case "\\", "*", "_", "~", "&": out += "\\" + String(scalar)
        default: out.unicodeScalars.append(scalar)
        }
    }
    return out
}
public func serializeComposerFileLink(_ path: String) -> String {
    let slash = path.lastIndex(of: "/")
    let back = path.lastIndex(of: "\\")
    let cut = [slash, back].compactMap { $0 }.max()
    let base = cut.map { String(path[path.index(after: $0)...]) } ?? path
    let destination = encodeURILike(path)
    return "[" + escapeLabel(base) + "](" + (needsDotSlash(path) ? "./" + destination : destination) + ")"
}
