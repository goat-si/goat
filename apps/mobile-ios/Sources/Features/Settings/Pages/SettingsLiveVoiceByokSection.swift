import SwiftUI

/// Live Voice (BYOK) section embedded in Settings > Microphone (RN `LiveVoiceSettingsSection.tsx`, PR #6862).
public struct SettingsLiveVoiceByokSection: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale

    private var effectiveLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }
    @Bindable private var model: SettingsLiveVoiceByokModel

    public init(model: SettingsLiveVoiceByokModel) {
        self.model = model
    }

    public var body: some View {
        Section {
            if model.environments.count > 1 {
                VStack(alignment: .leading, spacing: 8) {
                    Text(GoatL10n.sourceText("Connected computer", locale: effectiveLocale))
                        .font(.caption.weight(.medium))
                        .foregroundStyle(palette.foregroundMuted.color)
                    ScrollView(.horizontal, showsIndicators: false) {
                        HStack(spacing: 8) {
                            ForEach(model.environments) { env in
                                choiceChip(
                                    label: env.label,
                                    selected: env.id == model.selectedEnvironmentID,
                                    disabled: model.isBusy
                                ) {
                                    Task { await model.selectEnvironment(env.id) }
                                }
                            }
                        }
                    }
                }
                .padding(.vertical, 4)
                .listRowBackground(palette.card.color)
            }

            if !model.hasEnvironment {
                Text(GoatL10n.sourceText("Connect directly to a computer to manage Live Voice API keys.", locale: effectiveLocale))
                    .font(.subheadline)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .listRowBackground(palette.card.color)
            } else {
                routingRow
                if model.isLoading && model.providers.isEmpty {
                    HStack(spacing: 10) {
                        ProgressView()
                        Text(GoatL10n.sourceText("Checking Live Voice providers…", locale: effectiveLocale))
                            .font(.subheadline)
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                    .padding(.vertical, 6)
                    .listRowBackground(palette.card.color)
                } else {
                    ForEach(model.providers) { entry in
                        providerRow(entry)
                            .listRowBackground(palette.card.color)
                    }
                }
            }

            if let error = model.errorMessage {
                Text(error)
                    .font(.footnote)
                    .foregroundStyle(palette.danger.color)
                    .accessibilityAddTraits(.isStaticText)
                    .listRowBackground(palette.card.color)
            }
        } header: {
            HStack {
                Text(model.sectionTitle)
                    .font(.footnote.weight(.medium))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .textCase(nil)
                Spacer()
                if model.hasEnvironment {
                    Button(model.isLoading ? GoatL10n.sourceText("Checking…", locale: effectiveLocale) : GoatL10n.sourceText("Refresh", locale: effectiveLocale)) {
                        Task { await model.refresh() }
                    }
                    .font(.footnote.weight(.medium))
                    .foregroundStyle(palette.foreground.color)
                    .disabled(model.isLoading || model.isBusy)
                    .textCase(nil)
                }
            }
        } footer: {
            Text(model.vaultFooter)
                .font(.footnote)
                .foregroundStyle(palette.foregroundMuted.color)
        }
        .task {
            if model.config == nil && model.hasEnvironment {
                await model.refresh()
            }
        }
        .onDisappear {
            model.clearSensitiveDrafts()
        }
        .alert(model.removeKeyConfirm?.title ?? "", isPresented: Binding(
            get: { model.removeKeyConfirm != nil }, set: { if !$0 { model.cancelRemoveKey() } }
        ), presenting: model.removeKeyConfirm) { prompt in
            Button(prompt.cancelTitle, role: .cancel) { model.cancelRemoveKey() }
            Button(prompt.confirmTitle, role: .destructive) { Task { await model.confirmRemoveKey(prompt) } }
        } message: { prompt in
            Text(prompt.message)
        }
    }

    private var routingRow: some View {
        VStack(alignment: .leading, spacing: 14) {
            VStack(alignment: .leading, spacing: 8) {
                Text(GoatL10n.sourceText("Hearing (speech-to-text)", locale: effectiveLocale))
                    .font(.caption.weight(.medium))
                    .foregroundStyle(palette.foregroundMuted.color)
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 8) {
                        ForEach(LiveVoiceHearingProvider.allCases) { option in
                            choiceChip(
                                label: option.displayName,
                                selected: model.settings.hearingProvider == option,
                                disabled: model.isHearingOptionDisabled(option)
                            ) {
                                Task { await model.selectHearing(option) }
                            }
                        }
                    }
                }
            }

            VStack(alignment: .leading, spacing: 8) {
                Text(GoatL10n.sourceText("Speaking (text-to-speech)", locale: effectiveLocale))
                    .font(.caption.weight(.medium))
                    .foregroundStyle(palette.foregroundMuted.color)
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 8) {
                        ForEach(LiveVoiceSpeakingProvider.allCases) { option in
                            choiceChip(
                                label: option.displayName,
                                selected: model.settings.speakingProvider == option,
                                disabled: model.isSpeakingOptionDisabled(option)
                            ) {
                                Task { await model.selectSpeaking(option) }
                            }
                        }
                    }
                }
            }
        }
        .padding(.vertical, 6)
        .listRowBackground(palette.card.color)
    }

    private func providerRow(_ entry: LiveVoiceProviderStatus) -> some View {
        let isEditingKey = model.editingProvider == entry.provider
        let isEditingModel = model.editingModelProvider == entry.provider
        let voices = model.voices(for: entry.provider)
        let activeVoice = model.activeVoiceID(for: entry)

        return VStack(alignment: .leading, spacing: 10) {
            HStack(alignment: .center, spacing: 8) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(entry.label)
                        .font(.body.weight(.semibold))
                        .foregroundStyle(palette.foreground.color)
                    Text(entry.keySource.statusDescription)
                        .font(.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                    if let reason = entry.reason, !reason.isEmpty {
                        Text(reason)
                            .font(.caption2)
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                }
                Spacer(minLength: 8)
                if !isEditingKey {
                    Button(entry.hasStoredKey ? GoatL10n.sourceText("Replace key", locale: effectiveLocale) : GoatL10n.sourceText("Add key", locale: effectiveLocale)) {
                        model.beginEditingKey(for: entry.provider)
                    }
                    .font(.footnote.weight(.medium))
                    .foregroundStyle(palette.foreground.color)
                    .padding(.horizontal, 10)
                    .frame(minHeight: 34)
                    .background(palette.screen.color, in: Capsule())
                    .overlay(
                        Capsule().strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth)
                    )
                    .buttonStyle(.settingsRowAction)
                    .disabled(model.isBusy)

                    if entry.hasStoredKey {
                        Button(GoatL10n.sourceText("Remove", locale: effectiveLocale), role: .destructive) {
                            model.requestRemoveKey(for: entry.provider, locale: effectiveLocale)
                        }
                        .font(.footnote.weight(.medium))
                        .foregroundStyle(palette.danger.color)
                        .frame(minHeight: 34)
                        .buttonStyle(.settingsRowAction)
                        .disabled(model.isBusy)
                    }
                }
            }

            if isEditingKey {
                VStack(alignment: .leading, spacing: 8) {
                    SecureField(GoatL10n.sourceText("Enter API key", locale: effectiveLocale), text: $model.draftKey)
                        #if os(iOS)
                        .textContentType(.password)
                        .textInputAutocapitalization(.never)
                        #endif
                        .autocorrectionDisabled()
                        .accessibilityLabel(GoatL10n.sourceText("\(entry.label) API key", locale: effectiveLocale))
                        .padding(.horizontal, 12)
                        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                        .background(palette.screen.color, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                        .overlay(
                            RoundedRectangle(cornerRadius: 10, style: .continuous)
                                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth)
                        )
                    HStack(spacing: 8) {
                        Button(GoatL10n.sourceText("Save key", locale: effectiveLocale)) {
                            Task { await model.saveEditingKey() }
                        }
                        .font(.footnote.weight(.semibold))
                        .foregroundStyle(palette.screen.color)
                        .padding(.horizontal, 14)
                        .frame(minHeight: 38)
                        .background(palette.primary.color, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                        .buttonStyle(.settingsRowAction)
                        .disabled(model.isBusy)

                        Button(GoatL10n.sourceText("Cancel", locale: effectiveLocale)) {
                            model.cancelEditingKey()
                        }
                        .font(.footnote.weight(.medium))
                        .foregroundStyle(palette.foreground.color)
                        .padding(.horizontal, 12)
                        .frame(minHeight: 38)
                        .background(palette.screen.color, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                        .overlay(
                            RoundedRectangle(cornerRadius: 10, style: .continuous)
                                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth)
                        )
                        .buttonStyle(.settingsRowAction)
                        .disabled(model.isBusy)
                    }
                }
            }

            if !voices.isEmpty || (entry.provider == .elevenlabs && (entry.ready || !activeVoice.isEmpty)) {
                VStack(alignment: .leading, spacing: 6) {
                    HStack {
                        Text(GoatL10n.sourceText("Voice", locale: effectiveLocale))
                            .font(.caption.weight(.medium))
                            .foregroundStyle(palette.foregroundMuted.color)
                        Spacer()
                        if entry.provider == .elevenlabs && entry.ready {
                            Button(GoatL10n.sourceText("Load voices", locale: effectiveLocale)) {
                                Task { await model.refreshVoices(for: entry.provider) }
                            }
                            .font(.caption.weight(.medium))
                            .foregroundStyle(palette.foreground.color)
                            .buttonStyle(.settingsRowAction)
                            .disabled(model.isBusy)
                        }
                    }
                    if entry.provider == .elevenlabs {
                        ElevenLabsVoiceField(saved: activeVoice) { id in
                            Task { await model.selectVoice(provider: .elevenlabs, voiceID: id) }
                        }
                        .disabled(model.isBusy)
                        .id(model.selectedEnvironmentID)
                    }
                    ScrollView(.horizontal, showsIndicators: false) {
                        HStack(spacing: 8) {
                            ForEach(voices) { voice in
                                choiceChip(
                                    label: voice.name,
                                    selected: voice.id == activeVoice,
                                    disabled: model.isBusy
                                ) {
                                    Task { await model.selectVoice(provider: entry.provider, voiceID: voice.id) }
                                }
                            }
                        }
                    }
                }
            }

            // Optional model override row (supports `settings.models` per provider).
            VStack(alignment: .leading, spacing: 6) {
                HStack {
                    Text(GoatL10n.sourceText("Model override", locale: effectiveLocale))
                        .font(.caption.weight(.medium))
                        .foregroundStyle(palette.foregroundMuted.color)
                    Spacer()
                    if !isEditingModel {
                        Button(model.activeModelID(for: entry.provider) ?? GoatL10n.sourceText("Default", locale: effectiveLocale)) {
                            model.beginEditingModel(for: entry.provider)
                        }
                        .font(.caption.weight(.medium))
                        .foregroundStyle(palette.foreground.color)
                        .buttonStyle(.settingsRowAction)
                        .disabled(model.isBusy)
                    }
                }
                if isEditingModel {
                    HStack(spacing: 8) {
                        TextField(GoatL10n.sourceText("Provider model ID (leave blank for default)", locale: effectiveLocale), text: $model.draftModelID)
                            .autocorrectionDisabled()
                            #if os(iOS)
                            .textInputAutocapitalization(.never)
                            #endif
                            .font(.footnote)
                            .padding(.horizontal, 10)
                            .frame(minHeight: 38)
                            .background(palette.screen.color, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                            .overlay(
                                RoundedRectangle(cornerRadius: 8, style: .continuous)
                                    .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth)
                            )
                        Button(GoatL10n.sourceText("Save", locale: effectiveLocale)) {
                            Task { await model.saveEditingModel() }
                        }
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(palette.screen.color)
                        .padding(.horizontal, 10)
                        .frame(minHeight: 38)
                        .background(palette.primary.color, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                        .buttonStyle(.settingsRowAction)
                        .disabled(model.isBusy)
                        Button(GoatL10n.sourceText("Cancel", locale: effectiveLocale)) {
                            model.cancelEditingModel()
                        }
                        .font(.caption.weight(.medium))
                        .foregroundStyle(palette.foregroundMuted.color)
                        .buttonStyle(.settingsRowAction)
                    }
                }
            }

            if let rowError = model.providerError(for: entry.provider) {
                Text(rowError)
                    .font(.caption)
                    .foregroundStyle(palette.danger.color)
            }
        }
        .padding(.vertical, 6)
    }

    private func choiceChip(
        label: String,
        selected: Bool,
        disabled: Bool,
        action: @escaping () -> Void
    ) -> some View {
        Button(action: action) {
            Text(label)
                .font(.footnote.weight(.medium))
                .foregroundStyle(selected ? palette.screen.color : palette.foreground.color)
                .padding(.horizontal, 14)
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                .background(
                    selected ? palette.primary.color : palette.screen.color,
                    in: Capsule()
                )
                .overlay(
                    Capsule()
                        .strokeBorder(
                            selected ? Color.clear : palette.border.color,
                            lineWidth: GoatTokens.Layout.hairlineWidth
                        )
                )
                .opacity(disabled && !selected ? 0.45 : 1.0)
        }
        .buttonStyle(.settingsRowAction)
        .disabled(disabled)
        .accessibilityAddTraits(selected ? [.isSelected] : [])
    }
}
