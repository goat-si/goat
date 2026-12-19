import Foundation

public enum TerminalLoadState: Sendable, Equatable {
    case idle
    case loading
    case loaded(TerminalSnapshot)
    case failed(String)
}

public enum TerminalQuickKey: String, CaseIterable, Identifiable, Sendable, Equatable {
    case ctrlC = "Ctrl+C"
    case tab = "Tab"
    case escape = "Esc"
    case arrowUp = "↑"
    case arrowDown = "↓"
    case arrowLeft = "←"
    case arrowRight = "→"

    public var id: String { rawValue }

    public var sequence: String {
        switch self {
        case .ctrlC: return "\u{03}"
        case .tab: return "\t"
        case .escape: return "\u{1B}"
        case .arrowUp: return "\u{1B}[A"
        case .arrowDown: return "\u{1B}[B"
        case .arrowLeft: return "\u{1B}[D"
        case .arrowRight: return "\u{1B}[C"
        }
    }

    public var accessibilityLabel: String {
        switch self {
        case .ctrlC: return "Control C"
        case .tab: return "Tab"
        case .escape: return "Escape"
        case .arrowUp: return "Arrow up"
        case .arrowDown: return "Arrow down"
        case .arrowLeft: return "Arrow left"
        case .arrowRight: return "Arrow right"
        }
    }
}

/// Converts a single ASCII character into its corresponding PTY control byte when the sticky Ctrl modifier is armed.
public enum TerminalCtrlModifier {
    public static func controlSequence(for input: String) -> String? {
        guard input.unicodeScalars.count == 1, let scalar = input.unicodeScalars.first else {
            return nil
        }
        let value = scalar.value
        if value == 0x20 { // Ctrl+Space -> NUL
            return "\u{00}"
        }
        if value == 0x3F { // Ctrl+? -> DEL
            return "\u{7F}"
        }
        if value == 0x2D || value == 0x2F { // Ctrl+- / Ctrl+/ -> US (0x1F)
            return "\u{1F}"
        }
        let normalized: UInt32
        if (0x61...0x7A).contains(value) { // a...z -> A...Z
            normalized = value - 0x20
        } else if (0x40...0x5F).contains(value) { // @, A...Z, [, \, ], ^, _
            normalized = value
        } else {
            return nil
        }
        guard let controlScalar = UnicodeScalar(normalized & 0x1F) else {
            return nil
        }
        return String(controlScalar)
    }
}

/// Tracks whether the terminal viewport should auto-scroll to follow incoming output without hijacking manual scroll-up.
public struct TerminalAutoScrollState: Sendable, Equatable {
    public private(set) var isFollowingBottom: Bool

    public init(isFollowingBottom: Bool = true) {
        self.isFollowingBottom = isFollowingBottom
    }

    public mutating func userScrolledAway() {
        isFollowingBottom = false
    }

    public mutating func reachedBottom() {
        isFollowingBottom = true
    }

    /// Returns `true` if the viewport should scroll to the newest output line.
    public mutating func didReceiveNewOutput() -> Bool {
        isFollowingBottom
    }

    /// Submitting user input re-engages bottom follow so the prompt response is visible immediately.
    public mutating func didSendUserInput() -> Bool {
        isFollowingBottom = true
        return true
    }
}

public enum TerminalAnsiColor: String, Sendable, Equatable, Hashable {
    case standard
    case muted
    case red
    case green
    case yellow
    case blue
    case magenta
    case cyan
}

public struct TerminalStyledSpan: Sendable, Equatable, Hashable {
    public let text: String
    public let color: TerminalAnsiColor
    public let isBold: Bool

    public init(text: String, color: TerminalAnsiColor = .standard, isBold: Bool = false) {
        self.text = text
        self.color = color
        self.isBold = isBold
    }
}

/// Bounded memoization cache for parsed ANSI terminal lines so SwiftUI re-renders do not re-parse scrollback.
public final class TerminalAnsiParseCache: @unchecked Sendable {
    private struct CacheKey: Hashable {
        let id: String
        let text: String
    }

    private let lock = NSLock()
    private let maxEntries: Int
    private var storage: [CacheKey: [TerminalStyledSpan]] = [:]
    private var insertionOrder: [CacheKey] = []
    private var _parseCount: Int = 0

    public init(maxEntries: Int = 2_000) {
        self.maxEntries = max(16, maxEntries)
    }

    public var parseCount: Int {
        lock.withLock { _parseCount }
    }

    public func spans(for line: TerminalOutputLine) -> [TerminalStyledSpan] {
        let key = CacheKey(id: line.id, text: line.text)
        if let cached = lock.withLock({ storage[key] }) {
            return cached
        }
        let parsed = TerminalAnsiParser.parse(line.text)
        lock.withLock {
            if storage[key] == nil {
                _parseCount += 1
                storage[key] = parsed
                insertionOrder.append(key)
                if insertionOrder.count > maxEntries {
                    let dropCount = insertionOrder.count - maxEntries
                    for oldKey in insertionOrder.prefix(dropCount) {
                        storage.removeValue(forKey: oldKey)
                    }
                    insertionOrder.removeFirst(dropCount)
                }
            }
        }
        return parsed
    }

    public func clear() {
        lock.withLock {
            storage.removeAll(keepingCapacity: false)
            insertionOrder.removeAll(keepingCapacity: false)
        }
    }
}

/// Parses ANSI/VT100 escape sequences (CSI SGR including 256-color & truecolor, non-SGR CSI, OSC, DCS/PM/APC,
/// charset designations, bare ESC, and `\r` progress-bar overwrites) into styled monospace spans so raw `\u{1B}`
/// bytes never leak to the UI.
public enum TerminalAnsiParser {
    public static func plainText(for raw: String) -> String {
        parse(raw).map(\.text).joined()
    }

    public static func parse(_ raw: String) -> [TerminalStyledSpan] {
        guard raw.contains("\u{1B}") || raw.contains("\r") else {
            return [TerminalStyledSpan(text: raw)]
        }

        var spans: [TerminalStyledSpan] = []
        var explicitColor: TerminalAnsiColor = .standard
        var isBold = false
        var isDim = false
        var buffer = ""
        var pendingCR = false
        let scalars = Array(raw.unicodeScalars)
        var i = 0

        func effectiveColor() -> TerminalAnsiColor {
            (isDim && explicitColor == .standard) ? .muted : explicitColor
        }

        func flushBuffer() {
            guard !buffer.isEmpty else { return }
            let color = effectiveColor()
            if let last = spans.last, last.color == color, last.isBold == isBold {
                spans[spans.count - 1] = TerminalStyledSpan(
                    text: last.text + buffer,
                    color: color,
                    isBold: isBold
                )
            } else {
                spans.append(TerminalStyledSpan(text: buffer, color: color, isBold: isBold))
            }
            buffer = ""
        }

        func clearCurrentLine() {
            buffer = ""
            if let lastNewlineIdx = spans.lastIndex(where: { $0.text.contains("\n") }) {
                let target = spans[lastNewlineIdx]
                if let nlIndex = target.text.lastIndex(of: "\n") {
                    let kept = String(target.text[...nlIndex])
                    spans = Array(spans.prefix(lastNewlineIdx))
                    spans.append(TerminalStyledSpan(text: kept, color: target.color, isBold: target.isBold))
                }
            } else {
                spans.removeAll(keepingCapacity: true)
            }
        }

        while i < scalars.count {
            let value = scalars[i].value
            if value == 0x0D { // '\r' carriage return
                flushBuffer()
                pendingCR = true
                i += 1
            } else if value == 0x0A { // '\n' line feed
                pendingCR = false
                buffer.unicodeScalars.append(scalars[i])
                i += 1
            } else if value == 0x1B {
                flushBuffer()
                i += 1
                guard i < scalars.count else { break }
                let next = scalars[i].value
                if next == 0x5B { // CSI: ESC [
                    i += 1
                    var params = ""
                    while i < scalars.count, (0x30...0x3F).contains(scalars[i].value) {
                        params.unicodeScalars.append(scalars[i])
                        i += 1
                    }
                    while i < scalars.count, (0x20...0x2F).contains(scalars[i].value) {
                        i += 1
                    }
                    if i < scalars.count, (0x40...0x7E).contains(scalars[i].value) {
                        let finalByte = scalars[i].value
                        if finalByte == 0x6D { // 'm' SGR
                            applyCodes(params, color: &explicitColor, isBold: &isBold, isDim: &isDim)
                        } else if finalByte == 0x4B { // 'K' Erase in Line
                            if params == "2" || (pendingCR && (params.isEmpty || params == "0")) {
                                clearCurrentLine()
                                pendingCR = false
                            }
                        }
                        i += 1
                    }
                } else if next == 0x5D { // OSC: ESC ] ... BEL or ESC \
                    i += 1
                    while i < scalars.count {
                        if scalars[i].value == 0x07 {
                            i += 1
                            break
                        }
                        if scalars[i].value == 0x1B, i + 1 < scalars.count, scalars[i + 1].value == 0x5C {
                            i += 2
                            break
                        }
                        i += 1
                    }
                } else if next == 0x50 || next == 0x5E || next == 0x5F { // DCS / PM / APC ... ESC \
                    i += 1
                    while i < scalars.count {
                        if scalars[i].value == 0x1B, i + 1 < scalars.count, scalars[i + 1].value == 0x5C {
                            i += 2
                            break
                        }
                        i += 1
                    }
                } else if next == 0x28 || next == 0x29 || next == 0x2A || next == 0x2B { // Charset: ESC ( B etc.
                    i += 2
                } else if (0x30...0x7E).contains(next) { // 2-byte escape (e.g. ESC 7, ESC =, ESC >)
                    i += 1
                }
            } else {
                if pendingCR {
                    clearCurrentLine()
                    pendingCR = false
                }
                buffer.unicodeScalars.append(scalars[i])
                i += 1
            }
        }
        flushBuffer()
        return spans.isEmpty ? [TerminalStyledSpan(text: "")] : spans
    }

    private static func applyCodes(
        _ rawParams: String,
        color: inout TerminalAnsiColor,
        isBold: inout Bool,
        isDim: inout Bool
    ) {
        if rawParams.isEmpty {
            color = .standard
            isBold = false
            isDim = false
            return
        }

        let tokens = rawParams.split(separator: ";", omittingEmptySubsequences: false)
        var idx = 0

        while idx < tokens.count {
            let token = tokens[idx]
            if token.contains(":") {
                applyColonSubparameter(token, color: &color, isDim: &isDim)
                idx += 1
                continue
            }

            let code = token.isEmpty ? 0 : (Int(token) ?? -1)
            switch code {
            case 0:
                color = .standard
                isBold = false
                isDim = false
                idx += 1
            case 1:
                isBold = true
                idx += 1
            case 2:
                isDim = true
                idx += 1
            case 22:
                isBold = false
                isDim = false
                idx += 1
            case 30, 90:
                color = .muted
                isDim = false
                idx += 1
            case 31, 91:
                color = .red
                isDim = false
                idx += 1
            case 32, 92:
                color = .green
                isDim = false
                idx += 1
            case 33, 93:
                color = .yellow
                isDim = false
                idx += 1
            case 34, 94:
                color = .blue
                isDim = false
                idx += 1
            case 35, 95:
                color = .magenta
                isDim = false
                idx += 1
            case 36, 96:
                color = .cyan
                isDim = false
                idx += 1
            case 37, 97, 39:
                color = .standard
                isDim = false
                idx += 1
            case 38:
                // Extended foreground: 38;5;N (256-color) or 38;2;R;G;B (truecolor)
                if idx + 1 < tokens.count, let mode = Int(tokens[idx + 1]) {
                    if mode == 5 {
                        if idx + 2 < tokens.count, let paletteIndex = Int(tokens[idx + 2]) {
                            color = map256Color(paletteIndex)
                            isDim = false
                        }
                        idx += min(3, tokens.count - idx)
                    } else if mode == 2 {
                        if idx + 4 < tokens.count,
                           let r = Int(tokens[idx + 2]),
                           let g = Int(tokens[idx + 3]),
                           let b = Int(tokens[idx + 4]) {
                            color = mapRGBToAnsiColor(r: r, g: g, b: b)
                            isDim = false
                        }
                        idx += min(5, tokens.count - idx)
                    } else {
                        idx += 1
                    }
                } else {
                    idx += 1
                }
            case 48:
                // Extended background: consume 48;5;N or 48;2;R;G;B without misinterpreting arguments as SGR codes
                if idx + 1 < tokens.count, let mode = Int(tokens[idx + 1]) {
                    if mode == 5 {
                        idx += min(3, tokens.count - idx)
                    } else if mode == 2 {
                        idx += min(5, tokens.count - idx)
                    } else {
                        idx += 1
                    }
                } else {
                    idx += 1
                }
            default:
                idx += 1
            }
        }
    }

    private static func applyColonSubparameter(
        _ token: Substring,
        color: inout TerminalAnsiColor,
        isDim: inout Bool
    ) {
        let parts = token.split(separator: ":", omittingEmptySubsequences: false)
        guard let head = parts.first.flatMap({ Int($0) }) else { return }
        guard head == 38, parts.count >= 3, let mode = Int(parts[1]) else {
            // 48:... extended background is intentionally consumed cleanly without affecting foreground
            return
        }
        if mode == 5, let paletteIndex = Int(parts[2]) {
            color = map256Color(paletteIndex)
            isDim = false
        } else if mode == 2 {
            // Supports both ITU 38:2:cs:R:G:B and compact 38:2:R:G:B
            let offset = parts.count >= 6 ? 3 : 2
            if parts.count >= offset + 3,
               let r = Int(parts[offset]),
               let g = Int(parts[offset + 1]),
               let b = Int(parts[offset + 2]) {
                color = mapRGBToAnsiColor(r: r, g: g, b: b)
                isDim = false
            }
        }
    }

    private static func map256Color(_ index: Int) -> TerminalAnsiColor {
        let clamped = max(0, min(255, index))
        switch clamped {
        case 0, 8: return .muted
        case 1, 9: return .red
        case 2, 10: return .green
        case 3, 11: return .yellow
        case 4, 12: return .blue
        case 5, 13: return .magenta
        case 6, 14: return .cyan
        case 7, 15: return .standard
        case 16...231:
            let cube = clamped - 16
            let levels = [0, 95, 135, 175, 215, 255]
            let r = levels[(cube / 36) % 6]
            let g = levels[(cube / 6) % 6]
            let b = levels[cube % 6]
            return mapRGBToAnsiColor(r: r, g: g, b: b)
        default: // 232...255 grayscale ramp
            return clamped >= 244 ? .standard : .muted
        }
    }

    private static func mapRGBToAnsiColor(r: Int, g: Int, b: Int) -> TerminalAnsiColor {
        let cr = Double(max(0, min(255, r))) / 255.0
        let cg = Double(max(0, min(255, g))) / 255.0
        let cb = Double(max(0, min(255, b))) / 255.0
        let maxC = max(cr, cg, cb)
        let minC = min(cr, cg, cb)
        let delta = maxC - minC

        // Achromatic / very low saturation -> standard or muted based on luminance
        let saturation = maxC > 0 ? (delta / maxC) : 0
        if delta < 0.08 || saturation < 0.18 {
            let luminance = 0.2126 * cr + 0.7152 * cg + 0.0722 * cb
            return luminance >= 0.55 ? .standard : .muted
        }

        var hue: Double
        if maxC == cr {
            hue = 60.0 * (((cg - cb) / delta).truncatingRemainder(dividingBy: 6.0))
        } else if maxC == cg {
            hue = 60.0 * (((cb - cr) / delta) + 2.0)
        } else {
            hue = 60.0 * (((cr - cg) / delta) + 4.0)
        }
        if hue < 0 { hue += 360.0 }

        switch hue {
        case 0..<30, 330...360: return .red
        case 30..<85: return .yellow
        case 85..<160: return .green
        case 160..<210: return .cyan
        case 210..<265: return .blue
        default: return .magenta
        }
    }
}
