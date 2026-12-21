import Foundation
import os
import SwiftUI

/// The 9 canonical locales shipped across GOAT 2 Native (iOS & Android) in parity with RN catalogs.
public enum GoatSupportedLocale: String, CaseIterable, Sendable, Hashable, Codable {
    case de = "de"
    case en = "en"
    case es = "es"
    case fr = "fr"
    case ja = "ja"
    case ko = "ko"
    case ptBR = "pt-BR"
    case ru = "ru"
    case zh = "zh"

    public static let defaultLocale: GoatSupportedLocale = .en

    /// Native display name shown in language pickers regardless of current UI locale.
    public var nativeDisplayName: String {
        switch self {
        case .de: return "Deutsch"
        case .en: return "English"
        case .es: return "Español"
        case .fr: return "Français"
        case .ja: return "日本語"
        case .ko: return "한국어"
        case .ptBR: return "Português (Brasil)"
        case .ru: return "Русский"
        case .zh: return "中文"
        }
    }

    /// Corresponding Android `res/` qualifier directory for cross-platform parity verification.
    public var androidResourceDirectory: String {
        switch self {
        case .en: return "values"
        case .ptBR: return "values-pt-rBR"
        default: return "values-\(rawValue)"
        }
    }

    public var isKorean: Bool { self == .ko }

    /// Resolves any BCP-47 / POSIX locale identifier (e.g. `ko_KR`, `pt-BR`, `zh-Hans-CN`) safely.
    public static func resolve(identifier: String) -> GoatSupportedLocale {
        let normalized = identifier
            .trimmingCharacters(in: .whitespacesAndNewlines)
            .replacingOccurrences(of: "_", with: "-")
            .lowercased()
        guard !normalized.isEmpty else { return .defaultLocale }

        if normalized == "pt-br" || normalized.hasPrefix("pt-br-") || normalized == "pt" || normalized.hasPrefix("pt-") {
            return .ptBR
        }

        let primary = normalized.split(separator: "-").first.map(String.init) ?? normalized
        switch primary {
        case "de": return .de
        case "en": return .en
        case "es": return .es
        case "fr": return .fr
        case "ja": return .ja
        case "ko": return .ko
        case "ru": return .ru
        case "zh": return .zh
        default: return .defaultLocale
        }
    }

    public static func resolve(from locale: Locale) -> GoatSupportedLocale {
        if let code = locale.language.languageCode?.identifier, !code.isEmpty {
            if code.lowercased() == "pt" {
                return .ptBR
            }
            let resolved = resolve(identifier: code)
            if resolved != .defaultLocale || code.lowercased() == "en" {
                return resolved
            }
        }
        return resolve(identifier: locale.identifier)
    }
}

/// Strongly-typed localization, fallback-safe lookup, and locale-aware Korean typography helper
/// enforcing `DESIGN.md` (`FE-TYPO-FLOOR-01`, `INV-07`, Korean bold/emphasis weight `>= 600`).
public enum GoatL10n {
    /// Minimum readable typography floor across Desktop & Mobile (`12pt`, `FE-TYPO-FLOOR-01`).
    public static let minimumReadableFontSize: CGFloat = 12

    /// Canonical resource bundle containing compiled `Resources/Localizable.xcstrings` tables.
    public static var resourceBundle: Bundle { .module }

    private static let missingKeySentinel = "\u{0000}__GOAT_L10N_MISSING__\u{0000}"
    private static let activeLocaleLock = OSAllocatedUnfairLock<Locale>(initialState: Locale(identifier: GoatSupportedLocale.defaultLocale.rawValue))
    private static let lprojBundleCache = OSAllocatedUnfairLock<[String: Bundle]>(initialState: [:])

    // MARK: - Active App Locale

    /// Active app locale synchronized from `SettingsPreferences.app.document.resolvedLanguage`.
    public static var activeLocale: Locale {
        activeLocaleLock.withLock { $0 }
    }

    /// Updates the active app locale used when callers omit an explicit `locale`.
    public static func setActiveLocale(_ locale: Locale) {
        activeLocaleLock.withLock { $0 = locale }
    }

    /// Synchronizes `activeLocale` without redundant writes when already matching.
    @discardableResult
    public static func syncActiveLocaleIfNeeded(_ locale: Locale) -> Bool {
        activeLocaleLock.withLock { current in
            guard current.identifier != locale.identifier else { return false }
            current = locale
            return true
        }
    }

    /// Resolves a stored language preference (`"system"`, `"en"`, `"ko"`, `"pt-BR"`, etc.) to a `Locale`
    /// matching RN `resolveLocaleSelection` (`packages/goat2-client/src/shared/locales.ts:43-53`).
    public static func resolveAppLocale(
        preference: String,
        systemLocales: [String] = Locale.preferredLanguages
    ) -> Locale {
        let trimmed = preference.trimmingCharacters(in: .whitespacesAndNewlines)
        if let exact = GoatSupportedLocale.allCases.first(where: { $0.rawValue.caseInsensitiveCompare(trimmed) == .orderedSame }) {
            return Locale(identifier: exact.rawValue)
        }
        for tag in systemLocales {
            if let matched = matchSupportedSystemLocale(tag) {
                return Locale(identifier: matched.rawValue)
            }
        }
        return Locale(identifier: GoatSupportedLocale.defaultLocale.rawValue)
    }

    private static func matchSupportedSystemLocale(_ tag: String) -> GoatSupportedLocale? {
        let normalized = tag
            .trimmingCharacters(in: .whitespacesAndNewlines)
            .replacingOccurrences(of: "_", with: "-")
            .lowercased()
        guard !normalized.isEmpty else { return nil }
        if let exact = GoatSupportedLocale.allCases.first(where: { $0.rawValue.lowercased() == normalized }) {
            return exact
        }
        let parts = normalized.split(separator: "-").map(String.init)
        // RN `TRADITIONAL_CHINESE`: our `zh` catalog is Simplified, so Traditional tags do not match `zh`.
        if parts.first == "zh", parts.count >= 2, ["hant", "tw", "hk", "mo"].contains(parts[1]) {
            return nil
        }
        if let language = parts.first {
            if let byLanguage = GoatSupportedLocale.allCases.first(where: { $0.rawValue.lowercased() == language }) {
                return byLanguage
            }
            if language == "pt", parts.contains("br") {
                return .ptBR
            }
        }
        return nil
    }

    // MARK: - Strongly-Typed Lookup

    /// Fallback-safe lookup for a strongly-typed `GoatL10nKey`.
    /// Never returns an empty string, internal sentinel, or raw key when a fallback is available.
    /// Rejects blank/whitespace or raw-key custom `fallback` overrides in favor of `key.defaultValue`.
    public static func string(
        _ key: GoatL10nKey,
        locale: Locale? = nil,
        bundle: Bundle = GoatL10n.resourceBundle,
        tableName: String? = nil,
        fallback: String? = nil
    ) -> String {
        let effectiveFallback: String
        if let fallback {
            let trimmedFallback = fallback.trimmingCharacters(in: .whitespacesAndNewlines)
            if !trimmedFallback.isEmpty && trimmedFallback != key.rawValue {
                effectiveFallback = fallback
            } else {
                effectiveFallback = key.defaultValue
            }
        } else {
            effectiveFallback = key.defaultValue
        }
        return string(
            forKey: key.rawValue,
            defaultValue: effectiveFallback,
            locale: locale,
            bundle: bundle,
            tableName: tableName
        )
    }

    /// Fallback-safe lookup for an arbitrary string key with explicit `defaultValue`.
    public static func string(
        forKey key: String,
        defaultValue: String,
        locale: Locale? = nil,
        bundle: Bundle = GoatL10n.resourceBundle,
        tableName: String? = nil
    ) -> String {
        let effectiveLocale = locale ?? activeLocale
        let resolved = lookupInBundle(
            forKey: key,
            locale: effectiveLocale,
            bundle: bundle,
            tableName: tableName
        )
        let trimmed = resolved.trimmingCharacters(in: .whitespacesAndNewlines)
        if resolved == missingKeySentinel || trimmed.isEmpty || (resolved == key && key != defaultValue) {
            let trimmedDefault = defaultValue.trimmingCharacters(in: .whitespacesAndNewlines)
            return trimmedDefault.isEmpty ? key : defaultValue
        }
        return resolved
    }

    private static func lookupInBundle(
        forKey key: String,
        locale: Locale,
        bundle: Bundle,
        tableName: String?
    ) -> String {
        if let lprojBundle = localizedSubbundle(in: bundle, for: locale) {
            let candidate = lprojBundle.localizedString(forKey: key, value: missingKeySentinel, table: tableName)
            if candidate != missingKeySentinel {
                return candidate
            }
        }
        let table = tableName ?? "Localizable"
        if bundle.url(forResource: table, withExtension: "loctable") != nil {
            let resource = LocalizedStringResource(
                String.LocalizationValue(stringLiteral: key),
                table: tableName,
                locale: locale,
                bundle: .atURL(bundle.bundleURL)
            )
            return String(localized: resource)
        }
        return bundle.localizedString(forKey: key, value: missingKeySentinel, table: tableName)
    }

    private static func localizedSubbundle(in bundle: Bundle, for locale: Locale) -> Bundle? {
        let normalizedID = locale.identifier.replacingOccurrences(of: "_", with: "-")
        let languageCode = locale.language.languageCode?.identifier
        let supported = GoatSupportedLocale.resolve(from: locale).rawValue
        var candidates: [String] = []
        for raw in [normalizedID, languageCode, supported] {
            guard let raw, !raw.isEmpty, !candidates.contains(raw) else { continue }
            candidates.append(raw)
        }
        for candidate in candidates {
            let cacheKey = "\(bundle.bundlePath)|\(candidate)"
            if let cached = lprojBundleCache.withLock({ $0[cacheKey] }) {
                return cached
            }
            if let path = bundle.path(forResource: candidate, ofType: "lproj"),
               let subbundle = Bundle(path: path) {
                lprojBundleCache.withLock { $0[cacheKey] = subbundle }
                return subbundle
            }
        }
        return nil
    }

    /// Formats a localized string key with `CVarArg` arguments using the target `locale`.
    public static func format(
        _ key: GoatL10nKey,
        locale: Locale? = nil,
        bundle: Bundle = GoatL10n.resourceBundle,
        tableName: String? = nil,
        _ arguments: any CVarArg...
    ) -> String {
        let effectiveLocale = locale ?? activeLocale
        let template = string(key, locale: effectiveLocale, bundle: bundle, tableName: tableName)
        return String(format: template, locale: effectiveLocale, arguments: arguments)
    }

    /// SwiftUI `LocalizedStringKey` bridge for `Text(...)` surfaces.
    public static func localizedStringKey(_ key: GoatL10nKey) -> LocalizedStringKey {
        LocalizedStringKey(key.rawValue)
    }

    // MARK: - Locale-Aware Korean Typography (DESIGN.md: >= 600 bold/emphasis, tracking 0, >= 12pt floor)

    /// Returns `true` when `locale` uses Korean (`ko`, `ko-KR`, `ko_KR`, etc.).
    public static func isKoreanLocale(_ locale: Locale = GoatL10n.activeLocale) -> Bool {
        GoatSupportedLocale.resolve(from: locale).isKorean
    }

    /// Resolves the effective typography locale: honors explicit `@Environment(\.locale)` overrides,
    /// and otherwise falls back to `activeLocale` so sheets/popovers never bypass in-app language selection.
    public static func effectiveTypographyLocale(
        environmentLocale: Locale,
        activeLocale: Locale = GoatL10n.activeLocale,
        systemLocale: Locale = .autoupdatingCurrent
    ) -> Locale {
        if environmentLocale.identifier != systemLocale.identifier {
            return environmentLocale
        }
        return activeLocale
    }

    /// Clamps any reading font size to the `DESIGN.md` `12pt` hard floor (`FE-TYPO-FLOOR-01`, `INV-07`).
    public static func clampedFontSize(_ size: CGFloat) -> CGFloat {
        guard size.isFinite else { return minimumReadableFontSize }
        return max(size, minimumReadableFontSize)
    }

    /// Resolves font weight per `DESIGN.md`:
    /// - Restricts UI weights to `400` (`.regular`), `500` (`.medium`), and `600` (`.semibold`).
    /// - Promotes Korean emphasis/medium/bold weights to `.semibold` (`>= 600`) so Hangul strokes never wash out.
    public static func fontWeight(
        for baseWeight: Font.Weight,
        locale: Locale = GoatL10n.activeLocale
    ) -> Font.Weight {
        let isKorean = isKoreanLocale(locale)
        switch baseWeight {
        case .ultraLight, .thin, .light, .regular:
            return .regular
        case .medium:
            return isKorean ? .semibold : .medium
        case .semibold, .bold, .heavy, .black:
            return .semibold
        default:
            return isKorean ? .semibold : .regular
        }
    }

    /// Numeric CSS-equivalent weight (`400`, `500`, or `600`) matching `fontWeight(for:locale:)`.
    /// Guaranteed `>= 600` for Korean bold/emphasis weights per `DESIGN.md`.
    public static func numericFontWeight(
        for baseWeight: Font.Weight,
        locale: Locale = GoatL10n.activeLocale
    ) -> Int {
        switch fontWeight(for: baseWeight, locale: locale) {
        case .regular:
            return 400
        case .medium:
            return 500
        default:
            return 600
        }
    }

    /// Preferred emphasis weight for interactive titles, chrome breadcrumbs, and active rows:
    /// `.semibold` (`600`) in Korean, `.medium` (`500`) in non-Korean locales (`DESIGN.md` §399).
    public static func emphasisWeight(for locale: Locale = GoatL10n.activeLocale) -> Font.Weight {
        fontWeight(for: .medium, locale: locale)
    }

    /// Preferred bold/heading weight (`600` / `.semibold`, guaranteed `>= 600` for Korean).
    public static func boldWeight(for locale: Locale = GoatL10n.activeLocale) -> Font.Weight {
        fontWeight(for: .semibold, locale: locale)
    }

    /// Returns `0` tracking for Korean body copy (`DESIGN.md` §394 `letter-spacing: 0`) and `baseTracking` otherwise.
    public static func tracking(
        for baseTracking: CGFloat = 0,
        locale: Locale = GoatL10n.activeLocale
    ) -> CGFloat {
        guard baseTracking.isFinite else { return 0 }
        return isKoreanLocale(locale) ? 0 : baseTracking
    }

    /// Builds a locale-aware system font obeying both the `12pt` hard floor and Korean `>= 600` weight rule.
    public static func font(
        size: CGFloat,
        weight: Font.Weight = .regular,
        design: Font.Design = .default,
        locale: Locale = GoatL10n.activeLocale
    ) -> Font {
        Font.system(
            size: clampedFontSize(size),
            weight: fontWeight(for: weight, locale: locale),
            design: design
        )
    }
}

private struct GoatLocalizedFontModifier: ViewModifier {
    @Environment(\.locale) private var locale

    let size: CGFloat
    let weight: Font.Weight
    let design: Font.Design
    let baseTracking: CGFloat

    func body(content: Content) -> some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        content
            .font(GoatL10n.font(size: size, weight: weight, design: design, locale: effectiveLocale))
            .tracking(GoatL10n.tracking(for: baseTracking, locale: effectiveLocale))
    }
}

public extension View {
    /// Applies a `DESIGN.md`-compliant localized font with `>= 12pt` floor, Korean `>= 600` emphasis,
    /// and zero tracking on Korean copy.
    func goatLocalizedFont(
        size: CGFloat,
        weight: Font.Weight = .regular,
        design: Font.Design = .default,
        tracking: CGFloat = 0
    ) -> some View {
        modifier(
            GoatLocalizedFontModifier(
                size: size,
                weight: weight,
                design: design,
                baseTracking: tracking
            )
        )
    }
}
