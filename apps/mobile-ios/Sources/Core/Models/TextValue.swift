import Foundation

enum TextValue {
    static func trimmed(_ text: String) -> String {
        text.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    static func nonEmpty(_ raw: Any?) -> String? {
        guard let text = raw as? String else { return nil }
        let value = trimmed(text)
        return value.isEmpty ? nil : value
    }
}
