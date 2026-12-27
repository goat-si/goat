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
/// environments sit in one card (`LocalEnvironmentList.tsx`), and a row opens to its diagnosis, Label, Address, Save,
/// Reconnect and Remove (`ConnectionEnvironmentRow.tsx:241-364`). What the client cannot back yet is listed on
/// `ConnectionsSheetModel`.
public struct ConnectionsSheetView: View {
    @Environment(\.locale) private var locale
    private func localized(_ text: GoatL10nSourceText) -> String {
        GoatL10n.sourceText(text, locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
    }
    @Environment(\.goatPalette) private var palette
    @Bindable var model: ConnectionsSheetModel

    public init(model: ConnectionsSheetModel) {
        self.model = model
    }

    public var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 20) {
                switch model.phase {
                case .loading:
                    ProgressView()
                        .frame(maxWidth: .infinity)
                        .padding(.vertical, 32)
                case .failed(let message):
                    VStack(alignment: .leading, spacing: 12) {
                        Text(message)
                            .font(.subheadline)
                            .foregroundStyle(palette.danger.color)
                        Button(localized("Try again")) { Task { await model.load() } }
                            .font(.subheadline.weight(.medium))
                            .foregroundStyle(palette.foreground.color)
                            .frame(minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
                    }
                    .padding(16)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(RNWorkspaceSurfaces.cardAlt(for: palette), in: RoundedRectangle(cornerRadius: 24, style: .continuous))
                case .loaded where model.showsEmpty:
                    ConnectionsEmptyCard()
                        .background(RNWorkspaceSurfaces.cardAlt(for: palette), in: RoundedRectangle(cornerRadius: 24, style: .continuous))
                case .loaded:
                    VStack(spacing: 0) {
                        ForEach(Array(model.records.enumerated()), id: \.element.id) { index, record in
                            if index > 0 {
                                Rectangle()
                                    .fill(RNWorkspaceSurfaces.borderSubtle(for: palette))
                                    .frame(height: GoatTokens.Layout.hairlineWidth)
                                    .padding(.leading, 16)
                            }
                            ConnectionsSheetRow(
                                record: record,
                                expanded: model.expandedID == record.id,
                                onToggle: { model.toggle(record.id) },
                                onReconnect: { Task { await model.reconnect(record.id) } },
                                onRemove: { model.requestRemove(record.id) },
                                model: model
                            )
                            .padding(.horizontal, 16)
                            .padding(.vertical, 14)
                        }
                    }
                    .background(RNWorkspaceSurfaces.cardAlt(for: palette), in: RoundedRectangle(cornerRadius: 24, style: .continuous))

                    if let routing = model.pullRequestRouting {
                        ConnectionsPullRequestRoutingSection(
                            routing: routing,
                            toggle: { model.toggleRouting($0) },
                            select: { id, permission in Task { await model.selectRouting(environmentID: id, permission: permission) } }
                        )
                    }
                }
            }
            .padding(.horizontal, 20)
            .padding(.top, 16)
            .padding(.bottom, 36)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .scrollIndicators(.hidden)
        .scrollDismissesKeyboard(.interactively)
        .task(id: model.detailsKey) { await model.loadDetails() }
        .background(palette.sheet.color.ignoresSafeArea())
        .navigationTitle(ConnectionsSheetModel.title)
        #if os(iOS)
        .navigationBarTitleDisplayMode(.inline)
        #endif
        .presentationDragIndicator(.visible)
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
            Button(localized("OK"), role: .cancel) { model.dismissRoutingAlert() }
        } message: {
            Text(model.routingSaveAlert?.message ?? "")
        }
        .alert(model.removePrompt?.title ?? "", isPresented: removePresented, presenting: model.removePrompt) { prompt in
            Button(prompt.cancelTitle, role: .cancel) { model.cancelRemove() }
            Button(prompt.confirmTitle, role: .destructive) { Task { await model.confirmRemove() } }
        } message: { prompt in
            Text(prompt.message)
        }
        .alert(localized("Couldn't update environment"), isPresented: errorPresented) {
            Button(localized("OK"), role: .cancel) { model.dismissError() }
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
    @Environment(\.locale) private var locale
    private func localized(_ text: GoatL10nSourceText) -> String {
        GoatL10n.sourceText(text, locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
    }
    @Environment(\.goatPalette) private var palette

    var body: some View {
        VStack(spacing: 12) {
            Image(systemName: "point.3.connected.trianglepath.dotted")
                .font(.system(size: 20))
                .foregroundStyle(palette.iconMuted.color)
                .frame(width: 48, height: 48)
                .background(palette.sheet.color, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
                .accessibilityHidden(true)
            Text([localized("No environments connected yet."), localized("Tap + to pair a machine.")].joined(separator: "\n"))
                .font(.subheadline)
                .multilineTextAlignment(.center)
                .foregroundStyle(palette.foregroundMuted.color)
        }
        .frame(maxWidth: .infinity)
        .padding(.horizontal, 24)
        .padding(.vertical, 32)
    }
}

/// RN `PullRequestRoutingSettings.tsx` rendered inside the Connections sheet with sentence-case section title,
/// crisp 24pt white card, vertically centered trailing value + chevron, and explanatory footer below.
struct ConnectionsPullRequestRoutingSection: View {
    @Environment(\.locale) private var locale
    private func localized(_ text: GoatL10nSourceText) -> String {
        GoatL10n.sourceText(text, locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
    }
    @Environment(\.goatPalette) private var palette
    let routing: SettingsPullRequestRoutingPresentation
    let toggle: (String) -> Void
    let select: (String, SettingsPullRequestRoutingPermission) -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            VStack(alignment: .leading, spacing: 8) {
                Text(routing.title)
                    .font(.system(size: 14, weight: .medium))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .padding(.horizontal, 4)
                    .accessibilityAddTraits(.isHeader)

                VStack(spacing: 0) {
                    ForEach(Array(routing.rows.enumerated()), id: \.element.id) { index, row in
                        if index > 0 {
                            Rectangle()
                                .fill(RNWorkspaceSurfaces.borderSubtle(for: palette))
                                .frame(height: GoatTokens.Layout.hairlineWidth)
                                .padding(.leading, 16)
                        }
                        VStack(spacing: 0) {
                            Button { toggle(row.id) } label: {
                                HStack(alignment: .center, spacing: 12) {
                                    VStack(alignment: .leading, spacing: 2) {
                                        Text(row.label)
                                            .font(.system(size: 16, weight: .bold))
                                            .foregroundStyle(palette.foreground.color)
                                            .lineLimit(1)
                                        Text(row.subtitle)
                                            .font(.system(size: 13))
                                            .foregroundStyle(palette.foregroundMuted.color)
                                            .lineLimit(1)
                                    }
                                    Spacer(minLength: 8)
                                    Text(row.valueLabel)
                                        .font(.system(size: 14))
                                        .foregroundStyle(palette.foregroundMuted.color)
                                    Image(systemName: row.expanded ? "chevron.up" : "chevron.down")
                                        .font(.system(size: 12, weight: .semibold))
                                        .foregroundStyle(palette.iconMuted.color)
                                        .accessibilityHidden(true)
                                }
                                .padding(16)
                                .contentShape(Rectangle())
                            }
                            .buttonStyle(GoatPlainChromeButtonStyle())
                            .accessibilityLabel(row.accessibilityLabel)
                            .accessibilityValue(row.expanded ? localized("\(row.valueLabel), Expanded") : localized("\(row.valueLabel), Collapsed"))

                            if row.expanded {
                                ForEach(row.options) { option in
                                    Rectangle()
                                        .fill(RNWorkspaceSurfaces.borderSubtle(for: palette))
                                        .frame(height: GoatTokens.Layout.hairlineWidth)
                                        .padding(.leading, 16)
                                    Button { select(row.id, option.id) } label: {
                                        HStack(alignment: .center, spacing: 12) {
                                            VStack(alignment: .leading, spacing: 2) {
                                                Text(option.label)
                                                    .font(.system(size: 15, weight: option.selected ? .semibold : .regular))
                                                    .foregroundStyle(palette.foreground.color)
                                                Text(option.detail)
                                                    .font(.system(size: 12))
                                                    .foregroundStyle(palette.foregroundMuted.color)
                                                    .fixedSize(horizontal: false, vertical: true)
                                            }
                                            Spacer(minLength: 8)
                                            if option.selected {
                                                Image(systemName: "checkmark")
                                                    .font(.system(size: 13, weight: .semibold))
                                                    .foregroundStyle(palette.foreground.color)
                                                    .accessibilityHidden(true)
                                            }
                                        }
                                        .padding(.horizontal, 16)
                                        .padding(.vertical, 12)
                                        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                                        .contentShape(Rectangle())
                                    }
                                    .buttonStyle(GoatPlainChromeButtonStyle())
                                    .disabled(!option.enabled)
                                    .opacity(option.enabled ? 1 : 0.5)
                                    .accessibilityAddTraits(option.selected ? .isSelected : [])
                                }
                            }
                        }
                    }
                }
                .background(RNWorkspaceSurfaces.cardAlt(for: palette), in: RoundedRectangle(cornerRadius: 24, style: .continuous))
            }

            Text(routing.footer)
                .font(.system(size: 14))
                .foregroundStyle(palette.foregroundMuted.color)
                .fixedSize(horizontal: false, vertical: true)
                .padding(.horizontal, 8)
        }
    }
}

/// One environment (`ConnectionEnvironmentRow.tsx:123-239`): status dot, label, address and status; the chevron turns
/// when the row is open, and the open row shows Reconnect and Remove.
struct ConnectionsSheetRow: View {
    @Environment(\.locale) private var locale
    private func localized(_ text: GoatL10nSourceText) -> String {
        GoatL10n.sourceText(text, locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
    }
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
        let showsHalo = Self.showsHalo(record.status)
        return ZStack {
            if showsHalo {
                Circle()
                    .fill(color(tone).opacity(Self.haloAlpha(tone)))
                    .frame(width: ConnectionsSheetLayout.haloSize, height: ConnectionsSheetLayout.haloSize)
                    .opacity(ConnectionsSheetLayout.haloOpacity)
            }
            Circle()
                .fill(color(tone))
                .frame(width: ConnectionsSheetLayout.dotSize, height: ConnectionsSheetLayout.dotSize)
        }
        .frame(
            width: showsHalo ? ConnectionsSheetLayout.dotBox : ConnectionsSheetLayout.dotSize,
            height: ConnectionsSheetLayout.dotBox
        )
        .accessibilityHidden(true)
    }

    @Environment(\.goatPalette) private var palette
    let record: SettingsMachineRecord
    let expanded: Bool
    let onToggle: () -> Void
    let onReconnect: () -> Void
    let onRemove: () -> Void
    /// The sheet's model, for the open row's fields and diagnosis.
    var model: ConnectionsSheetModel?

    var body: some View {
        let diagnosis = expanded ? model?.diagnosis : nil
        let displayedDiagnosis = diagnosis?.localized(locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
        VStack(alignment: .leading, spacing: 12) {
            Button(action: onToggle) {
                HStack(spacing: 12) {
                    VStack(alignment: .leading, spacing: 2) {
                        HStack(spacing: 6) {
                            statusDot
                            Image(systemName: ConnectionsSheetLayout.machineSymbol)
                                .font(.system(size: 14))
                                .foregroundStyle(palette.foregroundMuted.color)
                                .accessibilityLabel(localized("Server"))
                            Text(record.label)
                                .font(.body.weight(.semibold))
                                .foregroundStyle(palette.foreground.color)
                                .lineLimit(1)
                        }
                        if !record.hostAddress.trimmingCharacters(in: .whitespaces).isEmpty {
                            Text(record.hostAddress).font(.caption).foregroundStyle(palette.foregroundMuted.color).lineLimit(1)
                        }
                        Text(displayedDiagnosis?.headline ?? record.statusText)
                            .font(.caption)
                            .foregroundStyle((record.status == .authExpired || diagnosis != nil ? palette.danger : palette.foregroundMuted).color)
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
            .accessibilityLabel(expanded ? localized("Collapse details for \(record.label)") : localized("Expand details for \(record.label)"))
            if expanded {
                if let diagnosis {
                    ConnectionsDiagnosisCard(host: record.label, diagnosis: diagnosis)
                }
                if let model {
                    ConnectionsEditFields(model: model)
                }
                HStack(spacing: 8) {
                    if let model, model.canEditExpanded {
                        saveButton(model)
                    } else {
                        Spacer()
                    }
                    Button(action: onReconnect) {
                        Image(systemName: "arrow.clockwise")
                            .font(.subheadline.weight(.medium))
                            .foregroundStyle(palette.iconMuted.color)
                            .frame(width: ConnectionsSheetLayout.actionSize, height: ConnectionsSheetLayout.actionSize)
                            .background(
                                RNWorkspaceSurfaces.isDark(palette) ? palette.card.color : palette.groupedCard.color,
                                in: RoundedRectangle(cornerRadius: 14, style: .continuous)
                            )
                            .overlay(
                                RoundedRectangle(cornerRadius: 14, style: .continuous)
                                    .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth)
                            )
                            .contentShape(Rectangle().inset(by: -ConnectionsSheetLayout.actionTargetOutset))
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(localized("Reconnect environment"))
                    Button(action: onRemove) {
                        Image(systemName: "trash")
                            .font(.subheadline.weight(.medium))
                            .foregroundStyle(palette.danger.color)
                            .frame(width: ConnectionsSheetLayout.actionSize, height: ConnectionsSheetLayout.actionSize)
                            .background(palette.danger.color.opacity(0.12), in: RoundedRectangle(cornerRadius: 14, style: .continuous))
                            .contentShape(Rectangle().inset(by: -ConnectionsSheetLayout.actionTargetOutset))
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(localized("Remove environment"))
                }
                .transition(.opacity)
            }
        }
        .animation(.easeInOut(duration: 0.25), value: expanded)
    }

    private func saveButton(_ model: ConnectionsSheetModel) -> some View {
        Button { Task { await model.saveEdits() } } label: {
            HStack(spacing: 6) {
                if model.isSavingEdits {
                    ProgressView().controlSize(.small).tint(palette.primaryForeground.color)
                }
                Text(localized("Save")).font(.subheadline.weight(.semibold))
            }
            .foregroundStyle(palette.primaryForeground.color)
            .frame(maxWidth: .infinity, minHeight: ConnectionsSheetLayout.actionSize)
            .background(palette.foreground.color, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
            .contentShape(Rectangle().inset(by: -ConnectionsSheetLayout.actionTargetOutset))
        }
        .buttonStyle(.plain)
        .disabled(!model.canSaveEdits)
        .opacity(model.canSaveEdits || model.isSavingEdits ? 1 : 0.4)
        .accessibilityLabel(localized("Save environment"))
    }
}

/// Label and address of the open row (RN `ConnectionFormField`). An account's machine shows who manages it instead.
struct ConnectionsEditFields: View {
    @Environment(\.locale) private var locale
    private func localized(_ text: GoatL10nSourceText) -> String {
        GoatL10n.sourceText(text, locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
    }
    @Environment(\.goatPalette) private var palette
    @Bindable var model: ConnectionsSheetModel

    var body: some View {
        if model.canEditExpanded {
            VStack(alignment: .leading, spacing: 12) {
                field(localized("Label")) {
                    TextField(localized("My MacBook"), text: $model.labelDraft)
                        .accessibilityLabel(localized("Label"))
                }
                field(localized("Address")) {
                    TextField("192.168.1.4:47021", text: $model.addressDraft)
                        .autocorrectionDisabled()
                        #if os(iOS)
                        .textInputAutocapitalization(.never)
                        .keyboardType(.URL)
                        #endif
                        .accessibilityLabel(localized("Address"))
                }
                if let error = model.editError {
                    Text(error)
                        .font(.caption)
                        .foregroundStyle(palette.danger.color)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            .disabled(model.isSavingEdits)
        } else if let note = model.managedNote {
            Text(note)
                .font(.subheadline)
                .foregroundStyle(palette.foregroundMuted.color)
                .fixedSize(horizontal: false, vertical: true)
        }
    }

    private func field(_ title: String, @ViewBuilder input: () -> some View) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(title)
                .font(.caption.weight(.medium))
                .foregroundStyle(palette.foregroundMuted.color)
                .accessibilityHidden(true)
            input()
                .font(.body)
                .foregroundStyle(palette.foreground.color)
                .padding(.horizontal, 12)
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                .background(
                    RNWorkspaceSurfaces.isDark(palette) ? palette.card.color : palette.groupedCard.color,
                    in: RoundedRectangle(cornerRadius: 14, style: .continuous)
                )
        }
    }
}

/// What failed, what to try and the facts for a report (RN `ConnectionDiagnosisDetails.tsx`).
struct ConnectionsDiagnosisCard: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.openURL) private var openURL
    @Environment(\.locale) private var locale
    let host: String
    let diagnosis: ConnectionDiagnosis
    @State private var copied = false

    var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        let displayed = diagnosis.localized(locale: effectiveLocale)
        VStack(alignment: .leading, spacing: 12) {
            VStack(alignment: .leading, spacing: 4) {
                ForEach(displayed.hops) { hop in
                    HStack(spacing: 8) {
                        Image(systemName: hop.result == .ok ? "checkmark" : hop.result == .failed ? "xmark" : "minus")
                            .font(.caption.weight(.semibold))
                            .frame(width: 14)
                            .accessibilityHidden(true)
                        Text(hop.result == .failed ? GoatL10n.sourceText("\(hop.label) · Failed", locale: effectiveLocale) : hop.result == .unchecked ? GoatL10n.sourceText("\(hop.label) · Not checked", locale: effectiveLocale) : hop.label)
                            .font(.subheadline)
                    }
                    .foregroundStyle((hop.result == .failed ? palette.danger : palette.foregroundMuted).color)
                }
            }
            VStack(alignment: .leading, spacing: 4) {
                Text(GoatL10n.sourceText("What to try", locale: effectiveLocale))
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(palette.foreground.color)
                ForEach(Array(displayed.steps.enumerated()), id: \.offset) { index, step in
                    Text("\(index + 1). \(step)")
                        .font(.subheadline)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            Text(displayed.facts.map { "\($0.label): \($0.value)" }.joined(separator: "\n"))
                .font(.caption.monospaced())
                .foregroundStyle(palette.foregroundMuted.color)
                .textSelection(.enabled)
                .fixedSize(horizontal: false, vertical: true)
            HStack(spacing: 8) {
                PairingPillButton(title: copied ? GoatL10n.sourceText("Copied", locale: effectiveLocale) : GoatL10n.sourceText("Copy diagnostics", locale: effectiveLocale), systemImage: "doc.on.doc") {
                    copied = SystemReportCopier().copy(diagnosis.reportText(host: host))
                }
                if diagnosis.suggestsLocalNetworkSettings {
                    PairingPillButton(title: GoatL10n.sourceText("Open Settings", locale: effectiveLocale), systemImage: "gearshape") {
                        #if os(iOS)
                        if let url = URL(string: UIApplication.openSettingsURLString) { openURL(url) }
                        #endif
                    }
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .onChange(of: diagnosis) { _, _ in copied = false }
    }
}
