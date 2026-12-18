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

/// Parses ANSI SGR escape sequences (`ESC [ ... m`) into styled monospace spans so raw escape bytes never leak to UI.
public enum TerminalAnsiParser {
    public static func parse(_ raw: String) -> [TerminalStyledSpan] {
        guard raw.contains("\u{1B}[") else {
            return [TerminalStyledSpan(text: raw)]
        }
        var spans: [TerminalStyledSpan] = []
        var currentColor: TerminalAnsiColor = .standard
        var isBold = false
        var buffer = ""
        let chars = Array(raw)
        var i = 0

        while i < chars.count {
            if chars[i] == "\u{1B}", i + 1 < chars.count, chars[i + 1] == "[" {
                if !buffer.isEmpty {
                    spans.append(TerminalStyledSpan(text: buffer, color: currentColor, isBold: isBold))
                    buffer = ""
                }
                i += 2
                var params = ""
                while i < chars.count, chars[i] != "m", !chars[i].isLetter {
                    params.append(chars[i])
                    i += 1
                }
                if i < chars.count, chars[i] == "m" {
                    applyCodes(params, color: &currentColor, isBold: &isBold)
                    i += 1
                } else if i < chars.count {
                    i += 1
                }
            } else {
                buffer.append(chars[i])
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
