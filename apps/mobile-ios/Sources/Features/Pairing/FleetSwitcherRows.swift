import SwiftUI

/// Copy and colors of one machine row (FleetSwitcherSheet.tsx:42-73,184-199; Android `values-ko/fleet_strings.xml`).
public enum FleetRowCopy {
    private static func pair(en: GoatL10nSourceText, ko: String, locale: Locale) -> String {
        GoatL10n.sourceText(en, ko: ko, locale: locale)
    }

    public static func statusLabel(_ status: FleetMachineStatus) -> String {
        statusLabel(status, locale: GoatL10n.activeLocale)
    }

    public static func statusLabel(_ status: FleetMachineStatus, locale: Locale) -> String {
        switch status {
        case .online: return pair(en: "Online", ko: "온라인", locale: locale)
        case .connecting: return pair(en: "Connecting", ko: "연결 중", locale: locale)
        case .sleeping: return pair(en: "Sleeping", ko: "절전", locale: locale)
        case .offline: return pair(en: "Offline", ko: "오프라인", locale: locale)
        case .switchedOff: return pair(en: "Switched off", ko: "꺼짐", locale: locale)
        case .error: return pair(en: "Error", ko: "오류", locale: locale)
        }
    }

    public static func metaLabel(_ machine: FleetMachineSummary) -> String {
        metaLabel(machine, locale: GoatL10n.activeLocale)
    }

    public static func metaLabel(_ machine: FleetMachineSummary, locale: Locale) -> String {
        if machine.waitingCount > 0 {
            return pair(
                en: "Needs you · \(machine.waitingCount)",
                ko: "확인 필요 · \(machine.waitingCount)",
                locale: locale
            )
        }
        if machine.runningCount > 0 {
            let status = statusLabel(machine.status, locale: locale)
            return pair(
                en: "\(status) · \(machine.runningCount) working",
                ko: "\(status) · \(machine.runningCount)개 작업 중",
                locale: locale
            )
        }
        return statusLabel(machine.status, locale: locale)
    }

    public static func sectionTitle(_ section: FleetSwitcherSectionKind) -> String {
        sectionTitle(section, locale: GoatL10n.activeLocale)
    }

    public static func sectionTitle(_ section: FleetSwitcherSectionKind, locale: Locale) -> String {
        switch section {
        case .pinned: return pair(en: "Pinned", ko: "고정됨", locale: locale)
        case .recent: return pair(en: "Recent", ko: "최근 사용", locale: locale)
        case .all: return pair(en: "All machines", ko: "전체 기기", locale: locale)
        }
    }

    public static func filterTitle(_ filter: FleetHealthFilter) -> String {
        filterTitle(filter, locale: GoatL10n.activeLocale)
    }

    public static func filterTitle(_ filter: FleetHealthFilter, locale: Locale) -> String {
        switch filter {
        case .all: return pair(en: "All", ko: "전체", locale: locale)
        case .needsYou: return pair(en: "Needs you", ko: "확인 필요", locale: locale)
        case .online: return pair(en: "Online", ko: "온라인", locale: locale)
        case .offline: return pair(en: "Offline", ko: "오프라인", locale: locale)
        }
    }

    public static func onlineCountLabel(online: Int, total: Int, locale: Locale = GoatL10n.activeLocale) -> String {
        pair(en: "\(online) of \(total) online", ko: "\(total)대 중 \(online)대 온라인", locale: locale)
    }

    public static func hubBadgeTitle(locale: Locale = GoatL10n.activeLocale) -> String {
        pair(en: "Hub", ko: "허브", locale: locale)
    }

    public static func pinAccessibilityLabel(
        machineLabel: String,
        isPinned: Bool,
        locale: Locale = GoatL10n.activeLocale
    ) -> String {
        if isPinned {
            return pair(en: "Unpin \(machineLabel)", ko: "\(machineLabel) 고정 해제", locale: locale)
        }
        return pair(en: "Pin \(machineLabel)", ko: "\(machineLabel) 고정", locale: locale)
    }

    public static func filterCount(_ filter: FleetHealthFilter, counts: FleetCounts) -> Int {
        switch filter {
        case .all: return counts.total
        case .needsYou: return counts.needsYou
        case .online: return counts.online
        case .offline: return counts.offline
        }
    }

    static func dotColor(_ machine: FleetMachineSummary, palette: GoatColorPalette) -> Color {
        if machine.waitingCount > 0 { return palette.attention.color }
        switch machine.status {
        case .online: return palette.statusOnline.color
        case .connecting: return palette.attention.color
        case .error: return palette.danger.color
        case .sleeping, .offline, .switchedOff: return palette.iconMuted.color
        }
    }

    static func metaColor(_ machine: FleetMachineSummary, palette: GoatColorPalette) -> Color {
        if machine.waitingCount > 0 { return palette.attention.color }
        if machine.status == .error { return palette.danger.color }
        return palette.foregroundMuted.color
    }
}

/// Offline-hub banner and its "Set as Hub" confirmation (FleetSwitcherSheet.tsx:273-302,345-372).
public struct FleetHubPrompt: Sendable, Equatable {
    public let hub: FleetMachineSummary
    public let standby: FleetMachineSummary

    public init(hub: FleetMachineSummary, standby: FleetMachineSummary) {
        self.hub = hub
        self.standby = standby
    }

    public var bannerTitle: String { bannerTitle(locale: GoatL10n.activeLocale) }
    public var bannerBody: String { bannerBody(locale: GoatL10n.activeLocale) }
    public var buttonTitle: String { buttonTitle(locale: GoatL10n.activeLocale) }
    public var alertTitle: String { alertTitle(locale: GoatL10n.activeLocale) }
    public static var cancelTitle: String { cancelTitle(locale: GoatL10n.activeLocale) }
    public static var confirmTitle: String { confirmTitle(locale: GoatL10n.activeLocale) }
    public var alertMessage: String { alertMessage(locale: GoatL10n.activeLocale) }

    public func bannerTitle(locale: Locale) -> String {
        OfflineHubRecoveryCopy.offlineTitle(hubLabel: hub.label, locale: locale)
    }

    public func bannerBody(locale: Locale) -> String {
        OfflineHubRecoveryCopy.standbyAvailableDetail(standbyLabel: standby.label, locale: locale)
    }

    public func buttonTitle(locale: Locale) -> String {
        OfflineHubRecoveryCopy.setAsHubAction(standbyLabel: standby.label, locale: locale)
    }

    public func alertTitle(locale: Locale) -> String {
        OfflineHubRecoveryCopy.confirmTitle(standbyLabel: standby.label, locale: locale)
    }

    public static func cancelTitle(locale: Locale) -> String {
        OfflineHubRecoveryCopy.cancelAction(locale: locale)
    }

    public static func confirmTitle(locale: Locale) -> String {
        OfflineHubRecoveryCopy.confirmSetAction(locale: locale)
    }

    public func alertMessage(locale: Locale) -> String {
        OfflineHubRecoveryCopy.confirmMessage(
            standbyLabel: standby.label,
            offlineHubLabel: hub.label,
            isSleepProne: MachineFormFactor.isSleepProne(standby.label),
            locale: locale
        )
    }
}

/// EN/KO copy for `OfflineHubRecoveryBannerView` matching Android `values[-ko]/threads_strings.xml`.
public enum OfflineHubRecoveryCopy {
    private static func pair(en: GoatL10nSourceText, ko: String, locale: Locale) -> String {
        GoatL10n.sourceText(en, ko: ko, locale: locale)
    }

    public static func fallbackHubLabel(locale: Locale = GoatL10n.activeLocale) -> String {
        pair(en: "Hub", ko: "허브", locale: locale)
    }

    public static func standbyTitle(standbyLabel: String, locale: Locale = GoatL10n.activeLocale) -> String {
        pair(
            en: "Connected through standby Hub \(standbyLabel)",
            ko: "대기 허브 \(standbyLabel)을(를) 통해 연결됨",
            locale: locale
        )
    }

    public static func offlineTitle(hubLabel: String, locale: Locale = GoatL10n.activeLocale) -> String {
        pair(en: "Hub (\(hubLabel)) is offline", ko: "허브(\(hubLabel))가 오프라인이에요", locale: locale)
    }

    public static func standbyAvailableDetail(standbyLabel: String, locale: Locale = GoatL10n.activeLocale) -> String {
        pair(
            en: "Switch to \(standbyLabel) now or promote it as your primary Hub.",
            ko: "지금 \(standbyLabel)(으)로 전환하거나 기본 허브로 승격할 수 있어요.",
            locale: locale
        )
    }

    public static func noStandbyDetail(locale: Locale = GoatL10n.activeLocale) -> String {
        pair(
            en: "Bring it back online or manage your saved machines.",
            ko: "기기를 다시 온라인으로 만들거나 저장된 기기를 관리해 주세요.",
            locale: locale
        )
    }

    public static func recoveryDetail(
        status: StandbyHubRecovery,
        offlineHubLabel: String,
        locale: Locale = GoatL10n.activeLocale
    ) -> String {
        switch status {
        case .offline:
            return pair(
                en: "\(offlineHubLabel) is offline. This phone moves back to it automatically when it returns.",
                ko: "\(offlineHubLabel)이(가) 오프라인이에요. 다시 연결되면 이 앱이 그 기기로 자동으로 돌아가요.",
                locale: locale
            )
        case .checking:
            return pair(
                en: "Checking whether \(offlineHubLabel) is back. This phone moves back to it automatically.",
                ko: "\(offlineHubLabel)이(가) 돌아왔는지 확인하고 있어요. 이 앱이 그 기기로 자동으로 돌아가요.",
                locale: locale
            )
        case .back:
            return pair(
                en: "\(offlineHubLabel) is back. Moving back to it shortly.",
                ko: "\(offlineHubLabel)이(가) 돌아왔어요. 곧 다시 전환해요.",
                locale: locale
            )
        }
    }

    public static func useStandbyAction(standbyLabel: String, locale: Locale = GoatL10n.activeLocale) -> String {
        pair(en: "Use \(standbyLabel)", ko: "\(standbyLabel) 사용", locale: locale)
    }

    public static func setAsHubAction(standbyLabel: String, locale: Locale = GoatL10n.activeLocale) -> String {
        pair(en: "Set \(standbyLabel) as Hub", ko: "\(standbyLabel)을(를) 허브로 설정", locale: locale)
    }

    public static func manageMachinesAction(locale: Locale = GoatL10n.activeLocale) -> String {
        pair(en: "Manage machines", ko: "기기 관리", locale: locale)
    }

    public static func confirmTitle(standbyLabel: String, locale: Locale = GoatL10n.activeLocale) -> String {
        pair(en: "Set \(standbyLabel) as Hub?", ko: "\(standbyLabel)을(를) 허브로 설정할까요?", locale: locale)
    }

    public static func confirmMessage(
        standbyLabel: String,
        offlineHubLabel: String,
        isSleepProne: Bool,
        locale: Locale = GoatL10n.activeLocale
    ) -> String {
        let base = pair(
            en: "Make \(standbyLabel) your primary Hub? \(offlineHubLabel) stays saved on this phone and will reconnect automatically when it returns.",
            ko: "\(standbyLabel)을(를) 기본 허브로 설정할까요? \(offlineHubLabel)은(는) 이 앱에 그대로 유지되며 돌아오면 자동으로 다시 연결돼요.",
            locale: locale
        )
        guard isSleepProne else { return base }
        let laptopWarning = pair(
            en: "Laptops sleep when closed. Hub works best on an always-on machine like a Mac Studio, Mac mini, or Linux server.",
            ko: "노트북은 덮개를 닫으면 잠자기에 들어가요. 허브는 Mac Studio, Mac mini, Linux 서버처럼 항상 켜져 있는 기기에 두는 게 가장 좋아요.",
            locale: locale
        )
        return "\(base)\n\n\(laptopWarning)"
    }

    public static func cancelAction(locale: Locale = GoatL10n.activeLocale) -> String {
        pair(en: "Cancel", ko: "취소", locale: locale)
    }

    public static func confirmSetAction(locale: Locale = GoatL10n.activeLocale) -> String {
        pair(en: "Set as Hub", ko: "허브로 설정하기", locale: locale)
    }
}

struct FleetSectionHeaderRow: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let section: FleetSwitcherSectionKind
    let count: Int

    var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        HStack {
            Text(FleetRowCopy.sectionTitle(section, locale: effectiveLocale))
                .font(.caption.weight(.medium))
            Spacer()
            Text("\(count)")
                .font(.caption)
                .monospacedDigit()
        }
        .foregroundStyle(palette.foregroundMuted.color)
        .padding(.horizontal, 16)
        .padding(.top, 16)
        .padding(.bottom, 6)
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(.isHeader)
    }
}

struct FleetAllMachinesRow: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let total: Int
    let online: Int
    let isSelected: Bool
    let onSelect: () -> Void

    var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        let allMachinesLabel = GoatL10n.string(.machinesAll, locale: effectiveLocale)
        Button(action: onSelect) {
            HStack(spacing: 12) {
                Circle().fill(palette.statusOnline.color).frame(width: 10, height: 10)
                VStack(alignment: .leading, spacing: 2) {
                    Text(allMachinesLabel)
                        .font(.subheadline.weight(.medium))
                        .foregroundStyle(palette.foreground.color)
                    Text(FleetRowCopy.onlineCountLabel(online: online, total: total, locale: effectiveLocale))
                        .font(.caption)
                        .monospacedDigit()
                        .foregroundStyle(palette.foregroundMuted.color)
                }
                Spacer(minLength: 0)
            }
            .padding(.horizontal, 14)
            .padding(.vertical, 10)
            .frame(minHeight: 52)
            .background(selectionBackground)
            .contentShape(RoundedRectangle(cornerRadius: 16, style: .continuous))
        }
        .buttonStyle(.plain)
        .padding(.horizontal, 12)
        .padding(.top, 8)
        .accessibilityLabel(allMachinesLabel)
        .accessibilityAddTraits(isSelected ? [.isButton, .isSelected] : .isButton)
    }

    private var selectionBackground: some View {
        RoundedRectangle(cornerRadius: 16, style: .continuous)
            .fill(isSelected ? RNWorkspaceSurfaces.threadSelected(for: palette) : Color.clear)
    }
}

struct FleetMachineRow: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let machine: FleetMachineSummary
    let isPinned: Bool
    let isSelected: Bool
    let isHub: Bool
    let onSelect: () -> Void
    let onTogglePin: (() -> Void)?

    var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        let meta = FleetRowCopy.metaLabel(machine, locale: effectiveLocale)
        HStack(spacing: 4) {
            Button(action: onSelect) {
                HStack(spacing: 12) {
                    Circle()
                        .fill(FleetRowCopy.dotColor(machine, palette: palette))
                        .frame(width: 10, height: 10)
                    VStack(alignment: .leading, spacing: 2) {
                        HStack(spacing: 6) {
                            Text(machine.label)
                                .font(.subheadline.weight(.medium))
                                .foregroundStyle(palette.foreground.color)
                                .lineLimit(1)
                                .truncationMode(.middle)
                            if isHub {
                                Text(FleetRowCopy.hubBadgeTitle(locale: effectiveLocale))
                                    .font(GoatTokens.Typography.badge)
                                    .foregroundStyle(palette.primaryForeground.color)
                                    .padding(.horizontal, 6)
                                    .padding(.vertical, 2)
                                    .background(Capsule().fill(palette.foreground.color))
                            }
                        }
                        Text(meta)
                            .font(.caption)
                            .monospacedDigit()
                            .foregroundStyle(FleetRowCopy.metaColor(machine, palette: palette))
                            .lineLimit(1)
                    }
                    Spacer(minLength: 0)
                }
                .padding(.horizontal, 14)
                .padding(.vertical, 10)
                .frame(minHeight: 54)
                .background(
                    RoundedRectangle(cornerRadius: 16, style: .continuous)
                        .fill(isSelected ? RNWorkspaceSurfaces.threadSelected(for: palette) : Color.clear)
                )
                .contentShape(RoundedRectangle(cornerRadius: 16, style: .continuous))
            }
            .buttonStyle(.plain)
            .accessibilityLabel("\(machine.label), \(meta)")
            .accessibilityAddTraits(isSelected ? [.isButton, .isSelected] : .isButton)

            if let onTogglePin {
                Button(action: onTogglePin) {
                    Image(systemName: isPinned ? "pin.slash" : "pin")
                        .font(.footnote)
                        .foregroundStyle(isPinned ? palette.foreground.color : palette.iconMuted.color)
                        .frame(width: 44, height: 44)
                        .contentShape(Circle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(
                    FleetRowCopy.pinAccessibilityLabel(
                        machineLabel: machine.label,
                        isPinned: isPinned,
                        locale: effectiveLocale
                    )
                )
                .accessibilityAddTraits(isPinned ? [.isButton, .isSelected] : .isButton)
            }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 2)
    }
}

struct FleetOfflineHubBanner: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let prompt: FleetHubPrompt
    let onPromote: () -> Void

    var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        VStack(alignment: .leading, spacing: 8) {
            Text(prompt.bannerTitle(locale: effectiveLocale))
                .font(.caption.weight(.semibold))
                .foregroundStyle(palette.foreground.color)
            Text(prompt.bannerBody(locale: effectiveLocale))
                .font(.caption)
                .foregroundStyle(palette.foregroundMuted.color)
            Button(action: onPromote) {
                Text(prompt.buttonTitle(locale: effectiveLocale))
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(palette.screen.color)
                    .padding(.horizontal, 16)
                    .frame(minHeight: 44)
                    .background(Capsule().fill(palette.foreground.color))
            }
            .buttonStyle(.plain)
        }
        .padding(12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(RoundedRectangle(cornerRadius: 16, style: .continuous).fill(RNWorkspaceSurfaces.cardAlt(for: palette)))
        .overlay(
            RoundedRectangle(cornerRadius: 16, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth)
        )
        .padding(.horizontal, 16)
        .padding(.top, 12)
    }
}

/// Honest offline-Hub recovery & standby failback banner (`S2-P1-9`), matching RN
/// `OfflineHubRecoveryBanner.tsx` and Android `OfflineHubRecoveryBanner.kt`.
public struct OfflineHubRecoveryBannerView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @State private var satisfiedDelayKey: String?
    @State private var confirmStandby: OfflineHubBannerEnvironment?

    public let catalogReady: Bool
    public let environments: [OfflineHubBannerEnvironment]
    public let preferredHubId: String?
    public let activeHubId: String?
    public let failedOver: Bool
    public let failbackProbeId: String?
    public let immediate: Bool
    public let contentInsets: EdgeInsets
    public let onSwitchToMachine: ((String) -> Void)?
    public let onPromoteToHub: ((String) -> Void)?
    public let onManageMachines: (() -> Void)?

    public init(
        catalogReady: Bool,
        environments: [OfflineHubBannerEnvironment],
        preferredHubId: String?,
        activeHubId: String? = nil,
        failedOver: Bool = false,
        failbackProbeId: String? = nil,
        immediate: Bool = false,
        contentInsets: EdgeInsets = EdgeInsets(),
        onSwitchToMachine: ((String) -> Void)? = nil,
        onPromoteToHub: ((String) -> Void)? = nil,
        onManageMachines: (() -> Void)? = nil
    ) {
        self.catalogReady = catalogReady
        self.environments = environments
        self.preferredHubId = preferredHubId
        self.activeHubId = activeHubId
        self.failedOver = failedOver
        self.failbackProbeId = failbackProbeId
        self.immediate = immediate
        self.contentInsets = contentInsets
        self.onSwitchToMachine = onSwitchToMachine
        self.onPromoteToHub = onPromoteToHub
        self.onManageMachines = onManageMachines
    }

    private var recovery: OfflineHubRecoveryState {
        FleetModel.evaluateOfflineHubRecovery(
            catalogReady: catalogReady,
            environments: environments,
            preferredHubId: preferredHubId,
            activeHubId: activeHubId,
            failedOver: failedOver
        )
    }

    private var delayKey: String {
        let active = recovery.kind != .none
        let skip = immediate || recovery.kind == .failedOverToStandby
        return "\(active)|\(skip)|\(recovery.kind.rawValue)|\(recovery.offlineHubId ?? "")"
    }

    public var body: some View {
        let state = recovery
        let active = state.kind != .none
        let key = delayKey
        let canShow = active && (immediate || state.kind == .failedOverToStandby || satisfiedDelayKey == key)
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        Group {
            if canShow {
                bannerContent(state: state, locale: effectiveLocale)
                    .padding(contentInsets)
            }
        }
        .task(id: key) {
            guard state.kind != .none else {
                satisfiedDelayKey = nil
                return
            }
            if immediate || state.kind == .failedOverToStandby {
                satisfiedDelayKey = key
                return
            }
            try? await Task.sleep(for: .milliseconds(Int64(FleetModel.offlineHubQuietResumeDelayMs)))
            if !Task.isCancelled {
                satisfiedDelayKey = key
            }
        }
        .alert(
            confirmStandby.map { OfflineHubRecoveryCopy.confirmTitle(standbyLabel: $0.label, locale: effectiveLocale) } ?? "",
            isPresented: Binding(get: { confirmStandby != nil }, set: { if !$0 { confirmStandby = nil } }),
            presenting: confirmStandby
        ) { target in
            Button(OfflineHubRecoveryCopy.cancelAction(locale: effectiveLocale), role: .cancel) {}
            Button(OfflineHubRecoveryCopy.confirmSetAction(locale: effectiveLocale)) {
                onPromoteToHub?(target.environmentId)
            }
        } message: { target in
            let offlineLabel = state.offlineHubLabel ?? OfflineHubRecoveryCopy.fallbackHubLabel(locale: effectiveLocale)
            Text(OfflineHubRecoveryCopy.confirmMessage(
                standbyLabel: target.label,
                offlineHubLabel: offlineLabel,
                isSleepProne: FleetModel.isSleepProneMachine(name: target.label, machineKind: target.machineKind),
                locale: effectiveLocale
            ))
        }
    }

    @ViewBuilder
    private func bannerContent(state: OfflineHubRecoveryState, locale: Locale) -> some View {
        let standby = state.recommendedStandby
        let offlineLabel = state.offlineHubLabel ?? OfflineHubRecoveryCopy.fallbackHubLabel(locale: locale)
        let onStandby = state.kind == .failedOverToStandby && standby != nil
        let preferredEnv = environments.first(where: { $0.environmentId == state.offlineHubId })
        let title: String = if onStandby, let standby {
            OfflineHubRecoveryCopy.standbyTitle(standbyLabel: standby.label, locale: locale)
        } else {
            OfflineHubRecoveryCopy.offlineTitle(hubLabel: offlineLabel, locale: locale)
        }
        let detail: String = if onStandby {
            OfflineHubRecoveryCopy.recoveryDetail(
                status: FleetModel.standbyHubRecovery(
                    preferredConnectionState: preferredEnv?.connectionState,
                    probing: state.offlineHubId != nil && failbackProbeId == state.offlineHubId
                ),
                offlineHubLabel: offlineLabel,
                locale: locale
            )
        } else if let standby {
            OfflineHubRecoveryCopy.standbyAvailableDetail(standbyLabel: standby.label, locale: locale)
        } else {
            OfflineHubRecoveryCopy.noStandbyDetail(locale: locale)
        }

        VStack(alignment: .leading, spacing: 10) {
            HStack(alignment: .top, spacing: 10) {
                Circle()
                    .fill((onStandby ? palette.foregroundMuted : palette.attention).color)
                    .frame(width: 8, height: 8)
                    .padding(.top, 5)
                    .accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 2) {
                    Text(title)
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(palette.foreground.color)
                    Text(detail)
                        .font(.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
            }
            actionRow(state: state, standby: standby, locale: locale)
        }
        .padding(14)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(RoundedRectangle(cornerRadius: 16, style: .continuous).fill(palette.groupedCard.color))
        .overlay(
            RoundedRectangle(cornerRadius: 16, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth)
        )
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("offline-hub-recovery-banner")
    }

    @ViewBuilder
    private func actionRow(
        state: OfflineHubRecoveryState,
        standby: OfflineHubBannerEnvironment?,
        locale: Locale
    ) -> some View {
        let showUse = standby != nil && onSwitchToMachine != nil && state.kind == .hubOfflineStandbyAvailable
        let showPromote = standby != nil && onPromoteToHub != nil
        let showManage = standby == nil && onManageMachines != nil
        if showUse || showPromote || showManage {
            PairingFlowLayout(spacing: 8, alignment: .leading) {
                if let standby, showUse {
                    Button { onSwitchToMachine?(standby.environmentId) } label: {
                        Text(OfflineHubRecoveryCopy.useStandbyAction(standbyLabel: standby.label, locale: locale))
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(palette.foreground.color)
                            .padding(.horizontal, 14)
                            .frame(minHeight: 44)
                            .background(Capsule().fill(palette.card.color))
                            .overlay(Capsule().strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth))
                    }
                    .buttonStyle(.plain)
                }
                if let standby, showPromote {
                    Button { confirmStandby = standby } label: {
                        Text(OfflineHubRecoveryCopy.setAsHubAction(standbyLabel: standby.label, locale: locale))
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(palette.primaryForeground.color)
                            .padding(.horizontal, 14)
                            .frame(minHeight: 44)
                            .background(Capsule().fill(palette.primary.color))
                    }
                    .buttonStyle(.plain)
                }
                if showManage {
                    Button { onManageMachines?() } label: {
                        Text(OfflineHubRecoveryCopy.manageMachinesAction(locale: locale))
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(palette.foreground.color)
                            .padding(.horizontal, 14)
                            .frame(minHeight: 44)
                            .background(Capsule().fill(palette.card.color))
                            .overlay(Capsule().strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth))
                    }
                    .buttonStyle(.plain)
                }
            }
        }
    }
}

/// Mounts `OfflineHubRecoveryBannerView` on `ThreadsTabView` with live preferred-Hub override
/// tracking, standby switchover, and automatic failback when the preferred Hub returns online (`S2-P1-9`).
struct ThreadsOfflineHubBannerHost: View {
    @Bindable var workspace: WorkspaceViewModel
    let machines: [MachineSummary]
    let onSelectMachine: (String) -> Void

    @State private var preferredHubID: String? = SettingsMachineDeviceOverridesStore.shared.selectedHubID
    @State private var activeStandbyHubID: String?
    @State private var hubFailedOver = false

    private var hubEnvironments: [OfflineHubBannerEnvironment] {
        machines.map(OfflineHubBannerEnvironment.from)
    }

    private var resolvedPreferredHubID: String? {
        FleetModel.selectHubEnvironmentId(environments: hubEnvironments, storedHubId: preferredHubID)
    }

    private var failoverSyncKey: String {
        let envs = hubEnvironments.map { "\($0.environmentId):\($0.connectionState)" }.joined(separator: ",")
        return "\(hubFailedOver)|\(resolvedPreferredHubID ?? "")|\(envs)"
    }

    var body: some View {
        let envs = hubEnvironments
        let preferred = resolvedPreferredHubID
        OfflineHubRecoveryBannerView(
            catalogReady: workspace.loadPhase == .loaded,
            environments: envs,
            preferredHubId: preferred,
            activeHubId: activeStandbyHubID,
            failedOver: hubFailedOver,
            contentInsets: EdgeInsets(top: 8, leading: 16, bottom: 0, trailing: 16),
            onSwitchToMachine: { standbyID in
                activeStandbyHubID = standbyID
                hubFailedOver = true
                onSelectMachine(standbyID)
                Task { await workspace.selectMachine(id: standbyID) }
            },
            onPromoteToHub: { standbyID in
                SettingsMachineDeviceOverridesStore.shared.setSelectedHubID(standbyID)
                preferredHubID = standbyID
                hubFailedOver = false
                activeStandbyHubID = nil
                onSelectMachine(standbyID)
                Task { await workspace.selectMachine(id: standbyID) }
            },
            onManageMachines: workspace.openEnvironmentSettingsAction
        )
        .onReceive(
            NotificationCenter.default.publisher(for: .goatMachineDeviceOverridesDidChange)
                .receive(on: DispatchQueue.main)
        ) { _ in
            let next = SettingsMachineDeviceOverridesStore.shared.selectedHubID
            if next != preferredHubID {
                preferredHubID = next
                if next == activeStandbyHubID {
                    hubFailedOver = false
                    activeStandbyHubID = nil
                }
            }
        }
        .onChange(of: failoverSyncKey) { _, _ in
            guard FleetModel.shouldFailbackToPreferredHub(
                preferredHubId: preferredHubID,
                environments: hubEnvironments,
                failedOver: hubFailedOver
            ), let backHub = resolvedPreferredHubID else { return }
            hubFailedOver = false
            activeStandbyHubID = nil
            onSelectMachine(backHub)
            Task { await workspace.selectMachine(id: backHub) }
        }
    }
}
