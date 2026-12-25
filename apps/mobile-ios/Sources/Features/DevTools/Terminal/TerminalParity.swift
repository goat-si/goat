import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Includes the mounted route before its session list arrives (terminalMenu.ts:67-80,
/// packages/goat2-client/src/shared/terminalLabels.ts:3-6,29-40).
public func nextOpenTerminalId(listed: [String], active: String?) -> String {
    var ids = listed
        .map { LiveTerminalSessionID.rawTerminalIDValue(from: $0) }
        .filter { !$0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
    if let active {
        let rawActive = LiveTerminalSessionID.rawTerminalIDValue(from: active)
        if !rawActive.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty, !ids.contains(rawActive) {
            ids.append(rawActive)
        }
    }
    let expression = try! NSRegularExpression(pattern: "^term(?:inal)?-([0-9]+)(?:-[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12})?$", options: .caseInsensitive)
    let used = Set(ids.compactMap { id -> String? in
        let range = NSRange(id.startIndex..., in: id)
        guard let match = expression.firstMatch(in: id, range: range),
              let number = Range(match.range(at: 1), in: id) else { return nil }
        return String(id[number])
    })
    var index = 1
    while used.contains(String(index)) { index += 1 }
    return "term-\(index)"
}

/// Clipboard writes strip unsafe control bytes and normalize line endings (terminalInput.ts:76-79).
public func terminalPlainPaste(_ text: String) -> String {
    let normalized = text.replacingOccurrences(of: "\r\n", with: "\r")
        .replacingOccurrences(of: "\n", with: "\r")
    return String(String.UnicodeScalarView(normalized.unicodeScalars.map { scalar in
        let code = scalar.value
        return (code <= 8 || code == 11 || code == 12 || (14...31).contains(code) || code == 127)
            ? UnicodeScalar(32)! : scalar
    }))
}

/// Compose sends a sanitized bracketed paste (terminalInput.ts:81-96).
public func terminalBracketedPaste(_ text: String, sendEnter: Bool) -> String {
    guard !text.isEmpty else { return "" }
    let stripped = text.replacingOccurrences(of: "\u{1b}[200~", with: "")
        .replacingOccurrences(of: "\u{1b}[201~", with: "")
    let clean = terminalPlainPaste(stripped)
    return "\u{1b}[200~\(clean)\u{1b}[201~" + (sendEnter ? "\r" : "")
}

/// The size earlier builds kept for the terminal alone. Settings holds the size now
/// (`SettingsPreferenceDocument.terminalFontSize`), so this is only read once to carry an old choice over.
public final class TerminalTextSize {
    private let defaults: UserDefaults
    private let key = "terminalFontSize"
    public init(defaults: UserDefaults = .standard) { self.defaults = defaults }
    /// Nil when the person never changed the size in the terminal.
    var stored: Double? { defaults.object(forKey: key) == nil ? nil : value }
    func removeStored() { defaults.removeObject(forKey: key) }
    public var value: Double {
        guard let number = defaults.object(forKey: key) as? NSNumber, number.doubleValue.isFinite else { return 10.5 }
        return min(14, max(6, number.doubleValue))
    }
    public func adjust(by step: Double) {
        defaults.set(min(14, max(6, value + step)), forKey: key)
    }
}

/// Confirmation names all affected terminals (terminalClose.ts:9-23).
public func terminalCloseCopy(labels: [String], locale: Locale = GoatL10n.activeLocale) -> (title: String, message: String) {
    if labels.count == 1 {
        return (TerminalL10n.format(.closeConfirmTitle, locale: locale, labels[0]), TerminalL10n.string(.closeConfirmMessage, locale: locale))
    }
    let names = labels.map { "\"\($0)\"" }.joined(separator: ", ")
    return (TerminalL10n.format(.closeManyTitle, locale: locale, Int64(labels.count)), TerminalL10n.format(.closeManyMessage, locale: locale, names))
}

/// What the bar writes on the keys of the shared core (`terminal_ergonomics.rs`), which gives their order and their bytes.
private let terminalKeyLabels = [
    "up": "↑", "down": "↓", "left": "←", "right": "→", "escape": "esc", "tab": "tab", "ctrl_c": "Ctrl+C",
    "ctrl": "ctrl", "alt": "alt", "cmd": "cmd", "paste": "paste", "clear": "clear", "compose": "compose", "browse": "browse",
    "tilde": "~", "pipe": "|", "slash": "/", "dash": "-", "home": "home", "end": "end", "page_up": "pgup", "page_down": "pgdn",
    "shift_tab": "⇧tab", "shift_left": "⇧←",
]

private let terminalKeyBytes: [String: String] = Dictionary(uniqueKeysWithValues: terminalKeyBar(isMac: false).compactMap { key in
    guard let label = terminalKeyLabels[key.id], let bytes = key.bytes else { return nil }
    return (label, bytes)
})

/// The keys the bar shows, from left to right. The same on Android.
public func terminalKeyBarKeys(isMac: Bool) -> [String] {
    terminalKeyBar(isMac: isMac).compactMap { terminalKeyLabels[$0.id] }
}

/// The bytes a key sends, as xterm does. A plain character sends itself.
public func terminalKeySequence(_ key: String) -> String { terminalKeyBytes[key] ?? key }

/// RN names the two symbol keys for VoiceOver (TerminalOverlayControls.tsx:77,82).
public func terminalKeyAccessibilityLabel(_ key: String, locale: Locale = GoatL10n.activeLocale) -> String {
    switch key {
    case "⇧tab": TerminalL10n.string(.keyShiftTab, locale: locale)
    case "⇧←": TerminalL10n.string(.keyShiftLeft, locale: locale)
    default: terminalKeyTitle(key, locale: locale)
    }
}

/// The word on a key. Only the keys that name an action are translated (TerminalOverlayControls.tsx:67-86).
public func terminalKeyTitle(_ key: String, locale: Locale = GoatL10n.activeLocale) -> String {
    switch key {
    case "paste": TerminalL10n.string(.keyPaste, locale: locale)
    case "clear": TerminalL10n.string(.keyClear, locale: locale)
    case "compose": TerminalL10n.string(.keyCompose, locale: locale)
    case "browse": TerminalL10n.string(.keyBrowse, locale: locale)
    default: key
    }
}

/// The web address a terminal link opens, or nil. Output is untrusted, so only http and https with a host pass
/// (web terminal-links.ts isTerminalUrl). Sentence punctuation and unbalanced closing brackets are dropped.
public func terminalOpenableURL(_ link: String) -> URL? {
    guard !link.unicodeScalars.contains(where: { $0.value < 32 || $0.value == 127 }) else { return nil }
    var text = Substring(link.trimmingCharacters(in: .whitespaces))
    while let last = text.last, ".,;!?".contains(last) { text.removeLast() }
    for (open, close) in [("(", ")"), ("[", "]"), ("{", "}")] as [(Character, Character)] {
        while text.last == close, text.count(where: { $0 == close }) > text.count(where: { $0 == open }) { text.removeLast() }
    }
    guard let url = URL(string: String(text)), let scheme = url.scheme?.lowercased(),
          scheme == "http" || scheme == "https", url.host()?.isEmpty == false else { return nil }
    return url
}

/// The host closes the terminal and runs its command again in the same folder (goat2-host-terminal open.rs restart).
public func terminalRestartCopy(label: String, locale: Locale = GoatL10n.activeLocale) -> (title: String, message: String) {
    (TerminalL10n.format(.restartConfirmTitle, locale: locale, label), TerminalL10n.string(.restartConfirmMessage, locale: locale))
}

/// Applies the selected modifier once to the next PTY write (terminalInput.ts:26-74).
public struct TerminalPendingModifier {
    public enum Modifier { case ctrl, meta }
    public private(set) var pending: Modifier?
    public init() {}
    public mutating func toggle(_ modifier: Modifier) { pending = pending == modifier ? nil : modifier }
    public mutating func consume(_ input: String) -> String {
        guard let modifier = pending else { return input }
        pending = nil
        let parameter = modifier == .ctrl ? "5" : "3"
        if input.count == 3, (input.hasPrefix("\u{1b}[") || input.hasPrefix("\u{1b}O")),
           let last = input.last, "ABCDHF".contains(last) {
            return "\u{1b}[1;\(parameter)\(last)"
        }
        if input == "\u{1b}[5~" || input == "\u{1b}[6~" {
            return "\u{1b}[\(input.dropFirst(2).first!);\(parameter)~"
        }
        if modifier == .meta { return "\u{1b}" + input }
        guard let first = input.unicodeScalars.first else { return input }
        let value = first.value
        if (65...90).contains(value) || (97...122).contains(value) {
            return String(UnicodeScalar((value | 32) - 96)!)
        }
        let controls: [UInt32: UInt32] = [64: 0, 91: 27, 92: 28, 93: 29, 94: 30, 95: 31, 63: 127]
        if let control = controls[value] { return String(UnicodeScalar(control)!) }
        return input
    }
}

/// A route with no ID chooses a running terminal or the default; scripts use their own path
/// (ThreadTerminalRouteScreen.tsx:123-140, terminalRouteHelpers.ts:32-45 and terminalMenu.ts:140-149).
public func terminalRouteID(target: GoatTerminalTarget, sessions: [TerminalSessionItem]?, canOperate: Bool) -> String? {
    switch target {
    case .existing(let id): return id
    case .projectScript: return nil
    case .new:
        let live = sessions?.filter { $0.status == .running || $0.status == .starting }
        let preferred = live?.first {
            $0.sessionID == "term-1" || LiveTerminalSessionID.rawTerminalIDValue(from: $0.sessionID) == "term-1"
        } ?? live?.first
        return preferred?.sessionID ?? (!canOperate ? sessions?.first?.sessionID : nil) ?? "term-1"
    }
}

/// RN terminalMenu.ts:44-65 names the status shown under each session.
public func terminalMenuStatus(_ status: TerminalStatus, locale: Locale = GoatL10n.activeLocale) -> String {
    let key: TerminalL10n.Key
    switch status {
    case .running: key = .statusReady
    case .starting: key = .statusStarting
    case .exited: key = .statusExited
    case .error: key = .statusError
    case .closed: key = .statusNotStarted
    case .reconnecting: key = .statusReconnecting
    }
    return TerminalL10n.string(key, locale: locale)
}

/// RN `previousLiveTerminalId` (terminalMenu.ts): after a terminal exits or closes, the nearest running or starting
/// terminal below it in natural id order, else the first live one above; nil when none is live.
public func previousLiveTerminalId(sessions: [TerminalSessionItem], exited: String) -> String? {
    let live = sessions
        .filter { $0.sessionID != exited && ($0.status == .running || $0.status == .starting) }
        .map(\.sessionID)
        .sorted { $0.localizedStandardCompare($1) == .orderedAscending }
    guard !live.isEmpty else { return nil }
    let below = live.filter { $0.localizedStandardCompare(exited) == .orderedAscending }
    return below.last ?? live.first
}

/// Extracts the folder basename from a POSIX or Windows path (RN `terminalMenu.ts` `basename`),
/// rejecting empty strings and `"."` placeholders.
public func terminalPathBasename(_ path: String?) -> String? {
    guard let trimmed = path?.trimmingCharacters(in: .whitespacesAndNewlines),
          !trimmed.isEmpty, trimmed != "." else {
        return nil
    }
    let normalized = trimmed.replacingOccurrences(of: "\\", with: "/")
    let parts = normalized.split(separator: "/").map(String.init)
    return parts.last ?? normalized
}

/// RN `ThreadTerminalRouteScreen.tsx:419` & `terminalMenu.ts`: shows the project title when available,
/// otherwise the workspace/worktree folder basename (e.g. `goat-mobile-demo`), never the full raw
/// filesystem path; appends the active branch or worktree folder when distinct so branch/worktree
/// shells are immediately identifiable in the header.
public func terminalHeaderSubtitle(
    projectTitle: String?,
    cwd: String?,
    branch: String? = nil,
    worktreePath: String? = nil
) -> String? {
    let cleanTitle = projectTitle?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
    let cleanBranch = branch?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
    let worktreeFolder = terminalPathBasename(worktreePath)
    let cwdFolder = terminalPathBasename(cwd)
    let primary = cleanTitle ?? worktreeFolder ?? cwdFolder
    if let primary {
        if let cleanBranch, cleanBranch != primary {
            return "\(primary) · \(cleanBranch)"
        }
        if cleanBranch == nil, let worktreeFolder, let cleanTitle, worktreeFolder != cleanTitle {
            return "\(cleanTitle) · \(worktreeFolder)"
        }
        return primary
    }
    return cleanBranch
}

private extension String {
    var nilIfEmpty: String? { isEmpty ? nil : self }
}
