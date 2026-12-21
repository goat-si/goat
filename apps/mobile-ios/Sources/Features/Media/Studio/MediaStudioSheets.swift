import Foundation
import SwiftUI

/// Picker sheet for Media Studio generation options (`MobileMediaOptionsSheet.tsx`).
public struct MediaStudioOptionsSheet: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Bindable private var viewModel: MediaStudioViewModel
    public let option: MediaStudioOptionKind
    public let onClose: () -> Void

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    public init(
        viewModel: MediaStudioViewModel,
        option: MediaStudioOptionKind,
        onClose: @escaping () -> Void
    ) {
        self._viewModel = Bindable(viewModel)
        self.option = option
        self.onClose = onClose
    }

    public var body: some View {
        MediaStudioSheetContainer(title: MediaL10n.optionTitle(option, locale: effectiveLocale), onClose: onClose) {
            switch option {
            case .model: modelPickerContent
            case .mode: modePickerContent
            case .ratio: ratioPickerContent
            case .resolution: resolutionPickerContent
            case .duration: durationPickerContent
            case .count: countPickerContent
            }
        }
    }

    private var modelPickerContent: some View {
        let groups = MediaStudioLogic.groupModelsByRoute(viewModel.configuredModels)
        let activeId = viewModel.resolvedModel?.id
        return VStack(alignment: .leading, spacing: 12) {
            if groups.isEmpty {
                Text(MediaL10n.noEnabledModels(locale: effectiveLocale))
                    .font(GoatTokens.Typography.body)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.vertical, 8)
            } else {
                ForEach(groups) { group in
                    VStack(alignment: .leading, spacing: 8) {
                        Text(MediaL10n.routeGroupTitle(group.routeKind, locale: effectiveLocale))
                            .font(GoatTokens.Typography.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .padding(.horizontal, 4)
                        ForEach(group.models) { model in
                            let selected = model.id == activeId
                            optionRow(
                                title: model.displayName,
                                trailingLabel: group.shortLabel,
                                selected: selected
                            ) {
                                viewModel.draft.provider = model.provider
                                viewModel.draft.modelId = model.modelId
                                viewModel.draft.resolution = nil
                                viewModel.draft.durationSeconds = nil
                                onClose()
                            }
                        }
                    }
                }
            }
        }
    }

    private var modePickerContent: some View {
        VStack(alignment: .leading, spacing: 8) {
            ForEach(MediaStudioMode.allCases) { mode in
                optionRow(title: MediaL10n.modeLabel(mode, locale: effectiveLocale), selected: mode == viewModel.draft.mode) {
                    viewModel.draft = MediaStudioLogic.withMode(draft: viewModel.draft, mode: mode)
                    onClose()
                }
            }
        }
    }

    private var ratioPickerContent: some View {
        let active = viewModel.activeRatio
        let columns = [GridItem(.adaptive(minimum: 140), spacing: 8)]
        return LazyVGrid(columns: columns, spacing: 8) {
            ForEach(viewModel.availableRatios, id: \.self) { ratio in
                let selected = ratio == active
                let subtitle = MediaL10n.ratioDescriptor(ratio, locale: effectiveLocale)
                let glyphSize = MediaStudioLogic.ratioGlyphSize(ratio, size: 16)
                Button {
                    viewModel.draft.aspectRatio = ratio
                    onClose()
                } label: {
                    HStack(spacing: 10) {
                        RoundedRectangle(cornerRadius: 2, style: .continuous)
                            .stroke(palette.foregroundMuted.color, lineWidth: 1)
                            .frame(width: glyphSize.width, height: glyphSize.height)
                            .frame(width: 18, height: 18)
                            .accessibilityHidden(true)
                        VStack(alignment: .leading, spacing: 2) {
                            Text(ratio)
                                .font(GoatTokens.Typography.body)
                                .foregroundStyle(palette.foreground.color)
                                .goatTabularDigits()
                            if let subtitle {
                                Text(subtitle)
                                    .font(GoatTokens.Typography.caption)
                                    .foregroundStyle(palette.foregroundMuted.color)
                            }
                        }
                        Spacer(minLength: 0)
                    }
                    .padding(12)
                    .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
                    .background(palette.card.color)
                    .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                    .overlay(
                        RoundedRectangle(cornerRadius: 12, style: .continuous)
                            .strokeBorder(
                                selected ? palette.foreground.color : palette.border.color,
                                lineWidth: GoatTokens.Layout.borderWidth
                            )
                    )
                }
                .buttonStyle(.plain)
                .accessibilityLabel(ratio)
                .accessibilityHint(subtitle ?? "")
                .accessibilityAddTraits(selected ? .isSelected : [])
            }
        }
    }

    private var resolutionPickerContent: some View {
        let resolutions = viewModel.resolvedModel?.resolutions ?? []
        let active = viewModel.activeResolution
        return VStack(alignment: .leading, spacing: 8) {
            ForEach(resolutions, id: \.self) { value in
                optionRow(title: value, tabular: true, selected: value == active) {
                    viewModel.draft.resolution = value
                    onClose()
                }
            }
        }
    }

    private var durationPickerContent: some View {
        let durations = viewModel.resolvedModel?.durationsSeconds ?? []
        let active = viewModel.activeDurationSeconds
        return VStack(alignment: .leading, spacing: 8) {
            ForEach(durations, id: \.self) { seconds in
                optionRow(title: MediaL10n.seconds(seconds, locale: effectiveLocale), tabular: true, selected: seconds == active) {
                    viewModel.draft.durationSeconds = seconds
                    onClose()
                }
            }
        }
    }

    private var countPickerContent: some View {
        VStack(alignment: .leading, spacing: 8) {
            ForEach(Array(1...MediaStudioDraft.maxCount), id: \.self) { count in
                optionRow(title: "×\(count)", tabular: true, selected: count == viewModel.draft.count) {
                    viewModel.draft.count = count
                    onClose()
                }
            }
        }
    }

    private func optionRow(
        title: String,
        trailingLabel: String? = nil,
        tabular: Bool = false,
        selected: Bool,
        action: @escaping () -> Void
    ) -> some View {
        Button(action: action) {
            HStack(spacing: 10) {
                Text(title)
                    .font(GoatTokens.Typography.body)
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(1)
                    .modifier(TabularDigitsModifier(enabled: tabular))
                Spacer(minLength: 8)
                if let trailingLabel {
                    Text(trailingLabel)
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
                if selected {
                    Image(systemName: "checkmark")
                        .font(.system(size: 13, weight: .semibold))
                        .foregroundStyle(palette.icon.color)
                        .accessibilityHidden(true)
                }
            }
            .padding(12)
            .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
            .background(palette.card.color)
            .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
            .overlay(
                RoundedRectangle(cornerRadius: 12, style: .continuous)
                    .strokeBorder(
                        selected ? palette.foreground.color : palette.border.color,
                        lineWidth: GoatTokens.Layout.borderWidth
                    )
            )
        }
        .buttonStyle(.plain)
        .accessibilityLabel(title)
        .accessibilityAddTraits(selected ? .isSelected : [])
    }
}

/// Providers enable/disable and BYOK API key management sheet (`MobileMediaProvidersSheet.tsx`).
public struct MediaStudioProvidersSheet: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Bindable private var viewModel: MediaStudioViewModel
    public let onClose: () -> Void

    @State private var draftKeys: [String: String] = [:]

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    public init(
        viewModel: MediaStudioViewModel,
        onClose: @escaping () -> Void
    ) {
        self._viewModel = Bindable(viewModel)
        self.onClose = onClose
    }

    public var body: some View {
        let providers = viewModel.capabilities?.providers ?? []
        let localProviders = providers.filter { $0.routeKind == .byosCli }
        let byokProviders = providers.filter { $0.routeKind == .byok }

        MediaStudioSheetContainer(title: MediaL10n.providers(locale: effectiveLocale), onClose: onClose) {
            VStack(alignment: .leading, spacing: 12) {
                Text(MediaL10n.providersHint(locale: effectiveLocale))
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)

                if let error = viewModel.providerErrorMessage {
                    Text(error)
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foreground.color)
                        .padding(.horizontal, 12)
                        .padding(.vertical, 10)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(palette.card.color)
                        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                        .overlay(
                            RoundedRectangle(cornerRadius: 12, style: .continuous)
                                .strokeBorder(palette.danger.color.opacity(0.6), lineWidth: GoatTokens.Layout.borderWidth)
                        )
                }

                if localProviders.isEmpty && byokProviders.isEmpty {
                    Text(MediaL10n.noProvidersAvailable(locale: effectiveLocale))
                        .font(GoatTokens.Typography.body)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .multilineTextAlignment(.center)
                        .frame(maxWidth: .infinity)
                        .padding(.vertical, 20)
                }

                if !localProviders.isEmpty {
                    providerSection(title: MediaL10n.sectionSubscriptionLocal(locale: effectiveLocale), providers: localProviders)
                }
                if !byokProviders.isEmpty {
                    providerSection(title: MediaL10n.sectionApiKeys(locale: effectiveLocale), providers: byokProviders)
                }
            }
        }
    }

    private func providerSection(title: String, providers: [MediaProviderStatus]) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(title)
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foregroundMuted.color)
                .padding(.horizontal, 4)
            ForEach(providers) { provider in
                providerCard(provider)
            }
        }
    }

    private func providerCard(_ provider: MediaProviderStatus) -> some View {
        let isBusy = viewModel.busyProviderId == provider.provider
        let keyBinding = Binding<String>(
            get: { draftKeys[provider.provider] ?? "" },
            set: { draftKeys[provider.provider] = $0 }
        )
        let isKeyEmpty = (draftKeys[provider.provider] ?? "")
            .trimmingCharacters(in: .whitespacesAndNewlines)
            .isEmpty

        return VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 10) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(provider.displayName)
                        .font(GoatTokens.Typography.body)
                        .foregroundStyle(palette.foreground.color)
                    Text(MediaL10n.providerStatusLabel(provider, locale: effectiveLocale))
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
                Spacer(minLength: 8)
                Toggle(
                    isOn: Binding(
                        get: { provider.enabled },
                        set: { next in Task { await viewModel.toggleProvider(provider.provider, enabled: next) } }
                    )
                ) { EmptyView() }
                .labelsHidden()
                .tint(palette.primary.color)
                .disabled(isBusy)
                .accessibilityLabel(provider.displayName)
            }

            if provider.routeKind == .byok {
                HStack(spacing: 8) {
                    SecureField(
                        provider.hasStoredKey
                            ? MediaL10n.replaceKey(locale: effectiveLocale)
                            : MediaL10n.enterApiKey(locale: effectiveLocale),
                        text: keyBinding
                    )
                        .textFieldStyle(.plain)
                        #if os(iOS)
                        .textInputAutocapitalization(.never)
                        #endif
                        .autocorrectionDisabled(true)
                        .disabled(isBusy)
                        .font(GoatTokens.Typography.body)
                        .foregroundStyle(palette.foreground.color)
                        .padding(.horizontal, 10)
                        .padding(.vertical, 9)
                        .background(palette.groupedCard.color)
                        .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
                        .overlay(
                            RoundedRectangle(cornerRadius: 8, style: .continuous)
                                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                        )
                        .accessibilityLabel(MediaL10n.providerApiKeyLabel(provider.displayName, locale: effectiveLocale))

                    keyActionButton(title: MediaL10n.save(locale: effectiveLocale), disabled: isBusy || isKeyEmpty) {
                        let candidate = draftKeys[provider.provider] ?? ""
                        Task {
                            if await viewModel.saveProviderKey(provider.provider, apiKey: candidate) {
                                draftKeys[provider.provider] = ""
                            }
                        }
                    }

                    if provider.hasStoredKey {
                        keyActionButton(title: MediaL10n.remove(locale: effectiveLocale), disabled: isBusy) {
                            Task { await viewModel.deleteProviderKey(provider.provider) }
                        }
                    }
                }
            }
        }
        .padding(12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(palette.card.color)
        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
    }

    private func keyActionButton(title: String, disabled: Bool, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Text(title)
                .font(GoatTokens.Typography.badge)
                .foregroundStyle(palette.foreground.color)
                .padding(.horizontal, 12)
                .frame(minHeight: 38)
                .background(palette.groupedCard.color)
                .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
                .overlay(
                    RoundedRectangle(cornerRadius: 8, style: .continuous)
                        .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                )
        }
        .buttonStyle(.plain)
        .disabled(disabled)
        .opacity(disabled ? 0.4 : 1.0)
    }
}

private struct MediaStudioSheetContainer<Content: View>: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let title: String
    let onClose: () -> Void
    @ViewBuilder let content: () -> Content

    var body: some View {
        NavigationStack {
            ScrollView {
                content()
                    .padding(GoatTokens.Layout.screenHorizontalPadding)
            }
            .background(palette.sheet.color)
            .navigationTitle(title)
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                #if os(iOS)
                ToolbarItem(placement: .topBarTrailing) { closeButton }
                #else
                ToolbarItem(placement: .confirmationAction) { closeButton }
                #endif
            }
        }
        .presentationDragIndicator(.visible)
    }

    private var closeButton: some View {
        Button(action: onClose) {
            Image(systemName: "xmark")
                .font(.system(size: 14, weight: .semibold))
                .foregroundStyle(palette.icon.color)
                .goatMinTouchTarget()
        }
        .buttonStyle(.plain)
        .accessibilityLabel(MediaL10n.close(locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
    }
}

private struct TabularDigitsModifier: ViewModifier {
    let enabled: Bool

    @ViewBuilder
    func body(content: Content) -> some View {
        if enabled {
            content.goatTabularDigits()
        } else {
            content
        }
    }
}
