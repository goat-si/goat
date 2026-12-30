import SwiftUI

/// Recessed Precision BYOK Live Voice provider & key management UI (`#6862` parity).
public struct LiveVoiceByokSettingsView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    private var language: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }
    @State private var callService = LiveVoiceCallServiceStore.shared
    @Bindable public var viewModel: LiveVoiceByokViewModel

    public init(viewModel: LiveVoiceByokViewModel) {
        self.viewModel = viewModel
    }

    public var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 16) {
                if let error = viewModel.loadErrorMessage {
                    Text(error)
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.danger.color)
                        .padding(GoatTokens.Layout.cardPadding)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .goatCardStyle(palette, radius: GoatTokens.Radius.card)
                }

                callServiceSection
                hearingSection
                speakingSection
                providersSection
            }
            .padding(GoatTokens.Layout.screenHorizontalPadding)
        }
        .background(palette.screen.color.ignoresSafeArea())
        .navigationTitle(GoatL10n.sourceText("Live Voice Providers", locale: language))
        .task { await viewModel.load() }
        .onDisappear { viewModel.clearAllDraftSecrets() }
    }

    private var callServiceSection: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(LiveVoiceCallServiceL10n.string(.title, language))
                .font(GoatTokens.Typography.sectionTitle)
                .foregroundStyle(palette.foreground.color)
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 8) {
                    ForEach(LiveVoiceCallService.allCases) { option in
                        choiceChip(label: option.title(language), selected: callService.service == option, disabled: false) {
                            callService.service = option
                        }
                    }
                }
            }
            Text(LiveVoiceCallServiceL10n.string(.hint, language))
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foregroundMuted.color)
                .fixedSize(horizontal: false, vertical: true)
        }
        .padding(GoatTokens.Layout.cardPadding)
        .goatCardStyle(palette, radius: GoatTokens.Radius.card)
    }

    private var hearingSection: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(GoatL10n.sourceText("Hearing (Speech-to-Text)", locale: language))
                .font(GoatTokens.Typography.sectionTitle)
                .foregroundStyle(palette.foreground.color)
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 8) {
                    ForEach(LiveVoiceHearingProvider.allCases) { option in
                        choiceChip(
                            label: option.displayName,
                            selected: viewModel.settings.hearingProvider == option,
                            disabled: !viewModel.canChangeSettings || !viewModel.isHearingProviderReady(option)
                        ) { Task { await viewModel.selectHearingProvider(option) } }
                    }
                }
            }
        }
        .padding(GoatTokens.Layout.cardPadding)
        .goatCardStyle(palette, radius: GoatTokens.Radius.card)
    }

    private var speakingSection: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(GoatL10n.sourceText("Speaking (Text-to-Speech)", locale: language))
                .font(GoatTokens.Typography.sectionTitle)
                .foregroundStyle(palette.foreground.color)
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 8) {
                    ForEach(LiveVoiceSpeakingProvider.allCases) { option in
                        choiceChip(
                            label: option.displayName,
                            selected: viewModel.settings.speakingProvider == option,
                            disabled: !viewModel.canChangeSettings || !viewModel.isSpeakingProviderReady(option)
                        ) { Task { await viewModel.selectSpeakingProvider(option) } }
                    }
                }
            }
        }
        .padding(GoatTokens.Layout.cardPadding)
        .goatCardStyle(palette, radius: GoatTokens.Radius.card)
    }

    private var providersSection: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text(GoatL10n.sourceText("Provider API Keys (Host Vault Only)", locale: language))
                .font(GoatTokens.Typography.sectionTitle)
                .foregroundStyle(palette.foreground.color)
            Text(GoatL10n.sourceText("Keys are sent write-only over encrypted Pen 2 transport to your computer's secrets vault and are never stored on this device.", locale: language))
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foregroundMuted.color)
            ForEach(viewModel.providers) { providerCard($0) }
        }
    }

    private func providerCard(_ entry: LiveVoiceProviderStatus) -> some View {
        let isEditing = viewModel.isEditingKey(for: entry.provider)
        let voices = viewModel.voices(for: entry)
        let activeVoice = viewModel.selectedVoiceID(for: entry)

        return VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 10) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(entry.label).font(GoatTokens.Typography.rowTitle).foregroundStyle(palette.foreground.color)
                    Text(entry.keySource.statusDescription).font(GoatTokens.Typography.caption).foregroundStyle(palette.foregroundMuted.color)
                }
                .frame(maxWidth: .infinity, alignment: .leading)

                if !isEditing {
                    Button(GoatL10n.sourceText(entry.hasStoredKey ? "Replace key" : "Add key", locale: language)) { viewModel.beginEditingKey(for: entry.provider) }
                        .font(GoatTokens.Typography.pill)
                        .foregroundStyle(palette.foreground.color)
                        .padding(.horizontal, 12)
                        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                        .background(palette.groupedCard.color)
                        .clipShape(Capsule())
                        .buttonStyle(.plain)
                        .disabled(viewModel.isBusy)

                    if entry.hasStoredKey {
                        Button(GoatL10n.sourceText("Remove", locale: language)) { Task { await viewModel.removeKey(for: entry.provider) } }
                            .font(GoatTokens.Typography.pill)
                            .foregroundStyle(palette.danger.color)
                            .frame(minWidth: GoatTokens.Layout.minTouchTarget, minHeight: GoatTokens.Layout.minTouchTarget)
                            .buttonStyle(.plain)
                            .disabled(viewModel.isBusy)
                    }
                }
            }

            if isEditing {
                let draftBinding = Binding<String>(
                    get: { viewModel.draftKey(for: entry.provider) },
                    set: { viewModel.updateDraftKey($0, for: entry.provider) }
                )
                SecureField(GoatL10n.sourceText("Enter API key", locale: language), text: draftBinding)
                    .textContentType(.password)
                    .autocorrectionDisabled()
                    .font(GoatTokens.Typography.body)
                    .foregroundStyle(palette.foreground.color)
                    .padding(.horizontal, 12)
                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                    .background(palette.screen.color)
                    .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                    .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).stroke(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth))
                    .accessibilityLabel(GoatL10n.sourceText("\(entry.label) API key", locale: language))

                HStack(spacing: 10) {
                    Button(GoatL10n.sourceText("Save key", locale: language)) { Task { _ = await viewModel.saveKey(for: entry.provider) } }
                        .font(GoatTokens.Typography.pill)
                        .foregroundStyle(palette.primaryForeground.color)
                        .padding(.horizontal, 16)
                        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                        .background(palette.primary.color)
                        .clipShape(Capsule())
                        .buttonStyle(.plain)
                        .disabled(viewModel.isBusy)

                    Button(GoatL10n.sourceText("Cancel", locale: language)) { viewModel.cancelEditingKey(for: entry.provider) }
                        .font(GoatTokens.Typography.pill)
                        .foregroundStyle(palette.foreground.color)
                        .padding(.horizontal, 16)
                        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                        .background(palette.groupedCard.color)
                        .clipShape(Capsule())
                        .buttonStyle(.plain)
                        .disabled(viewModel.isBusy)
                }
            }

            if let rowError = viewModel.errorMessage(for: entry.provider) {
                Text(rowError).font(GoatTokens.Typography.caption).foregroundStyle(palette.danger.color)
            }

            if !voices.isEmpty || (entry.provider == .elevenlabs && (entry.ready || !activeVoice.isEmpty)) {
                VStack(alignment: .leading, spacing: 6) {
                    HStack {
                        Text(GoatL10n.sourceText("Voice", locale: language)).font(GoatTokens.Typography.badge).foregroundStyle(palette.foregroundMuted.color)
                        Spacer()
                        if entry.provider == .elevenlabs && entry.ready {
                            Button(GoatL10n.sourceText("Load voices", locale: language)) { Task { await viewModel.refreshVoices(for: .elevenlabs) } }
                                .font(GoatTokens.Typography.badge)
                                .foregroundStyle(palette.focus.color)
                                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                                .buttonStyle(.plain)
                                .disabled(viewModel.isBusy)
                        }
                    }
                    if entry.provider == .elevenlabs {
                        ElevenLabsVoiceField(saved: activeVoice) { id in
                            Task { await viewModel.selectVoice(provider: .elevenlabs, voiceID: id) }
                        }
                        .disabled(viewModel.isBusy)
                        .id(viewModel.environmentID)
                    }
                    ScrollView(.horizontal, showsIndicators: false) {
                        HStack(spacing: 8) {
                            ForEach(voices) { voice in
                                choiceChip(label: voice.name, selected: voice.id == activeVoice, disabled: viewModel.isBusy) {
                                    Task { await viewModel.selectVoice(provider: entry.provider, voiceID: voice.id) }
                                }
                            }
                        }
                    }
                }
            }
        }
        .padding(GoatTokens.Layout.cardPadding)
        .goatCardStyle(palette, radius: GoatTokens.Radius.card)
    }

    private func choiceChip(label: String, selected: Bool, disabled: Bool, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Text(label)
                .font(GoatTokens.Typography.pill)
                .foregroundStyle(selected ? palette.primaryForeground.color : palette.foreground.color)
                .padding(.horizontal, 14)
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                .background(selected ? palette.primary.color : palette.groupedCard.color)
                .clipShape(Capsule())
                .opacity(disabled && !selected ? 0.45 : 1.0)
        }
        .buttonStyle(.plain)
        .disabled(disabled)
        .accessibilityAddTraits(selected ? [.isSelected] : [])
    }
}

struct ElevenLabsVoiceField: View {
    let saved: String
    let save: (String) -> Void
    @State private var draft: String?

    var body: some View {
        HStack {
            TextField(GoatL10n.sourceText("Voice") + " ID", text: Binding(
                get: { draft ?? saved }, set: { draft = $0 }
            ))
            .autocorrectionDisabled()
            #if os(iOS)
            .textInputAutocapitalization(.never)
            #endif
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            if let draft, draft != saved {
                Button(GoatL10n.sourceText("Save")) {
                    save(draft.trimmingCharacters(in: .whitespacesAndNewlines))
                }
                .buttonStyle(.plain)
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            }
        }
        .onChange(of: saved) { draft = nil }
    }
}
