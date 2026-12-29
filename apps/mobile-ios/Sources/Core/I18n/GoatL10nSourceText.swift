import Foundation

/// Text written in English in the code and looked up in the string catalog by that English. Each interpolated value
/// becomes a numbered placeholder, so a translation can move it: "Delete \(name)" is the entry "source:Delete %1$@".
struct GoatL10nSourceText: ExpressibleByStringInterpolation, Sendable {
    /// The English text with its placeholders.
    let template: String
    let arguments: [String]

    /// The prefix keeps a key from ever equalling a translation, "Zen" for one, so a missing entry is never taken for text.
    var key: String { "source:" + template }

    init(stringLiteral value: String) {
        template = value
        arguments = []
    }

    init(stringInterpolation: StringInterpolation) {
        template = stringInterpolation.template
        arguments = stringInterpolation.arguments
    }

    struct StringInterpolation: StringInterpolationProtocol {
        fileprivate var template = ""
        fileprivate var arguments: [String] = []

        init(literalCapacity: Int, interpolationCount: Int) {
            template.reserveCapacity(literalCapacity + interpolationCount * 4)
        }

        mutating func appendLiteral(_ literal: String) { template += literal }

        mutating func appendInterpolation(_ value: some CustomStringConvertible) {
            arguments.append(value.description)
            template += "%\(arguments.count)$@"
        }
    }

    var text: String { filling(template) }

    /// Fills the placeholders in one pass, so a value that itself holds "%1$@" or "%" stays as it is.
    func filling(_ template: String) -> String {
        guard !arguments.isEmpty else { return template }
        var result = ""
        var rest = Substring(template)
        while let percent = rest.firstIndex(of: "%") {
            result += rest[..<percent]
            let digits = rest[rest.index(after: percent)...].prefix { $0.isASCII && $0.isNumber }
            if let number = Int(digits), arguments.indices.contains(number - 1), rest[digits.endIndex...].hasPrefix("$@") {
                result += arguments[number - 1]
                rest = rest[rest.index(digits.endIndex, offsetBy: 2)...]
            } else {
                result += "%"
                rest = rest[rest.index(after: percent)...]
            }
        }
        return result + rest
    }
}

extension GoatL10n {
    /// The translation of English source text whose catalog entry covers every language. Without one it stays English.
    static func sourceText(_ en: GoatL10nSourceText, locale: Locale? = nil) -> String {
        sourceText(en, ko: en.text, locale: locale)
    }

    /// The translation of English words that mean different things in different places: "Open" as a state has the entry
    /// "source:Open#ctx:state", apart from "source:Open" on a button.
    static func sourceTextInContext(_ context: String, _ en: GoatL10nSourceText, locale: Locale? = nil) -> String {
        let effectiveLocale = locale ?? activeLocale
        if GoatSupportedLocale.resolve(from: effectiveLocale) == .en { return en.text }
        let key = en.key + "#ctx:" + context
        let template = string(forKey: key, defaultValue: key, locale: effectiveLocale)
        return template == key ? en.text : en.filling(template)
    }

    /// The translation of English source text. Text without a catalog entry falls back to `ko` in Korean and to English
    /// in every other locale.
    static func sourceText(_ en: GoatL10nSourceText, ko: String, locale: Locale? = nil) -> String {
        let effectiveLocale = locale ?? activeLocale
        if GoatSupportedLocale.resolve(from: effectiveLocale) == .en { return en.text }
        let template = string(forKey: en.key, defaultValue: en.key, locale: effectiveLocale)
        guard template != en.key else { return isKoreanLocale(effectiveLocale) ? ko : en.text }
        return en.filling(template)
    }
}

extension Locale {
    func sourceText(_ text: GoatL10nSourceText) -> String {
        GoatL10n.sourceText(text, locale: GoatL10n.effectiveTypographyLocale(environmentLocale: self))
    }
}
