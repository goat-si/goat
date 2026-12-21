import SwiftUI

/// Microphone (RN SettingsMicrophoneRouteScreen.tsx). Permission uses AVAudioSession on iOS.
public struct SettingsMicrophonePage: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.locale) private var locale
    @Bindable private var model: SettingsMicrophonePageModel
    private let onOpen: (SettingsRouteRequest) -> Void

    public init(model: SettingsMicrophonePageModel, onOpen: @escaping (SettingsRouteRequest) -> Void = { _ in }) {
        self.model = model
        self.onOpen = onOpen
    }

    public func open(_ request: SettingsRouteRequest) { onOpen(request) }

    public var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        SettingsInsetList(title: SettingsRouteName.settingsMicrophone.localizedTitle(locale: effectiveLocale)) {
            Section {
                Button {
                    model.selectVoiceEnvironment(nil)
                } label: {
                    HStack(spacing: 12) {
                        Image(systemName: "iphone")
                            .foregroundStyle(palette.icon.color)
                            .frame(width: 24)
                            .accessibilityHidden(true)
                        Text(model.localizedVoiceInputLabel(locale: effectiveLocale))
                            .font(.body)
                            .foregroundStyle(palette.foreground.color)
                        Spacer()
                        if model.selectedVoiceEnvironmentID == nil {
                            if let detail = model.localizedVoiceInputDetail(locale: effectiveLocale) {
                                Text(detail)
                                    .font(.body)
                                    .foregroundStyle(palette.foregroundMuted.color)
                            }
                            Image(systemName: "checkmark")
                                .font(.body.weight(.semibold))
                                .foregroundStyle(palette.icon.color)
                                .accessibilityHidden(true)
                        }
                    }
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityAddTraits(model.selectedVoiceEnvironmentID == nil ? [.isSelected] : [])
                .listRowBackground(palette.card.color)

                ForEach(model.voiceEnvironments) { env in
                    let selected = model.selectedVoiceEnvironmentID == env.id
                    Button {
                        model.selectVoiceEnvironment(env.id)
                    } label: {
                        HStack(spacing: 12) {
                            Image(systemName: "desktopcomputer")
                                .foregroundStyle(palette.icon.color)
                                .frame(width: 24)
                                .accessibilityHidden(true)
                            Text(SettingsL10n.pair(en: "Transcribe on \(env.label)", ko: "\(env.label)에서 음성 인식", locale: effectiveLocale))
                                .font(.body)
                                .foregroundStyle(palette.foreground.color)
                            Spacer()
                            if selected {
                                Image(systemName: "checkmark")
                                    .font(.body.weight(.semibold))
                                    .foregroundStyle(palette.icon.color)
                                    .accessibilityHidden(true)
                            }
                        }
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityAddTraits(selected ? [.isSelected] : [])
                    .listRowBackground(palette.card.color)
                }
            } header: {
                sectionHeader(model.localizedVoiceSectionTitle(locale: effectiveLocale))
            } footer: {
                if let footer = model.localizedVoiceSectionFooter(locale: effectiveLocale) {
                    Text(footer)
                        .font(.footnote)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
            }

            if let title = model.localizedPermissionSectionTitle(locale: effectiveLocale),
               let action = model.localizedPermissionActionLabel(locale: effectiveLocale) {
                Section {
                    Button(action: permissionAction) {
                        HStack(spacing: 12) {
                            Image(systemName: "mic")
                                .foregroundStyle(palette.icon.color)
                                .frame(width: 24)
                                .accessibilityHidden(true)
                            Text(action)
                                .font(.body)
                                .foregroundStyle(palette.foreground.color)
                            Spacer()
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .listRowBackground(palette.card.color)
                } header: {
                    sectionHeader(title)
                } footer: {
                    if let footer = model.localizedPermissionFooter(locale: effectiveLocale) {
                        Text(footer)
                            .font(.footnote)
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                }
            }

            Section {
                ForEach(model.rows) { row in
                    microphoneRow(row, locale: effectiveLocale)
                }
                .onMove(perform: model.move)
            } header: {
                HStack {
                    sectionHeader(SettingsL10n.pair(en: "Preferred order", ko: "선호 순서", locale: effectiveLocale))
                    Spacer()
                    if model.showsEditControl {
                        Button(model.isEditing ? GoatL10n.string(.actionDone, locale: effectiveLocale) : SettingsL10n.pair(en: "Edit", ko: "편집", locale: effectiveLocale)) { model.toggleEditing() }
                            .font(.footnote.weight(.medium))
                            .foregroundStyle(palette.foreground.color)
                            .textCase(nil)
                    }
                }
            } footer: {
                Text(model.localizedPreferredOrderFooter(locale: effectiveLocale))
                    .font(.footnote)
                    .foregroundStyle(palette.foregroundMuted.color)
            }

            if let liveVoiceByok = model.liveVoiceByok {
                SettingsLiveVoiceByokSection(model: liveVoiceByok)
            }
        }
        #if os(iOS)
        .environment(\.editMode, .constant(model.isEditing ? .active : .inactive))
        #endif
        .task { await model.refresh() }
        // RN refreshes microphone permission on AppState "active" when returning from iOS System Settings.
        .onChange(of: scenePhase) { _, phase in
            if phase == .active {
                Task { await model.refresh() }
            }
        }
    }

    private func sectionHeader(_ text: String) -> some View {
        Text(text)
            .font(.footnote.weight(.medium))
            .foregroundStyle(palette.foregroundMuted.color)
            .textCase(nil)
    }

    private func permissionAction() {
        if model.permission == .ask {
            Task { await model.requestAccess() }
        } else {
            model.openSystemSettings()
        }
    }

    @ViewBuilder
    private func microphoneRow(_ row: SettingsMicrophoneRowState, locale: Locale) -> some View {
        HStack(spacing: 12) {
            if model.isEditing {
                if row.canForget {
                    Button { model.forget(row.id) } label: {
                        Image(systemName: "xmark.circle.fill")
                            .foregroundStyle(palette.danger.color)
                            .frame(width: 44, height: 44)
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.settingsRowAction)
                    .accessibilityLabel(SettingsL10n.pair(en: "Forget \(row.title)", ko: "\(row.title) 지우기", locale: locale))
                } else {
                    Color.clear.frame(width: 44, height: 1)
                        .accessibilityHidden(true)
                }
            }
            HStack(spacing: 12) {
                Image(systemName: row.symbol)
                    .foregroundStyle(palette.icon.color)
                    .frame(width: 24)
                    .accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 2) {
                    Text(row.title)
                        .font(.body)
                        .foregroundStyle(palette.foreground.color)
                        .lineLimit(1)
                    Text(row.subtitle)
                        .font(.subheadline)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .lineLimit(2)
                }
                Spacer(minLength: 8)
            }
            .accessibilityElement(children: .combine)
            .accessibilityLabel(row.accessibilityLabel)
        }
        .listRowBackground(palette.card.color)
    }
}
