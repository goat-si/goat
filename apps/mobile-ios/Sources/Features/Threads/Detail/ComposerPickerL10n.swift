import Foundation

/// Text of the model list. English is the catalog key; the Korean here is only the fallback for a missing entry.
enum ComposerPickerL10n {
    static func title(_ locale: Locale? = nil) -> String { GoatL10n.sourceText("Model & reasoning", ko: "모델 및 추론", locale: locale) }
    static func backToReasoning(_ locale: Locale? = nil) -> String { GoatL10n.sourceText("Back to reasoning", ko: "추론으로 돌아가기", locale: locale) }
    static func close(_ locale: Locale? = nil) -> String { GoatL10n.sourceText("Close", ko: "닫기", locale: locale) }
    static func favorites(_ locale: Locale? = nil) -> String { GoatL10n.sourceText("Favorites", ko: "즐겨찾기", locale: locale) }

    static func search(_ provider: String?, _ locale: Locale? = nil) -> String {
        guard let provider else { return GoatL10n.sourceText("Search all models", ko: "모든 모델 검색", locale: locale) }
        return GoatL10n.sourceText("Search \(provider) models", ko: "\(provider) 모델 검색", locale: locale)
    }

    static func clearSearch(_ locale: Locale? = nil) -> String { GoatL10n.sourceText("Clear model search", ko: "모델 검색 지우기", locale: locale) }
    static func noModels(_ locale: Locale? = nil) -> String { GoatL10n.sourceText("No available models", ko: "사용할 수 있는 모델 없음", locale: locale) }
    static func noFavoriteModels(_ locale: Locale? = nil) -> String { GoatL10n.sourceText("No favorite models", ko: "즐겨찾는 모델 없음", locale: locale) }
    static func noMatchingModels(_ locale: Locale? = nil) -> String { GoatL10n.sourceText("No matching models", ko: "일치하는 모델 없음", locale: locale) }
    static func filterModels(_ locale: Locale? = nil) -> String { GoatL10n.sourceText("Filter models", ko: "모델 필터", locale: locale) }
    static func modelFilters(_ locale: Locale? = nil) -> String { GoatL10n.sourceText("Model filters", ko: "모델 필터", locale: locale) }
    static func showLegacy(_ locale: Locale? = nil) -> String { GoatL10n.sourceText("Show legacy models", ko: "이전 모델 표시", locale: locale) }
    static func manageHidden(_ locale: Locale? = nil) -> String { GoatL10n.sourceText("Manage hidden models", ko: "숨긴 모델 관리", locale: locale) }
    static func defaultTag(_ locale: Locale? = nil) -> String { GoatL10n.sourceText("Default", ko: "기본", locale: locale) }
    static func mode(_ locale: Locale? = nil) -> String { GoatL10n.sourceText("Mode", ko: "모드", locale: locale) }
    static func runtime(_ locale: Locale? = nil) -> String { GoatL10n.sourceText("Runtime", ko: "실행 권한", locale: locale) }
    static func options(_ locale: Locale? = nil) -> String { GoatL10n.sourceText("Options", ko: "옵션", locale: locale) }
    static func speed(_ level: String, _ locale: Locale? = nil) -> String { GoatL10n.sourceText("Speed, \(level)", ko: "속도, \(level)", locale: locale) }
    static func changeModel(_ current: String, _ locale: Locale? = nil) -> String {
        GoatL10n.sourceText("Change model, current \(current)", ko: "모델 변경, 현재 \(current)", locale: locale)
    }
    static func legacyTag(_ locale: Locale? = nil) -> String { GoatL10n.sourceText("Legacy", ko: "이전 버전", locale: locale) }
    static func hiddenTag(_ locale: Locale? = nil) -> String { GoatL10n.sourceText("Hidden", ko: "숨겨짐", locale: locale) }
    static func unavailableTag(_ locale: Locale? = nil) -> String { GoatL10n.sourceText("Unavailable", ko: "사용할 수 없음", locale: locale) }
    static func account(_ name: String, _ locale: Locale? = nil) -> String { GoatL10n.sourceText("Account \(name)", ko: "계정 \(name)", locale: locale) }
    static func sourceMenuLabel(provider: String, _ locale: Locale? = nil) -> String {
        GoatL10n.sourceText("\(provider) model sources", ko: "\(provider) 모델 소스", locale: locale)
    }
    static func sourceSwitchAccessibility(provider: String, source: String, _ locale: Locale? = nil) -> String {
        GoatL10n.sourceText("\(provider) source: \(source)", ko: "\(provider) 소스: \(source)", locale: locale)
    }
    static func percentLeft(_ percent: Int, _ locale: Locale? = nil) -> String {
        GoatL10n.sourceText("\("\(percent)%") left", ko: "\(percent)% 남음", locale: locale)
    }

    static func toggleHidden(_ model: String, isHidden: Bool, _ locale: Locale? = nil) -> String {
        isHidden
            ? GoatL10n.sourceText("Show model: \(model)", ko: "모델 표시: \(model)", locale: locale)
            : GoatL10n.sourceText("Hide model: \(model)", ko: "모델 숨기기: \(model)", locale: locale)
    }

    static func toggleFavorite(_ model: String, isFavorite: Bool, _ locale: Locale? = nil) -> String {
        isFavorite
            ? GoatL10n.sourceText("Remove from favorites: \(model)", ko: "즐겨찾기에서 제거: \(model)", locale: locale)
            : GoatL10n.sourceText("Add to favorites: \(model)", ko: "즐겨찾기에 추가: \(model)", locale: locale)
    }

    // MARK: - Names the computer sends

    /// Efforts, speeds and options arrive in English, and the picker compares them in English. They are translated where they
    /// are drawn. A name that is not one of these stays as it came.
    private static let hostLabels: [String: String] = Dictionary(uniqueKeysWithValues: [
        "None", "Minimal", "Low", "Medium", "High", "Extra High", "Max", "Med", "Extra", "Min", "Standard", "Fast", "Ultrafast",
        "Default", "Persistent", "On", "Off", "Auto", "Supervised", "Auto-accept edits", "Full access", "Read-only",
        "Reasoning effort", "Thinking mode", "Fast mode", "Context window",
    ].map { ($0.lowercased(), $0) })

    static func hostLabel(_ label: String, _ locale: Locale? = nil) -> String {
        guard GoatSupportedLocale.resolve(from: locale ?? GoatL10n.activeLocale) != .en,
              let name = hostLabels[label.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()] else { return label }
        return GoatL10n.sourceText(GoatL10nSourceText(stringLiteral: name), locale: locale)
    }

    static func options(_ summary: String, _ locale: Locale? = nil) -> String { GoatL10n.sourceText("Options, \(summary)", locale: locale) }
    static func runtime(_ mode: String, _ locale: Locale? = nil) -> String { GoatL10n.sourceText("Runtime, \(mode)", locale: locale) }

    // MARK: - Compact model capability labels

    static func capImage(_ locale: Locale? = nil) -> String { GoatL10n.sourceText("Img", ko: "이미지", locale: locale) }
    static func capVideo(_ locale: Locale? = nil) -> String { GoatL10n.sourceText("Vid", ko: "동영상", locale: locale) }
    static func capAudio(_ locale: Locale? = nil) -> String { GoatL10n.sourceText("Aud", ko: "오디오", locale: locale) }
    static func capPdf(_ locale: Locale? = nil) -> String { GoatL10n.sourceText("PDF", ko: "PDF", locale: locale) }
    static func capReasoning(_ locale: Locale? = nil) -> String { GoatL10n.sourceText("Reason", ko: "추론", locale: locale) }
    static func capFast(_ locale: Locale? = nil) -> String { GoatL10n.sourceText("Fast", ko: "빠름", locale: locale) }
    static func capWebSearch(_ locale: Locale? = nil) -> String { GoatL10n.sourceText("Web", ko: "웹", locale: locale) }
    static func capMultiAgent(_ locale: Locale? = nil) -> String { GoatL10n.sourceText("Multi", ko: "멀티", locale: locale) }
    static func capMaxOutput(_ tokens: String, _ locale: Locale? = nil) -> String {
        GoatL10n.sourceText("\(tokens) out", ko: "출력 \(tokens)", locale: locale)
    }
    static func capRetiring(_ locale: Locale? = nil) -> String { GoatL10n.sourceText("Retiring", ko: "종료 예정", locale: locale) }
    static func capRetiringUpgrade(_ target: String, _ locale: Locale? = nil) -> String {
        GoatL10n.sourceText("Retiring · \(target)", ko: "종료 예정 · \(target)", locale: locale)
    }
    static func capUpgrade(_ target: String, _ locale: Locale? = nil) -> String {
        GoatL10n.sourceText("Upgrade · \(target)", ko: "업그레이드 · \(target)", locale: locale)
    }
}
