import SwiftUI

/// Shown in place of a visual that is larger than its preview takes. Drawing the first part of a page would lose the end of
/// its script, so the page is not drawn at all, and its source is one tap away.
struct LiveHtmlOversizeNotice: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let title: String
    let source: String
    /// The size to name; nil names the size of the source.
    var bytes: Int?
    let byteLimit: Int
    /// Set where the screen has a source view of its own. Without one the source opens in a sheet.
    let onShowSource: (() -> Void)?
    @State private var isSourcePresented = false

    nonisolated static func isOversized(_ source: String, byteLimit: Int) -> Bool { source.utf8.count > byteLimit }

    /// "1.2 MB", in the units the limits are given in (1 MB is 1,048,576 bytes).
    static func size(_ bytes: Int, locale: Locale) -> String {
        Int64(bytes).formatted(.byteCount(style: .memory).locale(locale))
    }

    static func detail(bytes: Int, byteLimit: Int, locale: Locale) -> String {
        ArtifactL10n.format(.previewTooLargeDetail, locale: locale, size(bytes, locale: locale), size(byteLimit, locale: locale))
    }

    var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        VStack(alignment: .leading, spacing: 12) {
            VStack(alignment: .leading, spacing: 4) {
                Text(ArtifactL10n.string(.previewTooLarge, locale: effectiveLocale))
                    .font(.subheadline.weight(GoatL10n.fontWeight(for: .medium, locale: effectiveLocale)))
                    .foregroundStyle(palette.foreground.color)
                Text(Self.detail(bytes: bytes ?? source.utf8.count, byteLimit: byteLimit, locale: effectiveLocale))
                    .font(.footnote)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
            .fixedSize(horizontal: false, vertical: true)
            .accessibilityElement(children: .combine)
            .accessibilityIdentifier("live-html-too-large")
            LibraryCapsuleButton(ArtifactL10n.string(.showSource, locale: effectiveLocale), isPrimary: true) {
                if let onShowSource { onShowSource() } else { isSourcePresented = true }
            }
            .accessibilityIdentifier("live-html-show-source")
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .sheet(isPresented: $isSourcePresented) { sourceSheet(locale: effectiveLocale) }
    }

    private func sourceSheet(locale effectiveLocale: Locale) -> some View {
        NavigationStack {
            ScrollView {
                LargeSourceTextView(text: source).padding(16)
            }
            .background(palette.screen.color.ignoresSafeArea())
            .navigationTitle(title)
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button(GoatL10n.string(.actionDone, locale: effectiveLocale)) { isSourcePresented = false }
                }
                ToolbarItem(placement: .cancellationAction) {
                    Button(GoatL10n.string(.actionCopy, locale: effectiveLocale)) { GoatBotPasteboard.copy(source) }
                }
            }
        }
        .presentationSizing(.page)
    }
}

/// Source too long to lay out as one text. Its lines are drawn as they scroll into view, wrapped, and a very long line (an
/// inlined picture) is broken into pieces.
struct LargeSourceTextView: View {
    struct Row: Equatable, Sendable {
        /// Nil for the later pieces of one line.
        let number: Int?
        let text: String
    }

    nonisolated static let maxRowLength = 1_000

    @Environment(\.goatPalette) private var palette
    let text: String
    @State private var rows: [Row] = []

    nonisolated static func rows(_ text: String) -> [Row] {
        var rows: [Row] = []
        let lines = text.split(omittingEmptySubsequences: false) { $0 == "\n" || $0 == "\r\n" }
        for (index, line) in lines.enumerated() {
            var rest = line, number: Int? = index + 1
            repeat {
                rows.append(Row(number: number, text: String(rest.prefix(maxRowLength))))
                rest = rest.dropFirst(maxRowLength)
                number = nil
            } while !rest.isEmpty
        }
        return rows
    }

    var body: some View {
        LazyVStack(alignment: .leading, spacing: 0) {
            ForEach(rows.indices, id: \.self) { index in
                HStack(alignment: .firstTextBaseline, spacing: 12) {
                    Text(rows[index].number.map(String.init) ?? "")
                        .monospacedDigit()
                        .foregroundStyle(palette.foregroundMuted.color)
                        .frame(minWidth: 28, alignment: .trailing)
                        .accessibilityHidden(true)
                    Text(rows[index].text)
                        .foregroundStyle(palette.foreground.color)
                        .textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
                .font(.caption.monospaced())
            }
        }
        // No language: a wrapped line must not get hyphens that are not in the file.
        .typesettingLanguage(Locale.Language(identifier: "zxx"))
        .overlay(alignment: .topLeading) { if rows.isEmpty { ProgressView().controlSize(.small) } }
        .accessibilityIdentifier("artifact-source-text")
        .task(id: text) {
            let source = text
            let split = await Task.detached(priority: .userInitiated) { Self.rows(source) }.value
            if !Task.isCancelled { rows = split }
        }
    }
}
