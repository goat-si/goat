import SwiftUI

/// Tap targets of the Environments sheet. RN's + is a native bar button (`AppBar.tsx:166-183`) with the system's
/// 44 pt target; Reconnect and Remove are 42 pt by design (`ConnectionEnvironmentRow.tsx:333-351`), so they keep that
/// look and their target reaches 44 pt (the thread chrome's `contentShape(Rectangle().inset(by:))`).
enum ConnectionsSheetLayout {
    static let addTarget: CGFloat = GoatTokens.Layout.minTouchTarget
    static let actionSize: CGFloat = 42
    static let actionTargetOutset: CGFloat = 1
    /// RN `EnvironmentMachineSymbol` falls back to `server` without a server config (`contracts/src/server.ts:615-622`);
    /// the native client has no config, so every row shows the fallback until it does.
    static let machineSymbol = "server.rack"
    static let machineSymbolLabel = "Server"
    /// RN `ConnectionStatusDot` at size 8 in the row (`ConnectionEnvironmentRow.tsx:136-145`).
    static let dotSize: CGFloat = 8
    static let haloSize: CGFloat = dotSize + 4
    static let dotBox: CGFloat = haloSize + 4
    /// RN's halo color carries the tone at 0.5 alpha for attention (0.48 online and danger), and the halo view draws at 0.3.
    static let haloOpacity: Double = 0.3
}

/// RN `Connections` sheet "Environments" (`ConnectionsRouteScreen.tsx:17-84`): + opens Pair a machine over it, the
/// environments sit in one card (`LocalEnvironmentList.tsx`), and a row opens to Reconnect and Remove
/// (`ConnectionEnvironmentRow.tsx:241-364`). What the client cannot back yet is listed on `ConnectionsSheetModel`.
public struct ConnectionsSheetView: View {
    @Environment(\.goatPalette) private var palette
    @Bindable var model: ConnectionsSheetModel

    public init(model: ConnectionsSheetModel) {
        self.model = model
    }

    public var body: some View {
        List {
            switch model.phase {
            case .loading:
                Section { ProgressView().frame(maxWidth: .infinity).listRowBackground(Color.clear) }
            case .failed(let message):
                Section {
                    Text(message).font(.subheadline).foregroundStyle(palette.danger.color)
                    Button("Try again") { Task { await model.load() } }
                        .foregroundStyle(palette.foreground.color)
                }
                .listRowBackground(palette.groupedCard.color)
            case .loaded where model.showsEmpty:
                Section { ConnectionsEmptyCard().listRowBackground(palette.groupedCard.color) }
            case .loaded:
                Section {
                    ForEach(model.records) { record in
                        ConnectionsSheetRow(
                            record: record,
                            expanded: model.expandedID == record.id,
                            onToggle: { model.toggle(record.id) },
                            onReconnect: { Task { await model.reconnect(record.id) } },
                            onRemove: { model.requestRemove(record.id) }
                        )
                        .listRowBackground(palette.groupedCard.color)
                    }
                }
                if let routing = model.pullRequestRouting {
                    SettingsPullRequestRoutingSection(
                        routing: routing,
                        toggle: { model.toggleRouting($0) },
                        select: { id, permission in Task { await model.selectRouting(environmentID: id, permission: permission) } }
                    )
                }
            }
        }
        .scrollContentBackground(.hidden)
        .background(palette.sheet.color.ignoresSafeArea())
        .navigationTitle(ConnectionsSheetModel.title)
        #if os(iOS)
        .navigationBarTitleDisplayMode(.inline)
        #endif
        .toolbar {
            ToolbarItem(placement: .primaryAction) {
                Button(action: model.add) {
                    Image(systemName: "plus")
                        .frame(minWidth: ConnectionsSheetLayout.addTarget, minHeight: ConnectionsSheetLayout.addTarget)
                        .contentShape(Rectangle())
                }
                .accessibilityLabel(model.addTitle)
            }
        }
        .task { if model.phase == .loading { await model.load() } }
        // Any change of a row (an address included) reloads the routing rows, so a choice never trusts an endpoint
        // the row did not show.
        .task(id: model.records) { await model.refreshRouting() }
        .alert(model.routingSaveAlert?.title ?? "", isPresented: routingAlertPresented) {
            Button("OK", role: .cancel) { model.dismissRoutingAlert() }
        } message: {
            Text(model.routingSaveAlert?.message ?? "")
        }
        .alert(model.removePrompt?.title ?? "", isPresented: removePresented, presenting: model.removePrompt) { prompt in
            Button(prompt.cancelTitle, role: .cancel) { model.cancelRemove() }
            Button(prompt.confirmTitle, role: .destructive) { Task { await model.confirmRemove() } }
        } message: { prompt in
            Text(prompt.message)
        }
        .alert("Couldn't update environment", isPresented: errorPresented) {
            Button("OK", role: .cancel) { model.dismissError() }
        } message: {
            Text(model.actionError ?? "")
        }
    }

    /// The setter records nothing: Cancel and Remove are the only answers.
    private var removePresented: Binding<Bool> {
        Binding(get: { model.removePrompt != nil }, set: { _ in })
    }

    private var errorPresented: Binding<Bool> {
        Binding(get: { model.actionError != nil }, set: { if !$0 { model.dismissError() } })
    }

    private var routingAlertPresented: Binding<Bool> {
        Binding(get: { model.routingSaveAlert != nil }, set: { if !$0 { model.dismissRoutingAlert() } })
    }
}

/// `LocalEnvironmentList.tsx:27-46`: no environment yet.
struct ConnectionsEmptyCard: View {
    @Environment(\.goatPalette) private var palette

    var body: some View {
        VStack(spacing: 12) {
            Image(systemName: "point.3.connected.trianglepath.dotted")
                .font(.system(size: 20))
                .foregroundStyle(palette.iconMuted.color)
                .frame(width: 48, height: 48)
                .background(palette.sheet.color, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
                .accessibilityHidden(true)
            Text(ConnectionsSheetModel.emptyLines.joined(separator: "\n"))
                .font(.subheadline)
                .multilineTextAlignment(.center)
                .foregroundStyle(palette.foregroundMuted.color)
        }
        .frame(maxWidth: .infinity)
        .padding(.vertical, 20)
    }
}

/// One environment (`ConnectionEnvironmentRow.tsx:123-239`): status dot, label, address and status; the chevron turns
/// when the row is open, and the open row shows Reconnect and Remove.
struct ConnectionsSheetRow: View {
    enum DotTone: Equatable { case online, attention, danger, muted }

    /// RN `ConnectionStatusDot.tsx:9-40`: connected online, connecting attention, offline and error danger. Degraded is a
    /// working connection on a slower route and auth expired is RN's error phase.
    static func dotTone(_ status: MachineConnectionStatus) -> DotTone {
        switch status {
        case .online, .degraded: .online
        case .connecting: .attention
        case .offline, .authExpired: .danger
        }
    }

    /// RN `pulse={isRetrying}` (`ConnectionEnvironmentRow.tsx:102-105, 144`).
    static func showsHalo(_ status: MachineConnectionStatus) -> Bool { status == .connecting }

    private static func haloAlpha(_ tone: DotTone) -> Double {
        switch tone {
        case .attention: 0.5
        case .online, .danger: 0.48
        case .muted: 0.42
        }
    }

    private func color(_ tone: DotTone) -> Color {
        switch tone {
        case .online: palette.statusOnline.color
        case .attention: palette.attention.color
        case .danger: palette.danger.color
        case .muted: palette.iconMuted.color
        }
    }

    private var statusDot: some View {
        let tone = Self.dotTone(record.status)
        return ZStack {
            if Self.showsHalo(record.status) {
                Circle()
                    .fill(color(tone).opacity(Self.haloAlpha(tone)))
                    .frame(width: ConnectionsSheetLayout.haloSize, height: ConnectionsSheetLayout.haloSize)
                    .opacity(ConnectionsSheetLayout.haloOpacity)
            }
            Circle()
                .fill(color(tone))
                .frame(width: ConnectionsSheetLayout.dotSize, height: ConnectionsSheetLayout.dotSize)
        }
        .frame(width: ConnectionsSheetLayout.dotBox, height: ConnectionsSheetLayout.dotBox)
        .accessibilityHidden(true)
    }

    @Environment(\.goatPalette) private var palette
    let record: SettingsMachineRecord
    let expanded: Bool
    let onToggle: () -> Void
    let onReconnect: () -> Void
    let onRemove: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Button(action: onToggle) {
                HStack(spacing: 12) {
                    VStack(alignment: .leading, spacing: 2) {
                        HStack(spacing: 6) {
                            statusDot
                            Image(systemName: ConnectionsSheetLayout.machineSymbol)
                                .font(.system(size: 14))
                                .foregroundStyle(palette.foregroundMuted.color)
                                .accessibilityLabel(ConnectionsSheetLayout.machineSymbolLabel)
                            Text(record.label)
                                .font(.body.weight(.semibold))
                                .foregroundStyle(palette.foreground.color)
                                .lineLimit(1)
                        }
                        if !record.hostAddress.trimmingCharacters(in: .whitespaces).isEmpty {
                            Text(record.hostAddress).font(.caption).foregroundStyle(palette.foregroundMuted.color).lineLimit(1)
                        }
                        Text(record.statusText)
                            .font(.caption)
                            .foregroundStyle((record.status == .authExpired ? palette.danger : palette.foregroundMuted).color)
                            .lineLimit(expanded ? nil : 1)
                    }
                    Spacer(minLength: 8)
                    Image(systemName: "chevron.down")
                        .font(.footnote.weight(.semibold))
                        .foregroundStyle(palette.iconMuted.color)
                        .rotationEffect(.degrees(expanded ? 180 : 0))
                        .frame(minWidth: GoatTokens.Layout.minTouchTarget, minHeight: GoatTokens.Layout.minTouchTarget)
                        .accessibilityHidden(true)
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("\(expanded ? "Collapse" : "Expand") details for \(record.label)")
            if expanded {
                HStack(spacing: 8) {
                    Spacer()
                    Button(action: onReconnect) {
                        Image(systemName: "arrow.clockwise")
                            .font(.subheadline.weight(.medium))
                            .foregroundStyle(palette.iconMuted.color)
                            .frame(width: ConnectionsSheetLayout.actionSize, height: ConnectionsSheetLayout.actionSize)
                            .background(palette.card.color, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
                            .overlay(
                                RoundedRectangle(cornerRadius: 14, style: .continuous)
                                    .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth)
                            )
                            .contentShape(Rectangle().inset(by: -ConnectionsSheetLayout.actionTargetOutset))
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel("Reconnect environment")
                    Button(action: onRemove) {
                        Image(systemName: "trash")
                            .font(.subheadline.weight(.medium))
                            .foregroundStyle(palette.danger.color)
                            .frame(width: ConnectionsSheetLayout.actionSize, height: ConnectionsSheetLayout.actionSize)
                            .background(palette.danger.color.opacity(0.12), in: RoundedRectangle(cornerRadius: 14, style: .continuous))
                            .contentShape(Rectangle().inset(by: -ConnectionsSheetLayout.actionTargetOutset))
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel("Remove environment")
                }
                .transition(.opacity)
            }
        }
        .animation(.easeInOut(duration: 0.25), value: expanded)
    }
}
