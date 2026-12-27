import SwiftUI

/// Shared legacy Memory screen parts (apps/mobile/src/features/settings/memoryScreenParts.tsx:1-103).
public enum SettingsMemoryScreenParts {
    public static func operationID() -> String { UUID().uuidString.lowercased() }

    public static func failureMessage(_ error: any Error, fallback: String? = nil) -> String {
        let trimmed = (knownFailure(error) ?? error.localizedDescription).trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? fallback ?? GoatL10n.sourceText("The request could not be completed.") : trimmed
    }

    /// The words for a failure code of the computer. A code this app does not know is shown with spaces.
    static func codeLabel(_ code: String) -> String {
        switch GoatCoreLegacyMemoryError.Code(rawValue: code) {
        case nil: code.replacingOccurrences(of: "_", with: " ")
        case .unavailable: GoatL10n.sourceText("unavailable")
        case .sourceUnavailable: GoatL10n.sourceText("source unavailable")
        case .notFound: GoatL10n.sourceText("not found")
        case .forgotten: GoatL10n.sourceText("forgotten")
        case .revisionChanged: GoatL10n.sourceText("revision changed")
        case .operationIdReused: GoatL10n.sourceText("operation id reused")
        case .missingParent: GoatL10n.sourceText("missing parent")
        case .conflictChanged: GoatL10n.sourceText("conflict changed")
        case .leaseExpired: GoatL10n.sourceText("lease expired")
        case .fenced: GoatL10n.sourceText("fenced")
        case .claimBusy: GoatL10n.sourceText("claim busy")
        case .invalidOutput: GoatL10n.sourceText("invalid output")
        case .generationFailed: GoatL10n.sourceText("generation failed")
        case .secretDetected: GoatL10n.sourceText("secret detected")
        case .bootstrapRequired: GoatL10n.sourceText("bootstrap required")
        case .spaceMismatch: GoatL10n.sourceText("space mismatch")
        case .unsupportedProtocol: GoatL10n.sourceText("unsupported protocol")
        case .invalidCursor: GoatL10n.sourceText("invalid cursor")
        case .cursorExpired: GoatL10n.sourceText("cursor expired")
        case .hubDisabled: GoatL10n.sourceText("hub disabled")
        case .identityMismatch: GoatL10n.sourceText("identity mismatch")
        case .routeUnavailable: GoatL10n.sourceText("route unavailable")
        case .leaseRequired: GoatL10n.sourceText("lease required")
        case .attemptExpired: GoatL10n.sourceText("attempt expired")
        case .unsupportedOperation: GoatL10n.sourceText("unsupported operation")
        case .payloadTooLarge: GoatL10n.sourceText("payload too large")
        case .generationInputTooLarge: GoatL10n.sourceText("generation input too large")
        case .storageFailed: GoatL10n.sourceText("storage failed")
        case .sourceInvalidated: GoatL10n.sourceText("source invalidated")
        case .threadLineageIncomplete: GoatL10n.sourceText("thread lineage incomplete")
        case .capacityExceeded: GoatL10n.sourceText("capacity exceeded")
        case .baseCompacted: GoatL10n.sourceText("base compacted")
        case .revertExpired: GoatL10n.sourceText("revert expired")
        case .scannerPending: GoatL10n.sourceText("scanner pending")
        case .forgetPending: GoatL10n.sourceText("forget pending")
        case .hubUpgradeRequired: GoatL10n.sourceText("hub upgrade required")
        case .hubUnavailable: GoatL10n.sourceText("hub unavailable")
        case .moveReceiptMissing: GoatL10n.sourceText("move receipt missing")
        }
    }

    /// The text of the memory errors that carry no words of the computer.
    private static func knownFailure(_ error: any Error) -> String? {
        if let failed = error as? GoatCoreLegacyMemoryImportError {
            return GoatL10n.sourceText("Memory import failed (\(failed.issue.rawValue)).")
        }
        guard let failed = error as? GoatCoreLegacyMemoryError else { return nil }
        switch failed.guidance ?? (failed.code == .threadLineageIncomplete ? .legacyLineage : nil) {
        case .legacyLineage: return GoatL10n.sourceText("This conversation has incomplete memory provenance and cannot save new memories. Start a new conversation to save this memory.")
        case .lineage: return GoatL10n.sourceText("This conversation's memory history is incomplete. Ask the person to say the exact words to remember, or they can accept your suggestion in Settings → Memory.")
        case .hubUpgrade: return GoatL10n.sourceText("Other machines in the memory hub need updating before this memory can be saved.")
        case nil: return GoatL10n.sourceText("Memory request failed (\(failed.code.rawValue)).")
        }
    }

    public static func scopeLabel(_ scope: GoatCoreLegacyMemoryScope) -> String {
        // packages/goat2-client/src/shared/memoryBrowsing.ts:36-38
        switch scope {
        case .user: return GoatL10n.sourceText("User")
        case .project: return GoatL10n.sourceText("Project")
        case .thread: return GoatL10n.sourceText("Thread")
        }
    }
}

struct SettingsMemoryInlineCopy: View {
    @Environment(\.goatPalette) private var palette
    let text: String

    init(_ text: String) { self.text = text }

    var body: some View {
        Text(text)
            .font(.subheadline)
            .foregroundStyle(palette.foregroundMuted.color)
            .textSelection(.enabled)
            .listRowBackground(palette.groupedCard.color)
    }
}

struct SettingsMemoryField: View {
    @Environment(\.goatPalette) private var palette
    let label: String
    @Binding var text: String
    var disabled: Bool = false
    var multiline: Bool = false

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(label)
                .font(.subheadline)
                .foregroundStyle(palette.foregroundMuted.color)
            if multiline {
                TextEditor(text: $text)
                    .frame(minHeight: 100)
                    .disabled(disabled)
                    .accessibilityLabel(label)
                    .overlay(RoundedRectangle(cornerRadius: 8).stroke(palette.border.color, lineWidth: 1))
            } else {
                TextField(label, text: $text)
                    .textFieldStyle(.roundedBorder)
                    .disabled(disabled)
                    .accessibilityLabel(label)
            }
        }
        .listRowBackground(palette.groupedCard.color)
    }
}

struct SettingsMemoryActionRow: View {
    @Environment(\.goatPalette) private var palette
    let label: String
    var symbol: String? = nil
    var disabled: Bool = false
    var destructive: Bool = false
    let action: () -> Void

    var body: some View {
        Button(role: destructive ? .destructive : nil, action: action) {
            if let symbol {
                Label(label, systemImage: symbol)
                    .foregroundStyle(destructive ? palette.danger.color : palette.foreground.color)
            } else {
                Text(label)
                    .foregroundStyle(destructive ? palette.danger.color : palette.foreground.color)
            }
        }
        .disabled(disabled)
        .listRowBackground(palette.groupedCard.color)
    }
}

/// Reusable destructive confirmation sheet/alert matching memoryScreenParts.tsx:62-103.
struct SettingsMemoryConfirmationModifier: ViewModifier {
    let title: String
    let message: String
    let confirmLabel: String
    @Binding var isPresented: Bool
    let onConfirm: () -> Void

    func body(content: Content) -> some View {
        content.alert(title, isPresented: $isPresented) {
            Button(GoatL10n.sourceText("Cancel"), role: .cancel) { isPresented = false }
            Button(confirmLabel, role: .destructive) {
                isPresented = false
                onConfirm()
            }
        } message: {
            Text(message)
        }
    }
}
