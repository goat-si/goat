import Foundation
import Observation
import SwiftUI

/// Port of apps/mobile/src/features/settings/MemoryGenerationSettings.tsx:1-115.
@Observable @MainActor
public final class SettingsMemoryGenerationViewModel {
    public let environmentID: String
    public var allowed: Bool
    public private(set) var settings: GoatCoreLegacyMemoryConversationSettings?
    public private(set) var busy: Bool = false
    public private(set) var notice: String?
    private let client: any GoatCoreClientProtocol
    @ObservationIgnored private var subscriptionTask: Task<Void, Never>?

    deinit { subscriptionTask?.cancel() }

    public init(environmentID: String, allowed: Bool, client: any GoatCoreClientProtocol) {
        self.environmentID = environmentID
        self.allowed = allowed
        self.client = client
    }

    public var supportsPause: Bool { settings?.supportsConversationMemoryControl == true }
    public var paused: Bool { settings?.conversationMemoryEnabled == false }
    public var disabled: Bool { !allowed || settings == nil || busy }
    public var rememberConversations: Bool { settings?.memoryEnabled ?? true }
    public var allowAgentAccess: Bool { settings?.enableAgentMemoryAccess ?? false }

    /// Starts subscribing to conversation memory settings without blocking on the first emitted value
    /// (SettingsMemoryRouteScreen.tsx:610, MemoryGenerationSettings.tsx:41-52).
    public func startSubscription() {
        subscriptionTask?.cancel()
        subscriptionTask = Task { [weak self] in
            guard let self else { return }
            do {
                let stream = try await self.client.subscribeLegacyMemoryConversationSettings(environmentID: self.environmentID)
                for try await value in stream {
                    guard !Task.isCancelled else { break }
                    self.settings = value
                }
            } catch {
                if !Task.isCancelled {
                    self.settings = nil
                }
            }
        }
    }

    public func start() async {
        subscriptionTask?.cancel()
        do {
            let stream = try await client.subscribeLegacyMemoryConversationSettings(environmentID: environmentID)
            await withCheckedContinuation { continuation in
                subscriptionTask = Task { [weak self] in
                    var received = false
                    do {
                        for try await value in stream {
                            guard !Task.isCancelled, let self else { break }
                            self.settings = value
                            if !received { received = true; continuation.resume() }
                        }
                        if !received { continuation.resume() }
                    } catch {
                        if !received { continuation.resume() }
                    }
                }
            }
        } catch {
            settings = nil
        }
    }

    public func stop() {
        subscriptionTask?.cancel()
        subscriptionTask = nil
    }

    @discardableResult
    public func update(conversationMemoryEnabled: Bool? = nil, memoryEnabled: Bool? = nil, enableAgentMemoryAccess: Bool? = nil) async -> Bool {
        guard !busy, allowed, settings != nil else { return false }
        busy = true
        notice = nil
        defer { busy = false }
        let patch = GoatCoreLegacyMemoryConversationPatch(
            conversationMemoryEnabled: conversationMemoryEnabled,
            memoryEnabled: memoryEnabled,
            enableAgentMemoryAccess: enableAgentMemoryAccess
        )
        do {
            try await client.updateLegacyMemoryConversationSettings(environmentID: environmentID, patch: patch)
            if let current = settings {
                settings = GoatCoreLegacyMemoryConversationSettings(
                    conversationMemoryEnabled: conversationMemoryEnabled ?? current.conversationMemoryEnabled,
                    memoryEnabled: memoryEnabled ?? current.memoryEnabled,
                    enableAgentMemoryAccess: enableAgentMemoryAccess ?? current.enableAgentMemoryAccess,
                    supportsConversationMemoryControl: current.supportsConversationMemoryControl,
                    configuredModelSelection: current.configuredModelSelection
                )
            }
            notice = GoatL10n.sourceText("Memory settings updated.")
            return true
        } catch {
            notice = GoatL10n.sourceText("Could not update memory settings.")
            return false
        }
    }
}

public struct SettingsMemoryGenerationSectionView: View {
    @Environment(\.locale) private var locale
    @Bindable var model: SettingsMemoryGenerationViewModel

    public init(model: SettingsMemoryGenerationViewModel) { self.model = model }

    private func text(_ en: GoatL10nSourceText) -> String {
        GoatL10n.sourceText(en, locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
    }

    public var body: some View {
        Section(text("Memory")) {
            if model.supportsPause {
                SettingsSymbolToggle(
                    symbol: "book",
                    label: text("Use GOAT memory in conversations"),
                    subtitle: text("While paused, agents cannot read or save GOAT memories in this environment. Messages from this period are excluded from future summaries. A request that was already being sent when you paused may still finish."),
                    isOn: Binding(
                        get: { !model.paused },
                        set: { value in Task { _ = await model.update(conversationMemoryEnabled: value) } }
                    )
                )
                .disabled(model.disabled)
            }
            SettingsSymbolToggle(
                symbol: "text.book.closed",
                label: text("Remember conversations"),
                subtitle: text("GOAT summarizes finished conversations into memory. Turning this off stops new summaries and keeps saved memories."),
                isOn: Binding(
                    get: { model.rememberConversations },
                    set: { value in Task { _ = await model.update(memoryEnabled: value) } }
                )
            )
            .disabled(model.disabled || model.paused)
        }
        Section(text("Agent access")) {
            SettingsSymbolToggle(
                symbol: "person.badge.shield.checkmark",
                label: text("Allow agent memory access"),
                subtitle: text("Allow agents in this environment to use memory within their granted scope. This is separate from sharing memories between devices."),
                isOn: Binding(
                    get: { model.allowAgentAccess },
                    set: { value in Task { _ = await model.update(enableAgentMemoryAccess: value) } }
                )
            )
            .disabled(model.disabled || model.paused)
            if let notice = model.notice {
                SettingsMemoryInlineCopy(notice)
            }
        }
    }
}
