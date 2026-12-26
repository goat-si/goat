import Observation
import SwiftUI

/// Observable model driving webhook deliveries (`list_webhook_deliveries`, `replay_webhook_delivery`,
/// `test_webhook_task`, `rotate_webhook_token`) and app event inspection (`list_app_event_catalog`,
/// `list_app_event_attempts`, `test_app_event_task`) inside `SettingsSuite/ScheduledTasks`.
@Observable
@MainActor
public final class SettingsWebhookAndAppEventsModel {
    public let environmentID: String
    public let scheduledTaskID: String
    private let client: any GoatSecondarySettingsClientProtocol

    public private(set) var deliveries: [WebhookDeliveryRecord] = []
    public private(set) var appEventCatalog: [AppEventCatalogRecord] = []
    public private(set) var appEventAttempts: [AppEventAttemptRecord] = []
    public private(set) var isLoading = false
    public private(set) var isBusy = false
    public private(set) var statusMessage: String?
    public private(set) var errorMessage: String?
    public var testWebhookBody: String = "{}"
    public var testAppEventText: String = ""

    public init(
        environmentID: String,
        scheduledTaskID: String,
        client: any GoatSecondarySettingsClientProtocol
    ) {
        self.environmentID = environmentID
        self.scheduledTaskID = scheduledTaskID
        self.client = client
    }

    public func loadWebhookDeliveries(deliveryID: String? = nil) async {
        isLoading = true
        errorMessage = nil
        defer { isLoading = false }
        do {
            deliveries = try await client.listWebhookDeliveries(
                environmentID: environmentID,
                scheduledTaskID: scheduledTaskID,
                deliveryID: deliveryID
            )
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    @discardableResult
    public func replayDelivery(_ deliveryID: String) async -> WebhookDeliveryActionResult? {
        isBusy = true
        errorMessage = nil
        defer { isBusy = false }
        do {
            let result = try await client.replayWebhookDelivery(
                environmentID: environmentID,
                scheduledTaskID: scheduledTaskID,
                deliveryID: deliveryID
            )
            statusMessage = GoatL10n.sourceText("Replayed delivery \(result.deliveryID)")
            await loadWebhookDeliveries()
            return result
        } catch {
            errorMessage = error.localizedDescription
            return nil
        }
    }

    @discardableResult
    public func sendTestWebhook() async -> WebhookDeliveryActionResult? {
        isBusy = true
        errorMessage = nil
        defer { isBusy = false }
        do {
            let trimmed = testWebhookBody.trimmingCharacters(in: .whitespacesAndNewlines)
            let result = try await client.testWebhookTask(
                environmentID: environmentID,
                scheduledTaskID: scheduledTaskID,
                body: trimmed.isEmpty ? nil : trimmed
            )
            statusMessage = GoatL10n.sourceText("Sent test webhook \(result.deliveryID)")
            await loadWebhookDeliveries()
            return result
        } catch {
            errorMessage = error.localizedDescription
            return nil
        }
    }

    @discardableResult
    public func rotateToken() async -> GoatScheduledTaskWebhookRotationResult? {
        isBusy = true
        errorMessage = nil
        defer { isBusy = false }
        do {
            let result = try await client.rotateWebhookToken(
                environmentID: environmentID,
                scheduledTaskID: scheduledTaskID
            )
            // Rust `SettingsSuiteStoreHandle` strips any one-time secret recursively from cached webhook metadata.
            if let data = try? JSONSerialization.data(withJSONObject: [
                "scheduledTaskWebhookRotation": [
                    "task": ["scheduledTaskId": scheduledTaskID],
                    "secretAlreadyRevealed": result.secretAlreadyRevealed,
                ],
            ]), let json = String(data: data, encoding: .utf8) {
                _ = try? RustSettingsSuiteStore.shared.hydrateSectionJSON(environmentID: environmentID, section: .webhooks, payloadJSON: json)
            }
            statusMessage = GoatL10n.sourceText("Webhook token rotated")
            return result
        } catch {
            errorMessage = error.localizedDescription
            return nil
        }
    }

    public func loadAppEvents() async {
        isLoading = true
        errorMessage = nil
        defer { isLoading = false }
        do {
            async let catalog = client.listAppEventCatalog(environmentID: environmentID)
            async let attempts = client.listAppEventAttempts(
                environmentID: environmentID,
                scheduledTaskID: scheduledTaskID
            )
            appEventCatalog = try await catalog
            appEventAttempts = try await attempts
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    @discardableResult
    public func sendTestAppEvent() async -> AppEventAttemptRecord? {
        isBusy = true
        errorMessage = nil
        defer { isBusy = false }
        do {
            let trimmed = testAppEventText.trimmingCharacters(in: .whitespacesAndNewlines)
            let attempt = try await client.testAppEventTask(
                environmentID: environmentID,
                scheduledTaskID: scheduledTaskID,
                text: trimmed.isEmpty ? nil : trimmed
            )
            appEventAttempts.insert(attempt, at: 0)
            statusMessage = GoatL10n.sourceText("Test app event \(attempt.outcome)")
            return attempt
        } catch {
            errorMessage = error.localizedDescription
            return nil
        }
    }
}

/// Recessed-precision subview displaying webhook deliveries with replay, test, and token rotation.
public struct SettingsWebhookDeliveriesView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Bindable public var model: SettingsWebhookAndAppEventsModel

    public init(model: SettingsWebhookAndAppEventsModel) {
        self.model = model
    }

    private var effectiveLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    public var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 14) {
                if let error = model.errorMessage {
                    Text(error)
                        .font(.footnote)
                        .foregroundStyle(palette.danger.color)
                }
                if let status = model.statusMessage {
                    Text(status)
                        .font(.footnote)
                        .foregroundStyle(palette.foregroundMuted.color)
                }

                VStack(alignment: .leading, spacing: 10) {
                    Text(GoatL10n.sourceText("TEST & ROTATE", locale: effectiveLocale))
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(palette.foregroundMuted.color)
                    TextField(GoatL10n.sourceText("JSON payload", locale: effectiveLocale), text: $model.testWebhookBody)
                        .font(.footnote.monospaced())
                        .padding(10)
                        .background(palette.groupedCard.color)
                        .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
                    HStack(spacing: 10) {
                        Button(GoatL10n.sourceText("Send test", locale: effectiveLocale)) { Task { _ = await model.sendTestWebhook() } }
                            .buttonStyle(.borderedProminent)
                            .tint(palette.primary.color)
                            .disabled(model.isBusy)
                        Button(GoatL10n.sourceText("Rotate token", locale: effectiveLocale)) { Task { _ = await model.rotateToken() } }
                            .buttonStyle(.bordered)
                            .tint(palette.foreground.color)
                            .disabled(model.isBusy)
                    }
                }
                .padding(14)
                .background(palette.card.color)
                .clipShape(RoundedRectangle(cornerRadius: 14, style: .continuous))
                .overlay(
                    RoundedRectangle(cornerRadius: 14, style: .continuous)
                        .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth)
                )

                VStack(alignment: .leading, spacing: 8) {
                    Text(GoatL10n.sourceText("RECENT DELIVERIES", locale: effectiveLocale))
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(palette.foregroundMuted.color)
                    if model.isLoading && model.deliveries.isEmpty {
                        ProgressView().controlSize(.small)
                    } else if model.deliveries.isEmpty {
                        Text(GoatL10n.sourceText("No webhook deliveries recorded yet.", locale: effectiveLocale))
                            .font(.subheadline)
                            .foregroundStyle(palette.foregroundMuted.color)
                    } else {
                        ForEach(model.deliveries) { item in
                            HStack(spacing: 10) {
                                VStack(alignment: .leading, spacing: 2) {
                                    Text("\(item.method) · \(item.outcome)")
                                        .font(.subheadline.weight(.medium))
                                        .foregroundStyle(palette.foreground.color)
                                    Text(item.receivedAt)
                                        .font(.caption)
                                        .foregroundStyle(palette.foregroundMuted.color)
                                }
                                Spacer(minLength: 8)
                                Button(GoatL10n.sourceText("Replay", locale: effectiveLocale)) {
                                    Task { _ = await model.replayDelivery(item.id) }
                                }
                                .font(.footnote.weight(.medium))
                                .foregroundStyle(palette.foreground.color)
                                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                                .disabled(model.isBusy)
                            }
                            .padding(.horizontal, 14)
                            .padding(.vertical, 8)
                            .background(palette.card.color)
                            .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                            .overlay(
                                RoundedRectangle(cornerRadius: 12, style: .continuous)
                                    .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth)
                            )
                        }
                    }
                }
            }
            .padding(16)
        }
        .background(palette.screen.color.ignoresSafeArea())
        .navigationTitle(GoatL10n.sourceText("Webhook deliveries", locale: effectiveLocale))
        .task(id: model.scheduledTaskID) {
            await model.loadWebhookDeliveries()
        }
    }
}
