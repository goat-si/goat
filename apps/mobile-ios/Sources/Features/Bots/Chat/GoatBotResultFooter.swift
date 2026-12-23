import Foundation

/// The closing "NEEDS INPUT: ..." line of a worker's report, read as the host reads it (goat2-host-ports bot/empty_prompt.rs).
enum GoatBotResultFooter: Equatable {
    case absent
    /// "NEEDS INPUT: none" asks nothing.
    case empty
    case asks

    private static let nothing: Set<String> = Set([
        "none", "n/a", "na", "nil", "null", "nothing", "no", "nope", "not needed", "no input needed",
        "nothing needed", "nothing required", "-", "—", "(none)", "없음", "없습니다", "없어요", "필요 없음", "필요없음", "해당 없음",
        "없음.", "无", "没有", "無", "不需要", "なし", "ありません", "特になし", "нет", "ничего", "ninguno", "ninguna", "nada", "aucun",
        "aucune", "rien", "keine", "keiner", "nichts", "nenhum", "nenhuma", "nessuno", "niente", "geen", "yok",
    ].map(normalized))

    static func of(_ text: String) -> GoatBotResultFooter {
        guard let line = lastLine(of: text), let value = value(in: line) else { return .absent }
        let asked = normalized(value)
        return asked.isEmpty || nothing.contains(asked) ? .empty : .asks
    }

    /// The report without a footer that asks nothing.
    static func strippingEmpty(_ text: String) -> String {
        guard of(text) == .empty else { return text }
        let kept = trimmed(text)
        guard let start = kept.lastIndex(where: \.isNewline) else { return "" }
        return trimmed(String(kept[..<start]))
    }

    private static func lastLine(of text: String) -> String? {
        text.split(whereSeparator: \.isNewline).last { !trimmed(String($0)).isEmpty }.map(String.init)
    }

    /// What follows the label, in English or Korean. Nil when the line has no label.
    private static func value(in line: String) -> String? {
        var rest = line.drop { $0.isWhitespace || "-*>`_".contains($0) }
        guard let label = ["needs input", "needs_input", "입력 필요"].first(where: { rest.lowercased().hasPrefix($0) }) else { return nil }
        rest = rest.dropFirst(label.count)
        if let next = rest.first, !next.isWhitespace, !"*_`:：-".contains(next) { return nil }
        rest = rest.drop { $0.isWhitespace || "*_`".contains($0) }
        if let mark = rest.first, ":：-".contains(mark) { rest = rest.dropFirst() }
        return trimmed(String(rest))
    }

    private static func normalized(_ value: String) -> String {
        let marks = CharacterSet(charactersIn: "\"'()[]{}“”‘’`*_.。!！~…").union(.whitespacesAndNewlines)
        return value.trimmingCharacters(in: marks).lowercased()
    }

    private static func trimmed(_ text: String) -> String { text.trimmingCharacters(in: .whitespacesAndNewlines) }
}
