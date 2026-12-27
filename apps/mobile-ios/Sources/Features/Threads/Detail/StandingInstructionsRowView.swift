import SwiftUI

/// Standing instructions block prepended by GOAT to a launched thread's first message
/// (RN `packages/goat2-client/src/shared/standingInstructions.ts`).
public struct StandingInstructionsBlock: Sendable, Equatable, Hashable {
    public let text: String
    /// 8-hex-digit FNV-1a (UTF-16) version hash matching `standingInstructionsVersion`.
    public let version: String

    public init(text: String, version: String) {
        self.text = text
        self.version = version
    }
}

/// Exact parser/hasher parity with RN `packages/goat2-client/src/shared/standingInstructions.ts`.
public enum StandingInstructionsParser {
    private static let closingTag = "\n</standing_instructions>"
    private static let openingRegex: NSRegularExpression? = try? NSRegularExpression(
        pattern: #"^<standing_instructions version="([0-9a-f]{8})">\n"#,
        options: []
    )

    /// FNV-1a 32-bit over UTF-16 code units: matches JS `charCodeAt` / `Math.imul` bit-for-bit.
    public static func version(for text: String) -> String {
        var hash: UInt32 = 0x811c_9dc5
        for unit in text.utf16 {
            hash ^= UInt32(unit)
            hash = hash &* 0x0100_0193
        }
        return String(format: "%08x", hash)
    }

    /// Prepends `<standing_instructions version="...">` to `message`, matching `prependStandingInstructions`.
    public static func prepend(
        _ instructions: String,
        to message: String
    ) -> (text: String, block: StandingInstructionsBlock?) {
        let trimmed = instructions.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return (message, nil) }
        let ver = version(for: trimmed)
        let body = message.isEmpty ? "" : "\n\n\(message)"
        let encoded = "<standing_instructions version=\"\(ver)\">\n\(trimmed)\n</standing_instructions>\(body)"
        return (encoded, StandingInstructionsBlock(text: trimmed, version: ver))
    }

    /// Splits a leading version-verified `<standing_instructions>` block from a message.
    /// If the instructions text itself contains `</standing_instructions>`, the version hash picks the true closing tag.
    public static func split(_ message: String) -> (block: StandingInstructionsBlock?, text: String) {
        guard message.hasPrefix("<standing_instructions version=\""),
              let regex = openingRegex else {
            return (nil, message)
        }
        let fullRange = NSRange(message.startIndex..., in: message)
        guard let match = regex.firstMatch(in: message, options: [], range: fullRange),
              let openingRange = Range(match.range, in: message),
              let versionRange = Range(match.range(at: 1), in: message) else {
            return (nil, message)
        }
        let expectedVersion = String(message[versionRange])
        var searchStart = openingRange.upperBound
        while searchStart < message.endIndex,
              let closeRange = message.range(of: closingTag, options: [.literal], range: searchStart..<message.endIndex) {
            let candidate = String(message[openingRange.upperBound..<closeRange.lowerBound])
            let rest = message[closeRange.upperBound...]
            if version(for: candidate) == expectedVersion && (rest.isEmpty || rest.hasPrefix("\n\n")) {
                let remainingText = rest.isEmpty ? "" : String(rest.dropFirst(2))
                return (StandingInstructionsBlock(text: candidate, version: expectedVersion), remainingText)
            }
            searchStart = message.index(after: closeRange.lowerBound)
        }
        return (nil, message)
    }
}

/// Collapsed disclosure row showing GOAT standing instructions injected into a launched thread's
/// first message (RN `apps/mobile/src/features/threads/standing-instructions-row.tsx:9`).
public struct StandingInstructionsRowView: View {
    @Environment(\.locale) private var locale
    @Environment(\.goatPalette) private var palette
    public let block: StandingInstructionsBlock
    private let externalExpanded: Binding<Bool>?
    @State private var localExpanded = false

    public init(block: StandingInstructionsBlock, expanded: Binding<Bool>? = nil) {
        self.block = block
        self.externalExpanded = expanded
    }

    private var isOpen: Bool {
        externalExpanded?.wrappedValue ?? localExpanded
    }

    private func toggle() {
        if let externalExpanded {
            externalExpanded.wrappedValue.toggle()
        } else {
            localExpanded.toggle()
        }
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            Button(action: toggle) {
                HStack(spacing: 4) {
                    Image(systemName: isOpen ? "chevron.down" : "chevron.right")
                        .font(.system(size: 10, weight: .semibold))
                        .foregroundStyle(palette.foregroundMuted.color)
                    Text(GoatL10n.sourceText("Standing instructions", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
                        .font(.system(size: 12, weight: .medium))
                        .foregroundStyle(palette.foregroundMuted.color)
                    Text(block.version)
                        .font(.system(size: 12, weight: .regular, design: .monospaced))
                        .foregroundStyle(palette.iconMuted.color)
                }
                .padding(.vertical, 4)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(isOpen ? GoatL10n.sourceText("Hide standing instructions", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)) : GoatL10n.sourceText("Show standing instructions", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
            .accessibilityValue(isOpen ? GoatL10n.sourceText("Expanded", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)) : GoatL10n.sourceText("Collapsed", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))

            if isOpen {
                Text(block.text)
                    .font(.system(size: 12, weight: .regular))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .textSelection(.enabled)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}
