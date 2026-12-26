import Foundation

extension Error {
    /// The words of an error before any translation, for code that sorts errors by them. `localizedDescription` is for people and
    /// follows the app's language.
    var englishDescription: String {
        switch self {
        case let error as GoatCoreError: error.description(locale: Locale(identifier: "en"))
        case let error as LiveStructuredRPCError: error.message
        default: localizedDescription
        }
    }
}
