import SwiftUI

/// Host-synced favorite models section mounted in Settings (PR `#6344`).
public struct SettingsModelFavoritesSection: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Bindable private var model: SettingsModelFavoritesViewModel

    public init(model: SettingsModelFavoritesViewModel) {
        self.model = model
    }

    public var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        if let snapshot = model.snapshot {
            Section {
                if let error = model.errorMessage {
                    Text(localizedError(error, locale: effectiveLocale))
                        .font(.footnote)
                        .foregroundStyle(palette.danger.color)
                        .listRowBackground(palette.card.color)
                }
                if !snapshot.canWrite {
                    Text(SettingsModelFavoritesCopy.readOnlyNotice(locale: effectiveLocale))
                        .font(.footnote)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .listRowBackground(palette.card.color)
                }
                if model.displayOptions.isEmpty {
                    Text(SettingsModelFavoritesCopy.emptyText(locale: effectiveLocale))
                        .font(.subheadline)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .listRowBackground(palette.card.color)
                } else {
                    ForEach(model.displayOptions) { option in
                        let starred = model.isFavorite(provider: option.provider, model: option.model)
                        Button {
                            Task { await model.toggleFavorite(provider: option.provider, model: option.model) }
                        } label: {
                            HStack(spacing: 12) {
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(option.displayName)
                                        .font(.body)
                                        .foregroundStyle(palette.foreground.color)
                                    Text(option.providerLabel)
                                        .font(.caption)
                                        .foregroundStyle(palette.foregroundMuted.color)
                                }
                                Spacer()
                                Image(systemName: starred ? "star.fill" : "star")
                                    .foregroundStyle(starred ? palette.primary.color : palette.iconMuted.color)
                                    .accessibilityLabel(
                                        starred
                                            ? SettingsL10n.pair(en: "Starred", ko: "즐겨찾기됨", locale: effectiveLocale)
                                            : SettingsL10n.pair(en: "Not starred", ko: "즐겨찾기 해제됨", locale: effectiveLocale)
                                    )
                            }
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .disabled(!snapshot.canWrite || model.isSaving)
                        .opacity(!snapshot.canWrite || model.isSaving ? 0.5 : 1)
                        .listRowBackground(palette.card.color)
                    }
                }
            } header: {
                Text(SettingsModelFavoritesCopy.sectionTitle(locale: effectiveLocale))
            } footer: {
                Text(SettingsModelFavoritesCopy.footer(locale: effectiveLocale))
            }
        }
    }

    private func localizedError(_ error: String, locale: Locale) -> String {
        switch error {
        case "Too many favorite model changes in a single request.":
            return GoatL10n.sourceText("Too many favorite model changes in a single request.", locale: locale)
        case "You can star at most \(HostModelFavorite.maxCount) favorite models.":
            return GoatL10n.sourceText("You can star at most \(HostModelFavorite.maxCount) favorite models.", locale: locale)
        case "No connected computer is available.":
            return GoatL10n.sourceText("No connected computer is available.", locale: locale)
        default:
            return error
        }
    }
}
