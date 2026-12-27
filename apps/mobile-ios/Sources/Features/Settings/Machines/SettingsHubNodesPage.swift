import SwiftUI

/// Hub devices screen matching RN SettingsHubNodesRouteScreen.tsx + SettingsHubNodes--default.png.
public struct SettingsHubNodesPage: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Bindable private var model: SettingsHubNodesViewModel
    @State private var expandedSetupNodeIDs: Set<String> = []

    public init(model: SettingsHubNodesViewModel) {
        self.model = model
    }

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    public var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 16) {
                if model.showsHubChooser {
                    hubChooserSection
                }

                if let target = model.selectedTarget {
                    Text(GoatL10n.sourceText("Hub: \(target.label)", locale: effectiveLocale))
                        .font(.subheadline.weight(.medium))
                        .foregroundStyle(palette.foreground.color)
                }

                if let emptyMessage = model.emptyOrDisconnectedMessage(locale: effectiveLocale) {
                    Text(emptyMessage)
                        .font(.subheadline)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .fixedSize(horizontal: false, vertical: true)
                } else if let snapshot = model.snapshot {
                    hubContent(snapshot)
                } else if model.loading {
                    Text(GoatL10n.string(.commonLoading, locale: effectiveLocale) + "…")
                        .goatFont(.body)
                        .foregroundStyle(palette.foregroundMuted.color)
                } else if let error = model.actionError {
                    VStack(alignment: .leading, spacing: 10) {
                        Text(error)
                            .goatFont(.body)
                            .foregroundStyle(palette.danger.color)
                            .fixedSize(horizontal: false, vertical: true)
                        Button {
                            Task { await model.refreshSelectedHub() }
                        } label: {
                            SettingsOutlinedPillLabel(title: GoatL10n.string(.actionRetry, locale: effectiveLocale), compact: true)
                        }
                        .buttonStyle(.plain)
                    }
                    .padding(16)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(palette.card.color)
                    .clipShape(RoundedRectangle(cornerRadius: 16, style: .continuous))
                }
            }
            .padding(.horizontal, 20)
            .padding(.top, 16)
            .padding(.bottom, 40)
        }
        .background(palette.screen.color)
        #if os(iOS)
        .navigationBarTitleDisplayMode(.inline)
        #endif
        .navigationTitle(SettingsRouteName.settingsHubNodes.localizedTitle(locale: effectiveLocale))
        .tint(palette.primary.color)
        .alert(model.removeConfirm?.title ?? "", isPresented: Binding(
            get: { model.removeConfirm != nil }, set: { if !$0 { model.cancelRemoveNode() } }
        ), presenting: model.removeConfirm) { prompt in
            Button(prompt.cancelTitle, role: .cancel) { model.cancelRemoveNode() }
            Button(prompt.confirmTitle, role: .destructive) { Task { await model.confirmRemoveNode(prompt) } }
        } message: { prompt in
            Text(prompt.message)
        }
        .task { await model.load() }
    }

    private var hubChooserSection: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(GoatL10n.sourceText("Choose a hub", locale: effectiveLocale))
                .font(.footnote.weight(.medium))
                .foregroundStyle(palette.foregroundMuted.color)
            ForEach(model.targets) { target in
                let selected = model.selectedTarget?.id == target.id
                Button {
                    Task { await model.selectHub(target.id) }
                } label: {
                    HStack {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(target.label)
                                .font(.subheadline.weight(.semibold))
                                .foregroundStyle(palette.foreground.color)
                            Text(target.connected ? GoatL10n.sourceText("Connected", locale: effectiveLocale) : GoatL10n.sourceText("Not connected", locale: effectiveLocale))
                                .font(.caption)
                                .foregroundStyle(palette.foregroundMuted.color)
                        }
                        Spacer()
                        if selected {
                            Image(systemName: "checkmark")
                                .font(.footnote.weight(.semibold))
                                .foregroundStyle(palette.foreground.color)
                        }
                    }
                    .padding(14)
                    .background(palette.card.color)
                    .clipShape(RoundedRectangle(cornerRadius: 14, style: .continuous))
                    .overlay(
                        RoundedRectangle(cornerRadius: 14, style: .continuous)
                            .strokeBorder(selected ? palette.foreground.color : palette.border.color, lineWidth: 1)
                    )
                }
                .buttonStyle(.plain)
                .accessibilityAddTraits(selected ? [.isSelected] : [])
            }
        }
    }

    @ViewBuilder
    private func hubContent(_ snapshot: SettingsHubNodesSnapshot) -> some View {
        // Card 1: Hub access notice (SettingsHubNodes--default.png)
        if let access = snapshot.accessNotice {
            VStack(alignment: .leading, spacing: 6) {
                Text(access.title(locale: effectiveLocale))
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(palette.foreground.color)
                Text(access.body(hubLabel: snapshot.hubLabel, locale: effectiveLocale))
                    .font(.subheadline)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .fixedSize(horizontal: false, vertical: true)
                if access.showsScanNewQR && model.canScanNewQR {
                    Button {
                        model.scanNewQR()
                    } label: {
                        SettingsPrimaryPillLabel(title: GoatL10n.sourceText("Scan new QR", locale: effectiveLocale), compact: true)
                    }
                    .buttonStyle(.plain)
                    .padding(.top, 4)
                }
            }
            .padding(16)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(palette.card.color)
            .clipShape(RoundedRectangle(cornerRadius: 16, style: .continuous))
        }

        // Inline guidance text
        Text(GoatL10n.sourceText("Add devices from the hub's Settings on desktop or web.", locale: effectiveLocale))
            .font(.subheadline)
            .foregroundStyle(palette.foregroundMuted.color)
            .fixedSize(horizontal: false, vertical: true)

        // Card 2: Join new cloud machines
        VStack(alignment: .leading, spacing: 6) {
            Toggle(isOn: Binding(
                get: { snapshot.autoJoinCloudMachines },
                set: { next in Task { await model.setAutoJoinCloudMachines(next) } }
            )) {
                Text(GoatL10n.sourceText("Join new cloud machines", locale: effectiveLocale))
                    .font(.subheadline.weight(.medium))
                    .foregroundStyle(palette.foreground.color)
            }
            .tint(palette.primary.color)
            Text(GoatL10n.sourceText("A cloud machine this hub creates joins as a Child the first time it is used: GOAT installs OpenCodex and Codex, links it, and verifies one request through Home. Off: new machines stay standalone, and linked ones stay linked.", locale: effectiveLocale))
                .font(.subheadline)
                .foregroundStyle(palette.foregroundMuted.color)
                .fixedSize(horizontal: false, vertical: true)
        }
        .padding(16)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(palette.card.color)
        .clipShape(RoundedRectangle(cornerRadius: 16, style: .continuous))

        // Card 3: Attach disposable machines
        VStack(alignment: .leading, spacing: 8) {
            switch snapshot.disposable {
            case .unsupported:
                Text(GoatL10n.sourceText("Attach disposable machines", locale: effectiveLocale))
                    .font(.subheadline.weight(.medium))
                    .foregroundStyle(palette.foreground.color)
                Text(GoatL10n.sourceText("Update GOAT on this hub to attach disposable machines.", locale: effectiveLocale))
                    .font(.subheadline)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .fixedSize(horizontal: false, vertical: true)
            case let .available(enabled, capSummary, consentText, machines, error):
                Toggle(isOn: Binding(
                    get: { enabled },
                    set: { next in Task { await model.setAttachDisposableMachines(next) } }
                )) {
                    Text(GoatL10n.sourceText("Attach disposable machines", locale: effectiveLocale))
                        .font(.subheadline.weight(.medium))
                        .foregroundStyle(palette.foreground.color)
                }
                .tint(palette.primary.color)
                if let capSummary {
                    Text(capSummary).font(.caption).foregroundStyle(palette.foregroundMuted.color)
                }
                if let consentText {
                    Text(consentText).font(.caption).foregroundStyle(palette.foregroundMuted.color)
                }
                ForEach(machines) { machine in
                    VStack(alignment: .leading, spacing: 2) {
                        Text("\(machine.name) · \(machine.message)")
                            .font(.caption.weight(.medium))
                            .foregroundStyle(palette.foreground.color)
                        Text(machine.stillInPen ? GoatL10n.sourceText("\(machine.ownerLabel) · Still in Pen", locale: effectiveLocale) : machine.ownerLabel)
                            .font(.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                }
                if let error {
                    Text(error).font(.caption).foregroundStyle(palette.danger.color)
                }
                Button {
                    Task { await model.refreshDisposableMachines() }
                } label: {
                    SettingsOutlinedPillLabel(title: GoatL10n.sourceText("Refresh machines", locale: effectiveLocale), compact: true)
                }
                .buttonStyle(.plain)
            }
        }
        .padding(16)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(palette.card.color)
        .clipShape(RoundedRectangle(cornerRadius: 16, style: .continuous))

        // Conditional GOAT Connect hub proxy card
        if let connectProxy = snapshot.connectProxyEnabled {
            VStack(alignment: .leading, spacing: 6) {
                Toggle(isOn: Binding(
                    get: { connectProxy },
                    set: { next in Task { await model.setConnectProxy(next) } }
                )) {
                    Text(GoatL10n.sourceText("Allow GOAT Connect devices to reach hub devices", locale: effectiveLocale))
                        .font(.subheadline.weight(.medium))
                        .foregroundStyle(palette.foreground.color)
                }
                .tint(palette.primary.color)
                Text(GoatL10n.sourceText("Routes device traffic through this hub for paired GOAT Connect clients.", locale: effectiveLocale))
                    .font(.subheadline)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
            .padding(16)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(palette.card.color)
            .clipShape(RoundedRectangle(cornerRadius: 16, style: .continuous))
        }

        // Unsupported hub device list vs Check all
        if !snapshot.supportsDeviceList {
            Text(GoatL10n.sourceText("This hub runs an older GOAT without a device list. Update GOAT on the hub to manage its devices here.", locale: effectiveLocale))
                .font(.subheadline)
                .foregroundStyle(palette.foregroundMuted.color)
                .fixedSize(horizontal: false, vertical: true)
        } else {
            Button {
                Task { await model.checkAll() }
            } label: {
                SettingsOutlinedPillLabel(title: model.checkingAll ? GoatL10n.sourceText("Checking…", locale: effectiveLocale) : GoatL10n.sourceText("Check all", locale: effectiveLocale), compact: true)
            }
            .buttonStyle(.plain)
            .disabled(model.checkingAll)
        }

        if let error = model.actionError ?? snapshot.errorText {
            Text(error)
                .font(.subheadline)
                .foregroundStyle(palette.danger.color)
                .fixedSize(horizontal: false, vertical: true)
        }

        if let relayWarning = snapshot.relayWarning {
            Text(relayWarning)
                .font(.subheadline)
                .foregroundStyle(palette.warning.color)
                .fixedSize(horizontal: false, vertical: true)
        }

        if let openCodexError = snapshot.openCodexLinkError {
            VStack(alignment: .leading, spacing: 10) {
                Text(openCodexError)
                    .font(.subheadline)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .fixedSize(horizontal: false, vertical: true)
                Button {
                    Task { await model.refreshSelectedHub() }
                } label: {
                    Text(GoatL10n.string(.actionRetry, locale: effectiveLocale))
                        .goatFont(.body, emphasized: true)
                        .foregroundStyle(palette.foreground.color)
                        .padding(.horizontal, 16)
                        .padding(.vertical, 10)
                        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                        .background(palette.card.color)
                        .clipShape(Capsule())
                }
                .buttonStyle(.plain)
            }
        }

        ForEach(snapshot.importNotices) { notice in
            HStack(alignment: .top, spacing: 10) {
                Text(notice.text)
                    .font(.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .fixedSize(horizontal: false, vertical: true)
                Spacer()
                Button {
                    Task { await model.dismissNotice(notice.id) }
                } label: {
                    SettingsOutlinedPillLabel(title: GoatL10n.string(.actionDismiss, locale: effectiveLocale), compact: true)
                }
                .buttonStyle(.plain)
            }
            .padding(14)
            .background(palette.card.color)
            .clipShape(RoundedRectangle(cornerRadius: 14, style: .continuous))
        }

        if snapshot.nodes.isEmpty {
            Text(model.loading ? GoatL10n.string(.commonLoading, locale: effectiveLocale) + "…" : GoatL10n.sourceText("No devices added yet.", locale: effectiveLocale))
                .goatFont(.body)
                .foregroundStyle(palette.foregroundMuted.color)
        } else {
            ForEach(snapshot.nodes) { node in
                nodeCard(node)
            }
        }
    }

    private func nodeCard(_ node: SettingsHubNodeRow) -> some View {
        let busy = model.busyNodeIDs.contains(node.id)
        return VStack(alignment: .leading, spacing: 10) {
            HStack(alignment: .center, spacing: 8) {
                Circle()
                    .fill((node.isOnline ? palette.statusOnline : palette.iconMuted).color)
                    .frame(width: 8, height: 8)
                Text(node.label)
                    .font(.headline)
                    .foregroundStyle(palette.foreground.color)
                Spacer()
                Text(node.status)
                    .font(.caption.weight(.medium))
                    .foregroundStyle(palette.foregroundMuted.color)
            }
            if let transport = node.transportSummary {
                Text(transport).font(.caption).foregroundStyle(palette.foregroundMuted.color)
            }
            if let routes = node.routesSummary {
                Text(routes).font(.caption).foregroundStyle(palette.foregroundMuted.color)
            }
            if let lastSeen = node.lastSeenText {
                Text(lastSeen).font(.caption).foregroundStyle(palette.foregroundMuted.color)
            }
            if !node.classBadges.isEmpty {
                SettingsWrapFlowLayout(spacing: 6, lineSpacing: 6) {
                    ForEach(node.classBadges, id: \.self) { badge in
                        SettingsBadgePill(text: badge, tone: .neutral)
                    }
                }
            }
            if !node.facts.isEmpty {
                Text(node.facts.joined(separator: " · "))
                    .font(.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
            if !node.missingCLIs.isEmpty {
                Text(GoatL10n.sourceText("Missing tools: \(node.missingCLIs.joined(separator: ", "))", locale: effectiveLocale))
                    .font(.caption)
                    .foregroundStyle(palette.warning.color)
            }
            if let childOptIn = node.childOptIn {
                Toggle(GoatL10n.sourceText("Join as OpenCodex Child after each SSH setup", locale: effectiveLocale), isOn: Binding(
                    get: { childOptIn },
                    set: { next in Task { await model.setChildOptIn(nodeID: node.id, enabled: next) } }
                ))
                .font(.subheadline)
                .tint(palette.primary.color)
            }
            if let setup = node.childSetup {
                childSetupBlock(nodeID: node.id, setup: setup, busy: busy)
            }
            SettingsWrapFlowLayout(spacing: 8, lineSpacing: 8) {
                Button {
                    Task { await model.checkNode(node.id) }
                } label: {
                    SettingsOutlinedPillLabel(title: GoatL10n.sourceText("Check", locale: effectiveLocale), compact: true)
                }
                .buttonStyle(.plain)
                .disabled(busy)

                if node.removable {
                    Button {
                        model.requestRemoveNode(node.id, locale: effectiveLocale)
                    } label: {
                        SettingsOutlinedPillLabel(title: GoatL10n.string(.actionRemove, locale: effectiveLocale), compact: true)
                    }
                    .buttonStyle(.plain)
                    .disabled(busy)
                }
            }
            if let note = node.nonRemovableNote {
                Text(note).font(.caption).foregroundStyle(palette.foregroundMuted.color)
            }
        }
        .padding(16)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(palette.card.color)
        .clipShape(RoundedRectangle(cornerRadius: 16, style: .continuous))
    }

    private func childSetupBlock(nodeID: String, setup: SettingsHubChildSetupState, busy: Bool) -> some View {
        let expanded = expandedSetupNodeIDs.contains(nodeID)
        let toneColor: Color = switch setup.tone {
        case .neutral: palette.foreground.color
        case .success: palette.statusOnline.color
        case .warning: palette.warning.color
        case .danger: palette.danger.color
        }
        return VStack(alignment: .leading, spacing: 6) {
            Text(setup.statusLabel)
                .font(.caption.weight(.semibold))
                .foregroundStyle(toneColor)
            if let detail = setup.detail {
                Text(detail).font(.caption).foregroundStyle(palette.foregroundMuted.color)
            }
            if let verified = setup.verifiedText {
                Text(verified).font(.caption).foregroundStyle(palette.foregroundMuted.color)
            }
            if !setup.steps.isEmpty {
                Button {
                    if expanded { expandedSetupNodeIDs.remove(nodeID) } else { expandedSetupNodeIDs.insert(nodeID) }
                } label: {
                    Text(expanded ? GoatL10n.sourceText("Hide setup steps", locale: effectiveLocale) : GoatL10n.sourceText("Show setup steps", locale: effectiveLocale))
                        .font(.caption.weight(.medium))
                        .foregroundStyle(palette.foreground.color)
                }
                .buttonStyle(.plain)
                if expanded {
                    ForEach(setup.steps) { step in
                        HStack {
                            Text(step.label).font(.caption).foregroundStyle(palette.foreground.color)
                            Spacer()
                            Text(GoatL10n.sourceText(GoatL10nSourceText(stringLiteral: step.status.rawValue), locale: effectiveLocale)).font(.caption).foregroundStyle(palette.foregroundMuted.color)
                        }
                    }
                }
            }
            if let actionTitle = setup.actionTitle {
                Button {
                    Task { await model.triggerChildSetup(nodeID: nodeID) }
                } label: {
                    SettingsPrimaryPillLabel(title: actionTitle, compact: true)
                }
                .buttonStyle(.plain)
                .disabled(busy)
            }
            if let note = setup.note {
                Text(note).font(.caption).foregroundStyle(palette.foregroundMuted.color)
            }
            if let error = setup.error {
                Text(error).font(.caption).foregroundStyle(palette.danger.color)
            }
        }
        .padding(12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(palette.screen.color)
        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
    }
}
