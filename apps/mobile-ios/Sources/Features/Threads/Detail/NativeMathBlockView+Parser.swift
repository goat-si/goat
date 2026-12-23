import Foundation

/// Bounds for formulas from untrusted text (Android MathModels.kt MathLimits). Past them the block shows its source.
enum NativeMathLimits {
    static let maxTexLength = 4_096
    static let maxNestingDepth = 16
    static let maxNodes = 512
    static let maxMatrixRows = 12
    static let maxMatrixColumns = 12
    static let maxMatrixCells = 64
}

enum NativeMathTextStyle: Hashable, Sendable {
    case italic, upright, boldUpright, boldItalic, sans, mono
    /// "\mathcal" and "\mathfrak". Their letters become Unicode mathematical letters, which are drawn upright.
    case calligraphic, fraktur

    /// Digits, operators and named functions stay upright; only weight and family carry over from a font command.
    static func upright(under style: NativeMathTextStyle?) -> NativeMathTextStyle {
        switch style {
        case .boldUpright, .boldItalic: .boldUpright
        case .sans: .sans
        case .mono: .mono
        case .italic, .upright, .calligraphic, .fraktur, nil: .upright
        }
    }
}

enum NativeMathDelimiter: Sendable {
    case none, leftParen, rightParen, leftBracket, rightBracket, leftBrace, rightBrace, pipe, doublePipe
    case leftFloor, rightFloor, leftCeil, rightCeil, leftAngle, rightAngle
}

enum NativeMathAccent: Sendable {
    case overline, bar, hat, vec, tilde, dot, ddot

    /// Nil for the overline, which is drawn as a rule as wide as its body.
    var glyph: String? {
        switch self {
        case .overline: nil
        case .bar: "\u{00AF}"
        case .hat: "\u{02C6}"
        case .vec: "\u{2192}"
        case .tilde: "\u{02DC}"
        case .dot: "\u{02D9}"
        case .ddot: "\u{00A8}"
        }
    }
}

struct NativeMathMatrixKind: Equatable, Sendable {
    var left: NativeMathDelimiter = .none
    var right: NativeMathDelimiter = .none
    var alignsColumnsLeft = false

    static let aligned = NativeMathMatrixKind(alignsColumnsLeft: true)
}

indirect enum NativeMathNode: Equatable, Sendable {
    enum Role: Sendable {
        case ordinary
        /// Binary operators and relations, spaced on both sides.
        case spaced
        /// Sums, products and limits, which take their scripts above and below.
        case big
        /// Integrals, drawn tall with their limits at the side.
        case integral
        /// "sin" and other names, which keep a thin space before what they act on.
        case function
        /// "lim" and other names that take their scripts above and below.
        case limitFunction
    }

    enum ScriptPlacement: Sendable {
        case beside
        /// Over and under in a display formula, beside in a line of text.
        case limits
        /// Over and under everywhere, as in "\overset" and under a brace.
        case stacked
    }

    case row([NativeMathNode])
    case run(String, NativeMathTextStyle, Role)
    case space(em: CGFloat)
    case fraction(numerator: NativeMathNode, denominator: NativeMathNode)
    case root(body: NativeMathNode, index: NativeMathNode?)
    case script(base: NativeMathNode, sub: NativeMathNode?, sup: NativeMathNode?, placement: ScriptPlacement)
    case delimited(left: NativeMathDelimiter, right: NativeMathDelimiter, body: NativeMathNode)
    case accent(NativeMathAccent, body: NativeMathNode)
    case matrix(NativeMathMatrixKind, rows: [[NativeMathNode]])
    case binomial(top: NativeMathNode, bottom: NativeMathNode)
    case boxed(NativeMathNode)
    case brace(body: NativeMathNode, isOver: Bool)
}

struct NativeMathUnsupported: Error, Equatable {
    let reason: String
    init(_ reason: String) { self.reason = reason }
}

/// Parses the LaTeX subset Android renders (MathParser.kt). It throws on anything else, and the block then shows the
/// formula as written instead of a wrong one.
struct NativeMathParser {
    private let source: [Character]
    private var position = 0
    private var depth = 0
    private var nodeCount = 0

    private init(_ source: [Character]) { self.source = source }

    static func parse(_ tex: String) throws -> NativeMathNode {
        guard tex.utf16.count <= NativeMathLimits.maxTexLength else { throw NativeMathUnsupported("Formula is too long") }
        let trimmed = tex.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { throw NativeMathUnsupported("Empty formula") }
        var parser = NativeMathParser(Array(trimmed))
        return try parser.parseDocument()
    }

    // MARK: Sequences

    private mutating func parseDocument() throws -> NativeMathNode {
        var lines: [[NativeMathNode]] = []
        var current: [NativeMathNode] = []
        while true {
            skipBlanks()
            guard let next = peek else { break }
            if startsLineBreak {
                try consumeLineBreak()
                lines.append([try collapse(current)])
                current = []
                continue
            }
            if next == "}" { throw NativeMathUnsupported("Unmatched closing brace") }
            if next == "&" { throw NativeMathUnsupported("Column separator outside an environment") }
            current.append(try parseAtomWithScripts(nil))
        }
        guard !lines.isEmpty else { return try collapse(current) }
        if !current.isEmpty { lines.append([try collapse(current)]) }
        guard lines.count <= NativeMathLimits.maxMatrixRows else { throw NativeMathUnsupported("Too many lines") }
        try countNode()
        return .matrix(.aligned, rows: lines)
    }

    private enum Stop { case brace, bracket, right, cell }

    private mutating func parseSequence(until stop: Stop, _ style: NativeMathTextStyle?) throws -> NativeMathNode {
        var items: [NativeMathNode] = []
        while true {
            skipBlanks()
            guard let next = peek else { throw NativeMathUnsupported("Unclosed group") }
            switch stop {
            case .brace where next == "}", .bracket where next == "]":
                position += 1
                return try collapse(items)
            case .right where isCommand("right"):
                return try collapse(items)
            case .cell where next == "&" || startsLineBreak || isCommand("end"):
                return try collapse(items)
            default:
                break
            }
            if next == "}" { throw NativeMathUnsupported("Unmatched closing brace") }
            items.append(try parseAtomWithScripts(style))
        }
    }

    private mutating func parseAtomWithScripts(_ style: NativeMathTextStyle?) throws -> NativeMathNode {
        let base = try parseAtom(style)
        var placement: NativeMathNode.ScriptPlacement = switch base {
        case .run(_, _, .big), .run(_, _, .limitFunction): .limits
        case .brace: .stacked
        default: .beside
        }
        var sub: NativeMathNode?
        var sup: NativeMathNode?
        scripts: while true {
            skipBlanks()
            switch peek {
            case "_":
                guard sub == nil else { throw NativeMathUnsupported("Double subscript") }
                position += 1
                sub = try nested { try $0.parseArgument(style) }
            case "^":
                guard sup == nil else { throw NativeMathUnsupported("Double superscript") }
                position += 1
                sup = try nested { try $0.parseArgument(style) }
            case "'":
                var primes = ""
                while peek == "'" { primes += "\u{2032}"; position += 1 }
                try countNode()
                let prime = NativeMathNode.run(primes, .upright, .ordinary)
                if let existing = sup {
                    try countNode()
                    sup = .row([existing, prime])
                } else {
                    sup = prime
                }
            case "\\" where isCommand("limits"):
                position += "\\limits".count
                if placement != .stacked { placement = .limits }
            case "\\" where isCommand("nolimits"):
                position += "\\nolimits".count
                placement = .beside
            default:
                break scripts
            }
        }
        guard sub != nil || sup != nil else { return base }
        try countNode()
        return .script(base: base, sub: sub, sup: sup, placement: placement)
    }

    /// One braced group or, as in TeX, one token: "x^12" raises only the 1.
    private mutating func parseArgument(_ style: NativeMathTextStyle?) throws -> NativeMathNode {
        skipBlanks()
        guard let next = peek else { throw NativeMathUnsupported("Missing argument") }
        if next == "{" {
            position += 1
            return try parseSequence(until: .brace, style)
        }
        if isDigit(next) {
            position += 1
            try countNode()
            return .run(String(next), .upright(under: style), .ordinary)
        }
        return try parseAtom(style)
    }

    private mutating func parseRequiredGroup(_ style: NativeMathTextStyle?) throws -> NativeMathNode {
        try nested { try $0.parseArgument(style) }
    }

    // MARK: Atoms

    private mutating func parseAtom(_ style: NativeMathTextStyle?) throws -> NativeMathNode {
        skipBlanks()
        guard let next = peek else { throw NativeMathUnsupported("Unexpected end of formula") }
        switch next {
        case "{":
            position += 1
            return try nested { try $0.parseSequence(until: .brace, style) }
        case "\\":
            position += 1
            return try parseCommand(style)
        case "_", "^":
            throw NativeMathUnsupported("Script without a base")
        default:
            return try parsePlainToken(style)
        }
    }

    private mutating func parsePlainToken(_ style: NativeMathTextStyle?) throws -> NativeMathNode {
        let token = source[position]
        position += 1
        try countNode()
        let upright = NativeMathTextStyle.upright(under: style)
        switch token {
        case "0"..."9" where token.isASCII:
            var number = String(token)
            while let next = peek, isDigit(next) || (next == "." && isDigit(peek(1))) {
                number.append(next)
                position += 1
            }
            return .run(number, upright, .ordinary)
        case _ where isLetter(token):
            if let letter = NativeMathSymbols.letter(token, in: style) { return .run(letter, .upright, .ordinary) }
            return .run(String(token), style ?? .italic, .ordinary)
        case "-":
            return .run("\u{2212}", upright, .spaced)
        case "*":
            return .run("\u{2217}", upright, .spaced)
        case "+", "=", "<", ">":
            return .run(String(token), upright, .spaced)
        case "/", "|", "(", ")", "[", "]", ",", ";", ":", ".", "!", "?":
            return .run(String(token), upright, .ordinary)
        default:
            if let role = NativeMathSymbols.typed[token] { return .run(String(token), upright, role) }
            guard !token.isASCII, token.isLetter else { throw NativeMathUnsupported("Unsupported character") }
            guard Self.isWordLetter(token) else {
                // One letter is one variable, as in ASCII. Capital Greek and ready-made mathematical letters stay upright.
                let isUpright = NativeMathSymbols.uprightLetters.contains(token) || Self.isMathematicalLetter(token)
                return .run(String(token), isUpright ? upright : style ?? .italic, .ordinary)
            }
            return .run(readWord(from: token), upright, .ordinary)
        }
    }

    /// Letters of a script without mathematical italics, such as Hangul, stay together as words with one space between them.
    private mutating func readWord(from first: Character) -> String {
        var word = String(first)
        while let next = peek {
            if Self.isWordLetter(next) {
                word.append(next)
                position += 1
                continue
            }
            var blanks = 0
            while peek(blanks)?.isWhitespace == true { blanks += 1 }
            guard blanks > 0, let letter = peek(blanks), Self.isWordLetter(letter) else { break }
            word.append(" ")
            position += blanks
        }
        return word
    }

    /// Anything past Latin, Greek and Cyrillic.
    private static func isWordLetter(_ character: Character) -> Bool {
        guard character.isLetter, let scalar = character.unicodeScalars.first?.value else { return false }
        return scalar >= 0x0530 && !(0x1E00...0x1FFF).contains(scalar) && !isMathematicalLetter(character)
    }

    private static func isMathematicalLetter(_ character: Character) -> Bool {
        guard let scalar = character.unicodeScalars.first?.value else { return false }
        return (0x2100...0x214F).contains(scalar) || (0x1D400...0x1D7FF).contains(scalar)
    }

    // MARK: Commands

    private mutating func parseCommand(_ style: NativeMathTextStyle?) throws -> NativeMathNode {
        guard let next = peek else { throw NativeMathUnsupported("Trailing backslash") }
        guard isLetter(next) else {
            position += 1
            try countNode()
            switch next {
            case ",": return .space(em: 0.17)
            case ":": return .space(em: 0.22)
            case ";", " ": return .space(em: 0.28)
            case "!": return .space(em: -0.12)
            case "{", "}", "%", "$", "_", "&", "#": return .run(String(next), .upright(under: style), .ordinary)
            case "|": return .run("\u{2016}", .upright(under: style), .ordinary)
            default: throw NativeMathUnsupported("Unsupported control symbol")
            }
        }
        return try parseControlWord(readLetters(), style)
    }

    private mutating func parseControlWord(_ name: String, _ style: NativeMathTextStyle?) throws -> NativeMathNode {
        let upright = NativeMathTextStyle.upright(under: style)
        switch name {
        case "frac", "dfrac", "tfrac":
            let numerator = try parseRequiredGroup(style)
            let denominator = try parseRequiredGroup(style)
            try countNode()
            return .fraction(numerator: numerator, denominator: denominator)
        case "binom", "dbinom", "tbinom":
            let top = try parseRequiredGroup(style)
            let bottom = try parseRequiredGroup(style)
            try countNode()
            return .binomial(top: top, bottom: bottom)
        case "boxed":
            let body = try parseRequiredGroup(style)
            try countNode()
            return .boxed(body)
        case "underbrace", "overbrace":
            let body = try parseRequiredGroup(style)
            try countNode()
            return .brace(body: body, isOver: name == "overbrace")
        case "overset", "stackrel", "underset":
            let mark = try parseRequiredGroup(style)
            let base = try parseRequiredGroup(style)
            try countNode()
            let isUnder = name == "underset"
            return .script(base: base, sub: isUnder ? mark : nil, sup: isUnder ? nil : mark, placement: .stacked)
        case "tag":
            let isStarred = peek == "*"
            if isStarred { position += 1 }
            let label = try readTextGroup()
            for _ in 0..<3 { try countNode() }
            return .row([.space(em: 2), .run(isStarred ? label : "(\(label))", .upright, .ordinary)])
        case "sqrt":
            skipBlanks()
            var index: NativeMathNode?
            if peek == "[" {
                position += 1
                index = try nested { try $0.parseSequence(until: .bracket, style) }
            }
            let body = try parseRequiredGroup(style)
            try countNode()
            return .root(body: body, index: index)
        case "text", "textrm":
            return try textRun(style == .italic ? .italic : upright)
        case "textbf":
            return try textRun(.boldUpright)
        case "textit":
            return try textRun(.italic)
        case "mathbb":
            skipBlanks()
            var letters = ""
            if let letter = peek, isLetter(letter) {
                letters = String(letter)
                position += 1
            } else {
                letters = try readTextGroup()
            }
            try countNode()
            return .run(letters.map { NativeMathSymbols.blackboardBold[$0] ?? String($0) }.joined(), .upright, .ordinary)
        case "operatorname":
            let isStarred = peek == "*"
            if isStarred { position += 1 }
            let operatorName = try readTextGroup()
            guard !operatorName.contains(where: { "^_{}".contains($0) }) else {
                throw NativeMathUnsupported("Unsupported operator name")
            }
            try countNode()
            return .run(operatorName, upright, isStarred ? .limitFunction : .function)
        case "left":
            let left = try parseDelimiter()
            let body = try nested { try $0.parseSequence(until: .right, style) }
            position += "\\right".count
            let right = try parseDelimiter()
            try countNode()
            return .delimited(left: left, right: right, body: body)
        case "begin":
            return try parseEnvironment(style)
        case "displaystyle", "textstyle", "scriptstyle", "limits", "nolimits", "notag", "nonumber":
            try countNode()
            return .space(em: 0)
        default:
            break
        }
        if let font = NativeMathSymbols.fontCommands[name] { return try parseRequiredGroup(font) }
        if let accent = NativeMathSymbols.accents[name] {
            let body = try parseRequiredGroup(style)
            try countNode()
            return .accent(accent, body: body)
        }
        try countNode()
        if let em = NativeMathSymbols.spaces[name] { return .space(em: em) }
        if let glyph = NativeMathSymbols.lowercaseGreek[name] {
            let greekStyle: NativeMathTextStyle = switch style {
            case .boldUpright, .boldItalic: .boldItalic
            case .upright: .upright
            default: .italic
            }
            return .run(glyph, greekStyle, .ordinary)
        }
        if let glyph = NativeMathSymbols.operators[name] { return .run(glyph, upright, .spaced) }
        if let glyph = NativeMathSymbols.bigOperators[name] {
            return .run(glyph, upright, glyph.count == 1 ? .big : .limitFunction)
        }
        if let glyph = NativeMathSymbols.integrals[name] { return .run(glyph, upright, .integral) }
        if let glyph = NativeMathSymbols.uppercaseGreek[name] ?? NativeMathSymbols.symbols[name] {
            return .run(glyph, upright, .ordinary)
        }
        if NativeMathSymbols.functions.contains(name) { return .run(name, upright, .function) }
        throw NativeMathUnsupported("Unsupported command \\\(name)")
    }

    private mutating func textRun(_ style: NativeMathTextStyle) throws -> NativeMathNode {
        let text = try readTextGroup()
        try countNode()
        return .run(text, style, .ordinary)
    }

    /// The literal text of a braced group, where a backslash only escapes.
    private mutating func readTextGroup() throws -> String {
        skipBlanks()
        guard peek == "{" else { throw NativeMathUnsupported("Expected a text group") }
        position += 1
        var text = ""
        var braces = 1
        while let next = peek {
            position += 1
            switch next {
            case "\\":
                guard let escaped = peek, "{}$%&_# ,".contains(escaped) else {
                    throw NativeMathUnsupported("Unsupported escape in text")
                }
                // "arg\,max" has a thin space.
                text.append(escaped == "," ? "\u{2009}" : escaped)
                position += 1
                continue
            case "$":
                // Math inside text.
                throw NativeMathUnsupported("Unsupported math in text")
            case "{":
                braces += 1
                guard braces <= NativeMathLimits.maxNestingDepth else { throw NativeMathUnsupported("Nested too deeply") }
            case "}":
                braces -= 1
                if braces == 0 { return text }
            default:
                break
            }
            // A line break in the source is a space in text.
            text.append(next.isNewline ? " " : next)
        }
        throw NativeMathUnsupported("Unclosed text group")
    }

    private mutating func parseDelimiter() throws -> NativeMathDelimiter {
        skipBlanks()
        guard let next = peek else { throw NativeMathUnsupported("Missing delimiter") }
        position += 1
        switch next {
        case ".": return .none
        case "(": return .leftParen
        case ")": return .rightParen
        case "[": return .leftBracket
        case "]": return .rightBracket
        case "|": return .pipe
        case "\\":
            switch peek {
            case "{": position += 1; return .leftBrace
            case "}": position += 1; return .rightBrace
            case "|": position += 1; return .doublePipe
            default:
                if let delimiter = NativeMathSymbols.delimiters[readLetters()] { return delimiter }
            }
        default:
            break
        }
        throw NativeMathUnsupported("Unsupported delimiter")
    }

    private mutating func parseEnvironment(_ style: NativeMathTextStyle?) throws -> NativeMathNode {
        let name = try readTextGroup()
        guard let kind = NativeMathSymbols.environments[name] else { throw NativeMathUnsupported("Unsupported environment") }
        let rows = try nested { parser in try parser.parseRows(environment: name, style) }
        try countNode()
        return .matrix(kind, rows: rows)
    }

    private mutating func parseRows(environment name: String, _ style: NativeMathTextStyle?) throws -> [[NativeMathNode]] {
        var rows: [[NativeMathNode]] = []
        var row: [NativeMathNode] = []
        var cells = 0
        while true {
            skipBlanks()
            if isCommand("end") {
                position += "\\end".count
                guard try readTextGroup() == name else { throw NativeMathUnsupported("Mismatched environment") }
                if !row.isEmpty { rows.append(row) }
                guard !rows.isEmpty else { throw NativeMathUnsupported("Empty environment") }
                guard rows.count <= NativeMathLimits.maxMatrixRows else { throw NativeMathUnsupported("Too many rows") }
                return rows
            }
            row.append(try parseSequence(until: .cell, style))
            cells += 1
            guard cells <= NativeMathLimits.maxMatrixCells, row.count <= NativeMathLimits.maxMatrixColumns else {
                throw NativeMathUnsupported("Matrix is too large")
            }
            if peek == "&" {
                position += 1
            } else if startsLineBreak {
                try consumeLineBreak()
                rows.append(row)
                row = []
            }
        }
    }

    // MARK: Scanning

    private var peek: Character? { peek(0) }

    private func peek(_ offset: Int) -> Character? {
        position + offset < source.count ? source[position + offset] : nil
    }

    private func isDigit(_ character: Character?) -> Bool {
        guard let character else { return false }
        return character.isASCII && character.isNumber
    }

    private func isLetter(_ character: Character?) -> Bool {
        guard let character else { return false }
        return character.isASCII && character.isLetter
    }

    private var startsLineBreak: Bool { peek == "\\" && peek(1) == "\\" }

    /// A row end, its optional star and its optional extra space, as in "\\*[4pt]". Any other bracket opens the next row,
    /// as in "\\ [A] = 1".
    private mutating func consumeLineBreak() throws {
        position += 2
        if peek == "*" { position += 1 }
        skipBlanks()
        guard peek == "[", let close = (1...16).first(where: { peek($0) == "]" }),
              Self.isLength(String(source[(position + 1)..<(position + close)]))
        else { return }
        position += close + 1
    }

    /// A number and a TeX unit.
    private static func isLength(_ text: String) -> Bool {
        let trimmed = text.trimmingCharacters(in: .whitespaces)
        guard ["pt", "em", "ex", "mu", "mm", "cm", "in", "bp", "pc", "dd", "cc", "sp"].contains(trimmed.suffix(2)) else { return false }
        let number = trimmed.dropLast(2).trimmingCharacters(in: .whitespaces)
        return number.allSatisfy { $0.isASCII && ($0.isNumber || "+-.".contains($0)) } && Double(number) != nil
    }

    private mutating func skipBlanks() {
        while let next = peek {
            if next.isWhitespace {
                position += 1
            } else if next == "%" {
                while let skipped = peek, !skipped.isNewline { position += 1 }
            } else {
                return
            }
        }
    }

    private mutating func readLetters() -> String {
        let start = position
        while isLetter(peek) { position += 1 }
        return String(source[start..<position])
    }

    private func isCommand(_ word: String) -> Bool {
        guard peek == "\\" else { return false }
        var offset = 1
        for letter in word {
            guard peek(offset) == letter else { return false }
            offset += 1
        }
        return !isLetter(peek(offset))
    }

    // MARK: Limits

    private mutating func nested<Value>(_ body: (inout NativeMathParser) throws -> Value) throws -> Value {
        depth += 1
        guard depth <= NativeMathLimits.maxNestingDepth else { throw NativeMathUnsupported("Nested too deeply") }
        defer { depth -= 1 }
        return try body(&self)
    }

    private mutating func countNode() throws {
        nodeCount += 1
        guard nodeCount <= NativeMathLimits.maxNodes else { throw NativeMathUnsupported("Formula is too complex") }
    }

    private mutating func collapse(_ items: [NativeMathNode]) throws -> NativeMathNode {
        if items.count == 1 { return items[0] }
        try countNode()
        return items.isEmpty ? .space(em: 0) : .row(items)
    }
}
