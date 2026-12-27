import Foundation
import Observation
import SwiftUI

/// Provider status of the thread's machine, for the unavailable-model rule and the `@model` rows.
@MainActor
@Observable
public final class ComposerModelAvailability {
    public private(set) var environment: SettingsProviderEnvironment?

    public init() {}

    /// Follows the status until the stream ends. Unknown status never blocks a send (RN without a server config).
    func watch(client: any GoatCoreClientProtocol, threadID: String, machineID: String?) async {
        guard let lookup = client as? any ComposerThreadLookupProviding else { return }
        // The host's first providers frame can arrive after the thread does.
        for attempt in 1...5 {
            do {
                guard let stream = try await lookup.watchComposerProviders(threadID: threadID, machineID: machineID) else {
                    environment = nil
                    return
                }
                for try await next in stream { environment = next }
                return
            } catch {
                environment = nil
                if Task.isCancelled { return }
                GoatCoreLog.warning("Composer provider status unavailable: \(error.localizedDescription)")
                try? await Task.sleep(for: .seconds(attempt * 2))
                if Task.isCancelled { return }
            }
        }
    }

    /// RN `isModelSelectionUnavailable` (`apps/mobile/src/lib/modelOptions.ts`): a disabled provider, or an Antigravity
    /// selection that is not installed, signed out or no longer listed.
    static func isUnavailable(
        instanceID: String?,
        modelID: String,
        environment: SettingsProviderEnvironment?,
        models: [ComposerModelOption]
    ) -> Bool {
        guard let environment, let instanceID, !instanceID.isEmpty else { return false }
        let account = environment.providers.first { $0.instanceID == instanceID }
        if let account, !account.enabled { return true }
        var driver = account?.driver
        if driver == nil, case .object(let instance)? = environment.providerInstances[instanceID],
           case .string(let configured)? = instance["driver"] {
            driver = configured
        }
        guard driver == "antigravity" else { return false }
        guard let account, account.installed, account.authStatus != "unauthenticated" else { return true }
        // "default" stands for no explicit selection, and an empty catalog has not arrived yet.
        guard modelID != "default", !models.isEmpty else { return false }
        return !models.contains { $0.providerInstanceID == account.instanceID && $0.id == modelID }
    }
}

extension ThreadDetailViewModel {
    public var isSelectedModelUnavailable: Bool {
        guard connection.phase == .connected, !isMachineOffline else { return false }
        let config = composerConfig
        return ComposerModelAvailability.isUnavailable(
            instanceID: config.providerInstanceID
                ?? ComposerModelOption.resolve(in: availableModels, modelID: config.modelID)?.providerInstanceID,
            modelID: config.modelID,
            environment: modelAvailability.environment,
            models: availableModels
        )
    }

    func watchModelAvailability() async {
        await modelAvailability.watch(client: client, threadID: threadID, machineID: machineID)
    }
}

/// Keeps provider status current while the composer is on screen, starting over after a reconnect.
struct ComposerModelAvailabilityWatch: ViewModifier {
    let viewModel: ThreadDetailViewModel

    func body(content: Content) -> some View {
        content.task(id: "\(viewModel.threadID)|\(viewModel.resolvedComposerEnvironmentID)|\(viewModel.connection.phase == .connected)") {
            guard viewModel.connection.phase == .connected else { return }
            await viewModel.watchModelAvailability()
        }
    }
}

/// Why Send is disabled, and the way to another model (RN `ComposerNotices.tsx` `modelUnavailable`).
struct ComposerModelUnavailableNotice: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let openModelSettings: () -> Void

    var body: some View {
        let title = GoatL10n.sourceText("Model unavailable. Open model settings.", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
        Button(action: openModelSettings) {
            HStack(spacing: 8) {
                Image(systemName: "exclamationmark.triangle")
                    .font(.system(size: 13, weight: .medium))
                    .foregroundStyle(palette.danger.color)
                    .accessibilityHidden(true)
                Text(title)
                    .font(GoatTokens.Typography.caption.weight(.medium))
                    .foregroundStyle(palette.foreground.color)
                    .multilineTextAlignment(.leading)
                Spacer(minLength: 0)
                Image(systemName: "chevron.right")
                    .font(.system(size: 12, weight: .semibold))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .accessibilityHidden(true)
            }
            .padding(.horizontal, 10)
            .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(title)
    }
}
