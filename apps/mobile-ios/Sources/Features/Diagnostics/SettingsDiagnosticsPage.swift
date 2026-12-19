import SwiftUI

/// Diagnostics. RN features/diagnostics/SettingsDiagnosticsRouteScreen.tsx:95-178.
public struct SettingsDiagnosticsPage: View {
    @Environment(\.goatPalette) private var palette
    @Bindable private var model: SettingsDiagnosticsViewModel

    public init(model: SettingsDiagnosticsViewModel) { self.model = model }

    public var body: some View {
        List {
            Section(model.crashTitle) { crashBody }
            if model.showsThreadStreams {
                Section(model.threadStreamTitle) { streamBody }
            }
            Section {
                action(id: "copy-crash", title: model.crashCopyTitle, symbol: model.crashCopySymbol, enabled: model.crashCopyEnabled)
                if model.showsStreamCopy {
                    action(id: "copy-stream", title: model.streamCopyTitle, symbol: model.streamCopySymbol, enabled: true)
                }
            } header: {
                Text("Actions")
            } footer: {
                Text(model.footer)
            }
        }
        .settingsDeviceChrome(title: SettingsRouteName.settingsDiagnostics.title)
        .task { await model.load() }
    }

    @ViewBuilder
    private var crashBody: some View {
        switch model.crashSection {
        case .loading:
            status(symbol: nil, title: model.loadingText, detail: nil, spinning: true)
        case .unavailable(let title, let detail):
            status(symbol: "exclamationmark.triangle", title: title, detail: detail, spinning: false)
        case .empty(let title, let detail):
            status(symbol: "checkmark.circle", title: title, detail: detail, spinning: false)
        case .records(let rows):
            ForEach(rows) { row in
                VStack(alignment: .leading, spacing: 6) {
                    Text(row.timestamp.formatted(date: .abbreviated, time: .shortened))
                        .font(.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                    Text(row.message)
                        .font(.body)
                        .foregroundStyle(palette.danger.color)
                        .textSelection(.enabled)
                    if !row.frames.isEmpty {
                        Text(row.frames.joined(separator: "\n"))
                            .font(.caption.monospaced())
                            .foregroundStyle(palette.foregroundMuted.color)
                            .textSelection(.enabled)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .listRowBackground(palette.groupedCard.color)
            }
        }
    }

    @ViewBuilder
    private var streamBody: some View {
        if model.threadStreamLines.isEmpty {
            Text(model.threadStreamEmptyText)
                .font(.subheadline)
                .foregroundStyle(palette.foregroundMuted.color)
                .listRowBackground(palette.groupedCard.color)
        } else {
            ForEach(Array(model.threadStreamLines.enumerated()), id: \.offset) { _, line in
                Text(line)
                    .font(.caption.monospaced())
                    .foregroundStyle(palette.foreground.color)
                    .textSelection(.enabled)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .listRowBackground(palette.groupedCard.color)
            }
        }
    }

    private func status(symbol: String?, title: String, detail: String?, spinning: Bool) -> some View {
        VStack(spacing: 8) {
            if spinning { ProgressView() }
            if let symbol {
                Image(systemName: symbol)
                    .font(.title2)
                    .foregroundStyle(palette.icon.color)
            }
            Text(title).font(.body).foregroundStyle(palette.foreground.color).multilineTextAlignment(.center)
            if let detail {
                Text(detail).font(.subheadline).foregroundStyle(palette.foregroundMuted.color).multilineTextAlignment(.center)
            }
        }
        .frame(maxWidth: .infinity)
        .padding(.vertical, 12)
        .listRowBackground(palette.groupedCard.color)
    }

    private func action(id: String, title: String, symbol: String, enabled: Bool) -> some View {
        Button { Task { await model.perform(id) } } label: {
            HStack(spacing: 12) {
                Image(systemName: symbol)
                    .foregroundStyle(palette.icon.color)
                    .frame(width: 24)
                Text(title).font(.body).foregroundStyle(palette.foreground.color)
                Spacer()
            }
        }
        .buttonStyle(.plain)
        .disabled(!enabled)
        .listRowBackground(palette.groupedCard.color)
    }
}
