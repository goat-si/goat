import Foundation

/// The card JSON reader. It follows serde_json as the Rust contract reads cards (crates/goat2-contracts/src/genui/mod.rs) where
/// RN's JSON.parse and Foundation's JSONSerialization differ (parity pass 18 P18G-05..07):
/// - a duplicated key in a struct object is refused ("duplicate field"); the two maps of a card, `initialState` and
///   `intents`, keep the last value (BTreeMap). JSONSerialization keeps the first and JSON.parse the last everywhere.
/// - an integer literal stays an integer and a literal with a fraction or exponent is a float, so 1.0 is not a u32.
/// - a lone surrogate escape is refused, as are control characters in strings, a number out of range, and nesting past 128.
/// Keys are compared by UTF-16 unit; a non-ASCII key becomes a placeholder that no schema lookup finds and identifier
/// validation refuses (Swift String keys compare canonically, so U+212A would otherwise be found as K).
/// Every unit is read once; recursion is bounded by the nesting limit.
enum GenUiJSON {
    static let maxDepth = 128

    struct Failure: Error, Equatable { let message: String }

    private indirect enum Value {
        case null, bool(Bool), integer(Int64), number(Double), string(String), array([Value]), object([(key: [UInt16], value: Value)])
    }

    /// Any JSON document, every object read as a struct.
    static func parse(_ text: String) throws -> Any {
        var shadowed: [String: [Any]] = [:]
        return try foundation(read(text), mapKeys: [], depth: 0, shadowed: &shadowed)
    }

    /// A card document. The root's initialState and intents objects are maps: a duplicated key keeps its last value, and
    /// the earlier values are returned in `shadowed` (by map name) because serde reads every entry before keeping the last.
    struct CardDocument {
        let root: Any
        let shadowed: [String: [Any]]
    }

    static func parseCard(_ text: String) throws -> CardDocument {
        var shadowed: [String: [Any]] = [:]
        let root = try foundation(read(text), mapKeys: [Array("initialState".utf16), Array("intents".utf16)], depth: 0,
                                  shadowed: &shadowed)
        return CardDocument(root: root, shadowed: shadowed)
    }

    private static func read(_ text: String) throws -> Value {
        var reader = Reader(units: Array(text.utf16))
        reader.skipWhitespace()
        let value = try reader.value(depth: 0)
        reader.skipWhitespace()
        guard reader.index == reader.units.count else { throw Failure(message: "trailing characters") }
        return value
    }

    /// Foundation values for the validator: NSNull, CFBoolean, NSNumber (Int64 for an integer literal, Double otherwise),
    /// String, [Any] and [String: Any]. Every object is a struct except the card root's map members.
    private static func foundation(_ value: Value, mapKeys: [[UInt16]], depth: Int, shadowed: inout [String: [Any]]) throws -> Any {
        switch value {
        case .null: return NSNull()
        case .bool(let flag): return flag as NSNumber
        case .integer(let integer): return NSNumber(value: integer)
        case .number(let number): return NSNumber(value: number)
        case .string(let string): return string
        case .array(let items):
            var converted: [Any] = []
            for item in items { converted.append(try foundation(item, mapKeys: [], depth: depth + 1, shadowed: &shadowed)) }
            return converted
        case .object(let members):
            var seen: Set<[UInt16]> = []
            var object: [String: Any] = [:]
            var placeholder = 0
            for member in members {
                guard seen.insert(member.key).inserted else {
                    throw Failure(message: "duplicate field \(String(decoding: member.key, as: UTF16.self).debugDescription)")
                }
                let child = depth == 0 && mapKeys.contains(member.key)
                    ? try mapObject(member.value, name: String(decoding: member.key, as: UTF16.self), depth: depth + 1,
                                    shadowed: &shadowed)
                    : try foundation(member.value, mapKeys: [], depth: depth + 1, shadowed: &shadowed)
                object[key(member.key, placeholder: &placeholder)] = child
            }
            return object
        }
    }

    /// A map member of the card: a duplicated key keeps its last value; earlier values go to `shadowed`.
    private static func mapObject(_ value: Value, name: String, depth: Int, shadowed: inout [String: [Any]]) throws -> Any {
        guard case .object(let members) = value else {
            return try foundation(value, mapKeys: [], depth: depth, shadowed: &shadowed)
        }
        var order: [[UInt16]] = []
        var latest: [[UInt16]: Value] = [:]
        for member in members {
            if let earlier = latest[member.key] {
                shadowed[name, default: []].append(try foundation(earlier, mapKeys: [], depth: depth + 1, shadowed: &shadowed))
            } else {
                order.append(member.key)
            }
            latest[member.key] = member.value
        }
        var object: [String: Any] = [:]
        var placeholder = 0
        for key in order {
            guard let child = latest[key] else { continue }
            object[self.key(key, placeholder: &placeholder)] = try foundation(child, mapKeys: [], depth: depth + 1, shadowed: &shadowed)
        }
        return object
    }

    private static func key(_ units: [UInt16], placeholder: inout Int) -> String {
        if units.allSatisfy({ $0 < 0x80 }) { return String(decoding: units, as: UTF16.self) }
        defer { placeholder += 1 }
        return "\u{0}\(placeholder)"
    }

    private struct Reader {
        let units: [UInt16]
        var index = 0

        private func failure(_ message: String) -> Failure { Failure(message: "\(message) at \(index)") }

        mutating func skipWhitespace() {
            while index < units.count, [0x20, 0x09, 0x0A, 0x0D].contains(units[index]) { index += 1 }
        }

        mutating func value(depth: Int) throws -> Value {
            guard index < units.count else { throw failure("unexpected end") }
            switch units[index] {
            case 0x7B: return try object(depth: depth + 1)
            case 0x5B: return try array(depth: depth + 1)
            case 0x22: return .string(try string())
            case 0x74: try literal("true"); return .bool(true)
            case 0x66: try literal("false"); return .bool(false)
            case 0x6E: try literal("null"); return .null
            default: return try number()
            }
        }

        private mutating func literal(_ word: String) throws {
            let expected = Array(word.utf16)
            guard index + expected.count <= units.count, units[index..<(index + expected.count)].elementsEqual(expected) else {
                throw failure("invalid literal")
            }
            index += expected.count
        }

        private mutating func object(depth: Int) throws -> Value {
            guard depth <= GenUiJSON.maxDepth else { throw failure("nesting deeper than \(GenUiJSON.maxDepth)") }
            index += 1
            var members: [(key: [UInt16], value: Value)] = []
            skipWhitespace()
            if index < units.count, units[index] == 0x7D { index += 1; return .object(members) }
            while true {
                skipWhitespace()
                guard index < units.count, units[index] == 0x22 else { throw failure("expected a key") }
                let key = Array(try string().utf16)
                skipWhitespace()
                guard index < units.count, units[index] == 0x3A else { throw failure("expected a colon") }
                index += 1
                skipWhitespace()
                members.append((key, try value(depth: depth)))
                skipWhitespace()
                guard index < units.count else { throw failure("unexpected end") }
                if units[index] == 0x2C { index += 1; continue }
                guard units[index] == 0x7D else { throw failure("expected , or }") }
                index += 1
                return .object(members)
            }
        }

        private mutating func array(depth: Int) throws -> Value {
            guard depth <= GenUiJSON.maxDepth else { throw failure("nesting deeper than \(GenUiJSON.maxDepth)") }
            index += 1
            var items: [Value] = []
            skipWhitespace()
            if index < units.count, units[index] == 0x5D { index += 1; return .array(items) }
            while true {
                skipWhitespace()
                items.append(try value(depth: depth))
                skipWhitespace()
                guard index < units.count else { throw failure("unexpected end") }
                if units[index] == 0x2C { index += 1; continue }
                guard units[index] == 0x5D else { throw failure("expected , or ]") }
                index += 1
                return .array(items)
            }
        }

        private mutating func hex4() throws -> UInt16 {
            guard index + 4 <= units.count else { throw failure("short unicode escape") }
            var value: UInt16 = 0
            for unit in units[index..<(index + 4)] {
                let digit: UInt16
                switch unit {
                case 0x30...0x39: digit = unit - 0x30
                case 0x41...0x46: digit = unit - 0x41 + 10
                case 0x61...0x66: digit = unit - 0x61 + 10
                default: throw failure("invalid unicode escape")
                }
                value = value << 4 | digit
            }
            index += 4
            return value
        }

        private mutating func string() throws -> String {
            index += 1
            var out: [UInt16] = []
            while true {
                guard index < units.count else { throw failure("unterminated string") }
                let unit = units[index]
                index += 1
                switch unit {
                case 0x22:
                    return String(decoding: out, as: UTF16.self)
                case 0x5C:
                    guard index < units.count else { throw failure("unterminated escape") }
                    let escape = units[index]
                    index += 1
                    switch escape {
                    case 0x22, 0x5C, 0x2F: out.append(escape)
                    case 0x62: out.append(0x08)
                    case 0x66: out.append(0x0C)
                    case 0x6E: out.append(0x0A)
                    case 0x72: out.append(0x0D)
                    case 0x74: out.append(0x09)
                    case 0x75:
                        let first = try hex4()
                        if (0xDC00...0xDFFF).contains(first) { throw failure("lone trailing surrogate") }
                        if (0xD800...0xDBFF).contains(first) {
                            guard index + 6 <= units.count, units[index] == 0x5C, units[index + 1] == 0x75 else {
                                throw failure("lone leading surrogate")
                            }
                            index += 2
                            let second = try hex4()
                            guard (0xDC00...0xDFFF).contains(second) else { throw failure("lone leading surrogate") }
                            out.append(first); out.append(second)
                        } else {
                            out.append(first)
                        }
                    default: throw failure("invalid escape")
                    }
                case 0x00...0x1F:
                    throw failure("control character in string")
                default:
                    out.append(unit)
                }
            }
        }

        /// RFC 8259 numbers: -?(0|[1-9][0-9]*)(\.[0-9]+)?([eE][+-]?[0-9]+)?. An integer literal that fits Int64 stays an
        /// integer; anything else is a finite double, or an error as serde_json's "number out of range".
        private mutating func number() throws -> Value {
            let start = index
            func digits() -> Int {
                let from = index
                while index < units.count, (0x30...0x39).contains(units[index]) { index += 1 }
                return index - from
            }
            var isInteger = true
            if index < units.count, units[index] == 0x2D { index += 1 }
            guard index < units.count, (0x30...0x39).contains(units[index]) else { throw failure("invalid number") }
            if units[index] == 0x30 { index += 1 } else { _ = digits() }
            if index < units.count, units[index] == 0x2E {
                index += 1
                isInteger = false
                guard digits() > 0 else { throw failure("invalid number") }
            }
            if index < units.count, units[index] == 0x65 || units[index] == 0x45 {
                index += 1
                isInteger = false
                if index < units.count, units[index] == 0x2B || units[index] == 0x2D { index += 1 }
                guard digits() > 0 else { throw failure("invalid number") }
            }
            let text = String(decoding: units[start..<index], as: UTF16.self)
            // serde_json reads -0 as a float negative zero, not the integer 0.
            if isInteger, let integer = Int64(text), !(integer == 0 && units[start] == 0x2D) { return .integer(integer) }
            guard let double = Double(text), double.isFinite else { throw failure("number out of range") }
            return .number(double)
        }
    }
}
