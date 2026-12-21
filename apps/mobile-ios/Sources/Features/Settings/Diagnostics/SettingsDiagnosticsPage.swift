import SwiftUI

/// Diagnostics. RN features/diagnostics/SettingsDiagnosticsRouteScreen.tsx:95-178.
public struct SettingsDiagnosticsPage: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Bindable private var model: SettingsDiagnosticsViewModel

    public init(model: SettingsDiagnosticsViewModel) { self.model = model }

    public var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        List {
            Section {
                crashBody
            } header: {
                sectionHeader(model.crashTitle)
            }
            if model.showsThreadStreams {
                Section {
                    streamBody
                } header: {
                    sectionHeader(model.threadStreamTitle)
                }
            }
            Section {
                action(id: "copy-crash", title: model.crashCopyTitle, symbol: model.crashCopySymbol, enabled: model.crashCopyEnabled)
                if model.showsStreamCopy {
                    action(id: "copy-stream", title: model.streamCopyTitle, symbol: model.streamCopySymbol, enabled: true)
                }
            } header: {
                sectionHeader(GoatL10n.string(.prActions, locale: effectiveLocale))
            } footer: {
                Text(model.footer)
                    .font(.footnote)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
        }
        .settingsDeviceChrome(title: SettingsRouteName.settingsDiagnostics.localizedTitle(locale: effectiveLocale))
        .task { await model.load() }
    }

    private func sectionHeader(_ text: String) -> some View {
        Text(text)
            .font(.footnote.weight(.medium))
            .foregroundStyle(palette.foregroundMuted.color)
            .textCase(nil)
    }

    @ViewBuilder
    private var crashBody: some View {
        switch model.crashSection {
        case .loading:
            VStack(spacing: 8) {
                ProgressView()
                Text(model.loadingText)
                    .font(.subheadline)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .multilineTextAlignment(.center)
            }
            .frame(maxWidth: .infinity)
            .padding(.vertical, 24)
            .listRowBackground(palette.card.color)
        case .unavailable(let title, let detail):
            status(symbol: "exclamationmark.triangle", title: title, detail: detail)
        case .empty(let title, let detail):
            status(symbol: "checkmark.circle", title: title, detail: detail)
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
                .listRowBackground(palette.card.color)
            }
        }
    }

    @ViewBuilder
    private var streamBody: some View {
        if model.threadStreamLines.isEmpty {
            Text(model.threadStreamEmptyText)
                .font(.subheadline)
                .foregroundStyle(palette.foregroundMuted.color)
                .listRowBackground(palette.card.color)
        } else {
            ForEach(Array(model.threadStreamLines.enumerated()), id: \.offset) { _, line in
                Text(line)
                    .font(.caption.monospaced())
                    .foregroundStyle(palette.foreground.color)
                    .textSelection(.enabled)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.vertical, 4)
                    .listRowBackground(palette.card.color)
                    .listRowSeparatorTint(palette.hairlineColor)
                    .alignmentGuide(.listRowSeparatorLeading) { _ in 0 }
            }
        }
    }

    private func status(symbol: String, title: String, detail: String?) -> some View {
        VStack(spacing: 10) {
            Image(systemName: symbol)
                .font(.title2)
                .foregroundStyle(palette.iconMuted.color)
            Text(title)
                .font(.title3.weight(.semibold))
                .foregroundStyle(palette.foreground.color)
                .multilineTextAlignment(.center)
            if let detail {
                Text(detail)
                    .font(.subheadline)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .multilineTextAlignment(.center)
            }
        }
        .frame(maxWidth: .infinity)
        .padding(.vertical, 28)
        .padding(.horizontal, 16)
        .listRowBackground(palette.card.color)
    }

    private func action(id: String, title: String, symbol: String, enabled: Bool) -> some View {
        Button { Task { await model.perform(id) } } label: {
            HStack(spacing: 12) {
                Image(systemName: symbol)
                    .foregroundStyle(palette.icon.color)
                    .frame(width: 24)
                Text(title)
                    .font(.body)
                    .foregroundStyle(palette.foreground.color)
                Spacer()
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(!enabled)
        .opacity(enabled ? 1 : 0.45)
        .listRowBackground(palette.card.color)
    }
}
