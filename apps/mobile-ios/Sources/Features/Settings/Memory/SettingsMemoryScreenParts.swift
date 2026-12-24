import SwiftUI

/// Shared legacy Memory screen parts (apps/mobile/src/features/settings/memoryScreenParts.tsx:1-103).
public enum SettingsMemoryScreenParts {
    public static func operationID() -> String { UUID().uuidString.lowercased() }

    public static func failureMessage(_ error: any Error, fallback: String? = nil) -> String {
        let trimmed = error.localizedDescription.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? fallback ?? GoatL10n.sourceText("The request could not be completed.") : trimmed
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
