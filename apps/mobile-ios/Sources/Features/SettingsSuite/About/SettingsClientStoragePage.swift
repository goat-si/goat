import SwiftUI

/// "Storage on this device" (RN SettingsClientStorageRouteScreen.tsx:56-168).
public struct SettingsClientStoragePage: View {
    @Environment(\.goatPalette) private var palette
    @Bindable private var model: SettingsClientStorageViewModel

    public init(model: SettingsClientStorageViewModel) { self.model = model }

    public var body: some View {
        List {
            Section(model.sectionTitle) {
                content.listRowBackground(palette.groupedCard.color)
            }
            Section {
                Button(role: .destructive) { model.requestClearAll() } label: {
                    HStack(spacing: 12) {
                        Image(systemName: "trash").frame(width: 24).accessibilityHidden(true)
                        Text(model.clearTitle)
                        Spacer()
                        if model.isClearing { ProgressView() }
                    }
                    .foregroundStyle(palette.danger.color)
                }
                .disabled(model.clearDisabled)
                .listRowBackground(palette.groupedCard.color)
            } header: {
                Text(model.actionsTitle)
            } footer: {
                VStack(alignment: .leading, spacing: 8) {
                    Text(model.footer)
                    if let failure = model.failureText {
                        Text(failure).foregroundStyle(palette.danger.color).textSelection(.enabled)
                    }
                }
            }
        }
        .settingsDeviceChrome(title: SettingsRouteName.settingsClientStorage.title)
        .settingsDeviceAlert(model.alert, dismiss: { model.dismissAlert() }, accept: { Task { await model.acceptAlert() } })
        .task { if model.phase == .loading { await model.load() } }
    }

    @ViewBuilder
    private var content: some View {
        switch model.phase {
        case .unavailable:
            stateBlock(symbol: "exclamationmark.triangle", tint: palette.danger.color,
                       title: model.unavailableTitle, detail: model.unavailableDetail)
        case .loading:
            VStack(spacing: 12) {
                ProgressView()
                Text(model.loadingText).font(.subheadline).foregroundStyle(palette.foregroundMuted.color)
            }
            .frame(maxWidth: .infinity)
            .padding(.vertical, 24)
        case .ready:
            if model.showsEmptyCache {
                stateBlock(symbol: "checkmark.circle", tint: palette.icon.color,
                           title: model.emptyTitle, detail: model.emptyDetail)
            } else {
                ForEach(model.environmentRows, id: \.id) { row in
                    Button(role: .destructive) { model.requestClear(environmentID: row.id) } label: {
                        HStack(spacing: 12) {
                            Image(systemName: row.symbol).frame(width: 24).accessibilityHidden(true)
                            VStack(alignment: .leading, spacing: 2) {
                                Text(row.label).foregroundStyle(palette.danger.color)
                                Text(row.detail).font(.subheadline).foregroundStyle(palette.foregroundMuted.color)
                            }
                        }
                        .foregroundStyle(palette.danger.color)
                    }
                    .disabled(model.isClearing)
                }
            }
        }
    }

    private func stateBlock(symbol: String, tint: Color, title: String, detail: String) -> some View {
        VStack(spacing: 8) {
            Image(systemName: symbol).font(.title).foregroundStyle(tint).accessibilityHidden(true)
            Text(title).font(.body).foregroundStyle(palette.foreground.color)
            Text(detail).font(.subheadline).foregroundStyle(palette.foregroundMuted.color)
        }
        .multilineTextAlignment(.center)
        .frame(maxWidth: .infinity)
        .padding(.vertical, 24)
    }
}
