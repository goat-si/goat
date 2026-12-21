import Foundation
import Observation
import SwiftUI

/// Observable per-ViewModel companion owning serialized model-switch fencing, anti-snap-back
/// guards, and `deferred_bot_switch` tracking (Host `actor/switch.rs:57-105`,
/// RN `GoatBotDeferredSwitch.tsx:23-89`). Stored weakly per `GoatBotFullViewModel` to keep
/// `GoatBotFullViewModel.swift` strictly under the 600-line design-gate cap.
@MainActor
@Observable
final class GoatBotModelSwitchState {
    var requestSeq: UInt64 = 0
    var inFlightCount: Int = 0
    var lastCommittedModelState: GoatBotModelState?
    var lastCommittedAt: Date?
    var baselineBeforeChain: GoatBotModelState?
    var runningProviderInstanceID: String?
    var queuedActionsInFlight: Set<String> = []
    @ObservationIgnored var chainTask: Task<Void, Never>?

    func reset() {
        chainTask?.cancel()
        chainTask = nil
        requestSeq = 0
        inFlightCount = 0
        lastCommittedModelState = nil
        lastCommittedAt = nil
        baselineBeforeChain = nil
        runningProviderInstanceID = nil
        queuedActionsInFlight.removeAll()
    }
}

@MainActor
private enum GoatBotModelSwitchStateRegistry {
    private static let table = NSMapTable<AnyObject, GoatBotModelSwitchState>.weakToStrongObjects()

    static func state(for model: GoatBotFullViewModel) -> GoatBotModelSwitchState {
        if let existing = table.object(forKey: model) { return existing }
        let fresh = GoatBotModelSwitchState()
        table.setObject(fresh, forKey: model)
        return fresh
    }
}

extension GoatBotFullViewModel {
    private static let postCommitSnapshotFenceSeconds: TimeInterval = 2.0

    var modelSwitchState: GoatBotModelSwitchState {
        GoatBotModelSwitchStateRegistry.state(for: self)
    }

    var currentModelSwitchSeq: UInt64 {
        modelSwitchState.requestSeq
    }

    func resetModelSwitchStateForChatSwitch() {
        modelSwitchState.reset()
    }

    func recordAcceptedSnapshotModelState() {
        let state = modelSwitchState
        state.lastCommittedModelState = nil
        state.lastCommittedAt = nil
    }

    func shouldIgnoreSnapshotModelState(
        _ snapshotModel: GoatBotModelState?,
        startedModelSwitchSeq: UInt64?
    ) -> Bool {
        guard let snapshotModel else { return true }
        let state = modelSwitchState
        if state.inFlightCount > 0 { return true }
        if let startedModelSwitchSeq, startedModelSwitchSeq < state.requestSeq { return true }
        if let committed = state.lastCommittedModelState, let committedAt = state.lastCommittedAt {
            let matchesCommitted = snapshotModel.configuration.modelID == committed.configuration.modelID
                && Self.sameProviderSelection(
                    lhsInstanceID: snapshotModel.configuration.providerInstanceID,
                    lhsProviderID: snapshotModel.providerID,
                    rhsInstanceID: committed.configuration.providerInstanceID,
                    rhsProviderID: committed.providerID
                )
            if matchesCommitted {
                state.lastCommittedAt = nil
                return false
            }
            if now().timeIntervalSince(committedAt) < Self.postCommitSnapshotFenceSeconds {
                return true
            }
        }
        return false
    }

    func syncRunningProviderState(turnRunning: Bool, snapshotProviderInstanceID: String?) {
        let state = modelSwitchState
        guard turnRunning else {
            state.runningProviderInstanceID = nil
            return
        }
        if let explicit = snapshotProviderInstanceID?.trimmingCharacters(in: .whitespacesAndNewlines),
           !explicit.isEmpty {
            state.runningProviderInstanceID = explicit
            return
        }
        if state.runningProviderInstanceID == nil {
            let current = activeModelState ?? bot?.modelState
            let inferred = current?.configuration.providerInstanceID?.trimmingCharacters(in: .whitespacesAndNewlines)
            if let inferred, !inferred.isEmpty {
                state.runningProviderInstanceID = inferred
            } else if let provider = current?.providerID?.trimmingCharacters(in: .whitespacesAndNewlines), !provider.isEmpty {
                state.runningProviderInstanceID = provider
            }
        }
    }

    /// Non-nil while a turn is actively running on one provider instance and the bot's next-turn
    /// model targets a different provider instance (`deferred_bot_switch`, RN `deferredProviderSwitch.ts:19-28`,
    /// Host `actor/switch.rs:64`). Preserves distinct instances of the same provider family (`codex-work` vs `codex-personal`).
    public var deferredProviderSwitch: GoatBotDeferredSwitchInfo? {
        guard turnRunning, bot != nil, chatID != nil else { return nil }
        guard let runningRaw = modelSwitchState.runningProviderInstanceID?
            .trimmingCharacters(in: .whitespacesAndNewlines),
            !runningRaw.isEmpty else { return nil }
        guard let targetState = activeModelState ?? bot?.modelState else { return nil }
        let targetInst = targetState.configuration.providerInstanceID?
            .trimmingCharacters(in: .whitespacesAndNewlines)
        let targetProv = targetState.providerID?
            .trimmingCharacters(in: .whitespacesAndNewlines)
        guard !((targetInst ?? "").isEmpty && (targetProv ?? "").isEmpty) else { return nil }
        guard !Self.sameProviderSelection(
            lhsInstanceID: runningRaw,
            lhsProviderID: runningRaw,
            rhsInstanceID: targetInst,
            rhsProviderID: targetProv
        ) else { return nil }
        let labelSource = (targetProv?.isEmpty == false ? targetProv : nil) ?? targetInst ?? runningRaw
        let kind = GoatProviderKind.resolve(labelSource)
        let runningKind = GoatProviderKind.resolve(runningRaw)
        let displayLabel: String
        if let targetInst, !targetInst.isEmpty, kind != .generic, kind == runningKind {
            displayLabel = targetInst
        } else {
            displayLabel = kind != .generic ? kind.displayName : labelSource
        }
        return GoatBotDeferredSwitchInfo(
            targetProviderID: (targetInst?.isEmpty == false ? targetInst : nil) ?? Self.normalizedProviderKey(instanceID: targetInst, providerID: targetProv),
            targetProviderLabel: displayLabel,
            targetModelID: targetState.configuration.modelID,
            targetModelLabel: targetState.configuration.modelLabel
        )
    }

    /// Stops the active turn so the host applies the deferred cross-provider switch immediately.
    /// Shares `stopPending` with `stop()` so double-tapping Stop and Switch now only interrupts once
    /// (RN `GoatBotScreen.stopTurn.test.tsx:207`). Works even when the user has typed a draft.
    public func switchNowFromDeferredSwitch() async {
        guard deferredProviderSwitch != nil, turnRunning, chatCanSend, !stopPending, let bot, let chatID else { return }
        stopPending = true
        let captured = generation
        do {
            try await service.stopTurn(botID: bot.id, chatID: chatID)
        } catch {
            guard captured == generation else { return }
            stopPending = false
            if !(error is CancellationError) { banner = Self.message(for: error) }
        }
    }

    /// Compares two provider selections by exact case-insensitive `instanceId` whenever both sides
    /// carry an `instanceId` (matching Host `switch.rs:64` & RN `deferredProviderSwitch.ts:26`),
    /// falling back to canonical provider family only when either side lacks an `instanceId`.
    static func sameProviderSelection(
        lhsInstanceID: String?,
        lhsProviderID: String?,
        rhsInstanceID: String?,
        rhsProviderID: String?
    ) -> Bool {
        let lhsInst = lhsInstanceID?.trimmingCharacters(in: .whitespacesAndNewlines)
        let rhsInst = rhsInstanceID?.trimmingCharacters(in: .whitespacesAndNewlines)
        if let lhsInst, !lhsInst.isEmpty, let rhsInst, !rhsInst.isEmpty {
            return lhsInst.caseInsensitiveCompare(rhsInst) == .orderedSame
        }
        let lhsKey = normalizedProviderKey(instanceID: lhsInstanceID, providerID: lhsProviderID)
        let rhsKey = normalizedProviderKey(instanceID: rhsInstanceID, providerID: rhsProviderID)
        return !lhsKey.isEmpty && lhsKey == rhsKey
    }

    static func normalizedProviderKey(instanceID: String?, providerID: String?) -> String {
        let raw = (instanceID?.trimmingCharacters(in: .whitespacesAndNewlines)).flatMap { $0.isEmpty ? nil : $0 }
            ?? (providerID?.trimmingCharacters(in: .whitespacesAndNewlines)).flatMap { $0.isEmpty ? nil : $0 }
            ?? ""
        guard !raw.isEmpty else { return "" }
        let kind = GoatProviderKind.resolve(raw)
        if kind != .generic { return kind.rawValue }
        return raw.lowercased()
    }
}

/// Tactile monochrome banner above the Bot Chat composer when a cross-provider switch is deferred
/// until the running turn completes (RN `GoatBotDeferredSwitch.tsx:55-86`).
struct GoatBotDeferredSwitchBanner: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let info: GoatBotDeferredSwitchInfo
    let mayStop: Bool
    let isStopping: Bool
    let onSwitchNow: () -> Void

    static func statusText(provider: String, locale: Locale = GoatL10n.activeLocale) -> String {
        GoatBotHomeL10n.isKorean(locale)
            ? "다음 턴에 \(provider)(으)로 전환"
            : "Switching to \(provider) next turn"
    }

    static func switchNowLabel(locale: Locale = GoatL10n.activeLocale) -> String {
        GoatBotHomeL10n.isKorean(locale) ? "지금 전환" : "Switch now"
    }

    static func switchNowAccessibilityLabel(provider: String, locale: Locale = GoatL10n.activeLocale) -> String {
        GoatBotHomeL10n.isKorean(locale)
            ? "현재 턴을 중지하고 지금 \(provider)(으)로 전환"
            : "Stop the current turn and switch to \(provider) now"
    }

    var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        HStack(spacing: 6) {
            Text(Self.statusText(provider: info.targetProviderLabel, locale: effectiveLocale))
                .font(.caption)
                .foregroundStyle(palette.foregroundMuted.color)
                .lineLimit(1)
                .truncationMode(.tail)
            if mayStop {
                Text("·")
                    .font(.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .accessibilityHidden(true)
                Button(action: onSwitchNow) {
                    Text(Self.switchNowLabel(locale: effectiveLocale))
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(palette.foreground.color)
                        .padding(.horizontal, 4)
                        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                }
                .buttonStyle(.plain)
                .disabled(isStopping)
                .opacity(isStopping ? 0.5 : 1)
                .accessibilityLabel(
                    Self.switchNowAccessibilityLabel(provider: info.targetProviderLabel, locale: effectiveLocale)
                )
            }
            Spacer(minLength: 0)
        }
        .padding(.horizontal, 12)
        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
        .background(palette.groupedCard.color, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 10, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth)
        )
        .accessibilityElement(children: .contain)
    }
}
