import SwiftUI

/// Paired-machine picker for an active new-thread draft (RN `NewTaskEnvironmentPickerRouteScreen`).
public struct NewTaskEnvironmentScreen: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.goatHaptics) private var haptics
    @Bindable private var flow: NewTaskFlowStore
    private let onBack: () -> Void
    private let onReplaceWithProjectPicker: (() -> Void)?

    @State private var switchingToEnvironmentId: String?
    @State private var expandedEnvironmentIDs: Set<String> = []
    @State private var reconnectingEnvironmentIDs: Set<String> = []

    public init(
        flow: NewTaskFlowStore,
        onBack: @escaping () -> Void,
        onReplaceWithProjectPicker: (() -> Void)? = nil
    ) {
        self.flow = flow
        self.onBack = onBack
        self.onReplaceWithProjectPicker = onReplaceWithProjectPicker
    }

    private var rows: [NewTaskEnvironmentPickerRow] {
        NewTaskEnvironmentPickerModel.buildRows(
            context: flow.context,
            activeRecord: flow.activeRecord,
            switchingToEnvironmentId: switchingToEnvironmentId,
            fleetClient: flow.client as? any GoatCoreNewTaskFleetClient
        )
    }

    private var flowAlertPresented: Binding<Bool> {
        Binding(
            get: { flow.alert != nil },
            set: { presented in
                if !presented { flow.alert = nil }
            }
        )
    }

    public var body: some View {
        let currentRows = rows
        ScrollView {
            VStack(spacing: GoatTokens.Layout.sectionSpacing) {
                if currentRows.isEmpty {
                    emptyView
                } else {
                    VStack(spacing: 0) {
                        ForEach(Array(currentRows.enumerated()), id: \.element.id) { index, row in
                            if index > 0 {
                                Rectangle()
                                    .fill(palette.hairlineColor)
                                    .frame(height: GoatTokens.Layout.hairlineWidth)
                            }
                            environmentRow(row)
                        }
                    }
                    .background(palette.card.color)
                    .clipShape(RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous))
                }
            }
            .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
            .padding(.top, 16)
            .padding(.bottom, 24)
        }
        .scrollIndicators(.hidden)
        #if os(iOS)
        .navigationBarTitleDisplayMode(.inline)
        #endif
        .background(palette.sheet.color.ignoresSafeArea())
        .navigationTitle(GoatL10n.sourceText("Environment"))
        .task {
            await flow.reloadIfNeeded()
        }
        .alert(flow.alert?.title ?? "", isPresented: flowAlertPresented) {
            Button(GoatL10n.sourceText("OK"), role: .cancel) { flow.alert = nil }
        } message: {
            if let message = flow.alert?.message {
                Text(message)
            }
        }
    }

    private func environmentRow(_ row: NewTaskEnvironmentPickerRow) -> some View {
        let isExpanded = !row.isFleet && expandedEnvironmentIDs.contains(row.id)
        let isReconnecting = reconnectingEnvironmentIDs.contains(row.id)
        let isDimmed = row.isFleet && row.isDisabled && !row.isSwitching

        return VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 0) {
                Button {
                    select(row)
                } label: {
                    HStack(spacing: 12) {
                        Image(systemName: row.symbolName)
                            .font(.system(size: 18, weight: .medium))
                            .foregroundStyle(palette.iconMuted.color)
                            .frame(width: 24, height: 24)
                            .accessibilityHidden(true)

                        VStack(alignment: .leading, spacing: 4) {
                            Text(row.label)
                                .font(GoatTokens.Typography.rowTitle)
                                .foregroundStyle(palette.foreground.color)
                                .lineLimit(1)

                            HStack(spacing: 6) {
                                Circle()
                                    .fill(statusDotColor(for: row.status))
                                    .frame(width: 6, height: 6)
                                    .accessibilityHidden(true)
                                Text(row.statusLabel)
                                    .font(GoatTokens.Typography.caption)
                                    .foregroundStyle(palette.foregroundMuted.color)
                                    .lineLimit(2)
                            }
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)

                        if row.isSwitching {
                            ProgressView()
                                .controlSize(.small)
                        } else if row.isSelected {
                            Image(systemName: "checkmark")
                                .font(.system(size: 16, weight: .semibold))
                                .foregroundStyle(palette.icon.color)
                                .accessibilityHidden(true)
                        }
                    }
                    .padding(.leading, 16)
                    .padding(.trailing, row.isFleet ? 16 : 8)
                    .padding(.vertical, 12)
                    .frame(minHeight: 64)
                    .contentShape(Rectangle())
                }
                .buttonStyle(GoatPlainChromeButtonStyle())
                .disabled(row.isDisabled)
                .opacity(isDimmed ? 0.5 : 1)
                .accessibilityLabel("\(row.label), \(row.statusLabel)")
                .accessibilityAddTraits(row.isSelected ? [.isButton, .isSelected] : [.isButton])

                if !row.isFleet {
                    Button {
                        if isExpanded {
                            expandedEnvironmentIDs.remove(row.id)
                        } else {
                            expandedEnvironmentIDs.insert(row.id)
                        }
                    } label: {
                        Image(systemName: isExpanded ? "chevron.up" : "chevron.down")
                            .font(.system(size: 13, weight: .semibold))
                            .foregroundStyle(palette.iconMuted.color)
                            .frame(minWidth: GoatTokens.Layout.minTouchTarget, minHeight: GoatTokens.Layout.minTouchTarget)
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(GoatPlainChromeButtonStyle())
                    .accessibilityLabel(isExpanded ? GoatL10n.sourceText("Hide connection details for \(row.label)") : GoatL10n.sourceText("Show connection details for \(row.label)"))
                }
            }

            if isExpanded {
                VStack(alignment: .leading, spacing: 10) {
                    Text(row.statusLabel)
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                    if row.canReconnect {
                        GoatSecondaryButton(isReconnecting ? GoatL10n.sourceText("Reconnecting…") : GoatL10n.sourceText("Reconnect now")) {
                            reconnect(row.id)
                        }
                        .disabled(isReconnecting)
                    }
                }
                .padding(.horizontal, 16)
                .padding(.bottom, 14)
            }
        }
    }

    private var emptyView: some View {
        VStack(spacing: 12) {
            if flow.isLoadingContext {
                ProgressView()
                    .tint(palette.iconMuted.color)
                Text(GoatL10n.sourceText("Loading environments"))
                    .font(GoatTokens.Typography.body)
                    .foregroundStyle(palette.foregroundMuted.color)
            } else {
                Text(flow.contextLoadError ?? GoatL10n.sourceText("No environments available"))
                    .font(GoatTokens.Typography.body)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .multilineTextAlignment(.center)
            }
        }
        .frame(maxWidth: .infinity)
        .padding(.horizontal, 24)
        .padding(.vertical, 32)
        .background(palette.card.color)
        .clipShape(RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous))
    }

    private func statusDotColor(for status: NewTaskEnvironmentStatus) -> Color {
        switch status {
        case .online:
            return palette.statusOnline.color
        case .connecting:
            return palette.attention.color
        case .offline, .switchedOff, .updateNeeded:
            return palette.iconMuted.color
        }
    }

    private func select(_ row: NewTaskEnvironmentPickerRow) {
        guard switchingToEnvironmentId == nil, !row.isDisabled else { return }
        haptics?.selectionTick()
        switchingToEnvironmentId = row.id
        Task {
            defer { switchingToEnvironmentId = nil }
            switch await flow.selectEnvironmentOutcome(environmentId: row.id) {
            case .switched:
                onBack()
            case .chooseProject:
                if let onReplaceWithProjectPicker {
                    onReplaceWithProjectPicker()
                } else {
                    flow.openRoute(.newTaskProject(defaultMachine: false))
                }
            case .failed:
                break
            }
        }
    }

    private func reconnect(_ environmentId: String) {
        guard !reconnectingEnvironmentIDs.contains(environmentId) else { return }
        reconnectingEnvironmentIDs.insert(environmentId)
        Task {
            defer { reconnectingEnvironmentIDs.remove(environmentId) }
            await flow.reconnect(environmentId: environmentId)
        }
    }
}

extension NewTaskFlowStore {
    /// "Reconnect now" in the computer picker. A failure is shown over the picker, and the list is read again either way.
    func reconnect(environmentId: String) async {
        do {
            _ = try await client.reconnectMachine(id: environmentId)
        } catch is CancellationError {
            // Nobody waits for the answer any more.
        } catch {
            alert = NewTaskFlowAlert(title: NewTaskReconnectCopy.failedTitle(), message: SettingsHostErrorText.message(error))
        }
        await refreshContext()
    }
}

enum NewTaskReconnectCopy {
    static func failedTitle(locale: Locale = GoatL10n.activeLocale) -> String {
        BotL10n.text(locale, en: "Could not reconnect", de: "Verbindung nicht wiederhergestellt", es: "No se pudo reconectar",
                     fr: "Reconnexion impossible", ja: "再接続できませんでした", ko: "다시 연결하지 못했습니다", ptBR: "Não foi possível reconectar",
                     ru: "Не удалось подключиться снова", zh: "无法重新连接")
    }
}
