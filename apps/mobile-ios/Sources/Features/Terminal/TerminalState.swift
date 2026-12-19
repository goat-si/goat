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

/// Parses ANSI/VT100 escape sequences (CSI SGR/non-SGR, OSC, DCS/PM/APC, charset designations, and bare ESC)
/// into styled monospace spans so raw `\u{1B}` bytes never leak to the UI.
public enum TerminalAnsiParser {
    public static func parse(_ raw: String) -> [TerminalStyledSpan] {
        guard raw.contains("\u{1B}") else {
            return [TerminalStyledSpan(text: raw)]
        }
        var spans: [TerminalStyledSpan] = []
        var currentColor: TerminalAnsiColor = .standard
        var isBold = false
        var buffer = ""
        let scalars = Array(raw.unicodeScalars)
        var i = 0

        while i < scalars.count {
            if scalars[i].value == 0x1B {
                if !buffer.isEmpty {
                    spans.append(TerminalStyledSpan(text: buffer, color: currentColor, isBold: isBold))
                    buffer = ""
                }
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
                        if scalars[i].value == 0x6D { // 'm' SGR
                            applyCodes(params, color: &currentColor, isBold: &isBold)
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
                buffer.unicodeScalars.append(scalars[i])
                i += 1
            }
        }
        if !buffer.isEmpty {
            spans.append(TerminalStyledSpan(text: buffer, color: currentColor, isBold: isBold))
        }
        return spans.isEmpty ? [TerminalStyledSpan(text: "")] : spans
    }

    private static func applyCodes(_ rawParams: String, color: inout TerminalAnsiColor, isBold: inout Bool) {
        let codes = rawParams.isEmpty ? [0] : rawParams.split(separator: ";").compactMap { Int($0) }
        for code in codes {
            switch code {
            case 0:
                color = .standard
                isBold = false
            case 1:
                isBold = true
            case 2, 90:
                color = .muted
            case 31, 91:
                color = .red
            case 32, 92:
                color = .green
            case 33, 93:
                color = .yellow
            case 34, 94:
                color = .blue
            case 35, 95:
                color = .magenta
            case 36, 96:
                color = .cyan
            case 39:
                color = .standard
            default:
                break
            }
        }
    }
}
