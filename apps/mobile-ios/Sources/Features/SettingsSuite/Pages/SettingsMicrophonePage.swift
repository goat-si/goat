import SwiftUI

/// Microphone (RN SettingsMicrophoneRouteScreen.tsx). Permission uses AVAudioSession on iOS.
/// Voice transcription lists no machines because the client has no environment list
/// (VoiceEnvironmentSettings.tsx). Models stay hidden while the device grant is unset.
public struct SettingsMicrophonePage: View {
    @Environment(\.goatPalette) private var palette
    @Bindable private var model: SettingsMicrophonePageModel
    private let onOpen: (SettingsRouteRequest) -> Void

    public init(model: SettingsMicrophonePageModel, onOpen: @escaping (SettingsRouteRequest) -> Void = { _ in }) {
        self.model = model
        self.onOpen = onOpen
    }

    public func open(_ request: SettingsRouteRequest) { onOpen(request) }

    public var body: some View {
        SettingsInsetList(title: SettingsRouteName.settingsMicrophone.title) {
            Section {
                HStack {
                    Image(systemName: "iphone")
                        .foregroundStyle(palette.icon.color)
                        .frame(width: 24)
                        .accessibilityHidden(true)
                    Text(model.voiceInputLabel).font(.body)
                    Spacer()
                    if let detail = model.voiceInputDetail {
                        Text(detail).font(.body).foregroundStyle(palette.foregroundMuted.color)
                    }
                }
                .listRowBackground(palette.groupedCard.color)
                ForEach(model.voiceEnvironmentLabels, id: \.self) { label in
                    Text(label).font(.body)
                }
            } header: {
                Text(model.voiceSectionTitle)
            }
            if let title = model.permissionSectionTitle, let action = model.permissionActionLabel {
                Section {
                    Button(action: permissionAction) {
                        Label(action, systemImage: "mic")
                            .font(.body)
                            .foregroundStyle(palette.foreground.color)
                    }
                    .listRowBackground(palette.groupedCard.color)
                } header: {
                    Text(title)
                } footer: {
                    if let footer = model.permissionFooter { Text(footer) }
                }
            }
            Section {
                ForEach(model.rows) { row in
                    microphoneRow(row)
                }
                .onMove(perform: model.move)
            } header: {
                HStack {
                    Text("Preferred order")
                    Spacer()
                    if model.showsEditControl {
                        Button(model.isEditing ? "Done" : "Edit") { model.toggleEditing() }
                    }
                }
            } footer: {
                Text(model.preferredOrderFooter)
            }
        }
        #if os(iOS)
        // RN rows are always draggable (reorderable={ready}); Edit only reveals Forget
        // (SettingsMicrophoneRouteScreen.tsx:239-258). Keeping edit mode on shows the system reorder handles.
        .environment(\.editMode, .constant(.active))
        #endif
        .task { await model.refresh() }
    }

    private func permissionAction() {
        if model.permission == .ask {
            Task { await model.requestAccess() }
        } else {
            model.openSystemSettings()
        }
    }

    @ViewBuilder
    private func microphoneRow(_ row: SettingsMicrophoneRowState) -> some View {
        HStack(spacing: 12) {
            if model.isEditing && row.canForget {
                Button { model.forget(row.id) } label: {
                    Image(systemName: "xmark.circle.fill")
                        .foregroundStyle(palette.danger.color)
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Forget " + row.title)
            }
            Image(systemName: row.symbol)
                .foregroundStyle(palette.icon.color)
                .frame(width: 24)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 2) {
                Text(row.title).font(.body).lineLimit(1)
                Text(row.subtitle).font(.subheadline).foregroundStyle(palette.foregroundMuted.color).lineLimit(2)
            }
            Spacer(minLength: 8)
        }
        .accessibilityElement(children: .combine)
        .accessibilityLabel(row.accessibilityLabel)
        .listRowBackground(palette.groupedCard.color)
    }
}

