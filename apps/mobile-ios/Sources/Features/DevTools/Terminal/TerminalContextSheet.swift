import SwiftUI

/// RN TerminalContextSheet.tsx:67-139: the captured visible output, one tappable numbered line per row, and
/// "Attach selected output".
struct TerminalContextSheet: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.dismiss) private var dismiss
    @Environment(\.locale) private var locale
    private var language: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }
    private func t(_ key: TerminalL10n.Key) -> String { TerminalL10n.string(key, locale: language) }
    @State var selection: TerminalContextSelection
    let onAttach: (TerminalContextSelection) -> Void

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 16) {
                    Text(t(.tapTheFirstAndLastLineToSelectARange))
                        .font(.subheadline)
                        .foregroundStyle(palette.foregroundMuted.color)
                    LazyVStack(spacing: 0) {
                        ForEach(Array(selection.lines.enumerated()), id: \.offset) { index, line in
                            row(index: index, line: line)
                        }
                    }
                    .background(palette.groupedCard.color, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                    .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                }
                .padding(.horizontal, 20)
                .padding(.top, 12)
                .padding(.bottom, 20)
            }
            .safeAreaInset(edge: .bottom) { footer }
            .background(palette.sheet.color)
            .navigationTitle(t(.terminalOutput))
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button(GoatL10n.string(.actionClose, locale: language)) { dismiss() } }
            }
        }
    }

    private func row(index: Int, line: String) -> some View {
        let selected = selection.isSelected(index)
        return Button {
            selection.tap(line: index)
        } label: {
            HStack(alignment: .firstTextBaseline, spacing: 12) {
                Text("\(index + 1)")
                    .font(.system(.subheadline, design: .monospaced))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .frame(width: 32, alignment: .trailing)
                Text(line.isEmpty ? " " : line)
                    .font(.system(.subheadline, design: .monospaced))
                    .foregroundStyle(palette.foreground.color)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 8)
            // RN bg-primary/10 (TerminalContextSheet.tsx:93-96).
            .background(selected ? palette.primary.color.opacity(0.1) : Color.clear)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(TerminalL10n.format(.lineLabel, locale: language, Int64(index + 1), line))
        .accessibilityAddTraits(selected ? .isSelected : [])
    }

    private var footer: some View {
        VStack(spacing: 12) {
            if selection.isTooLarge {
                Text(t(.selectFewerLinesToFitTheContextLimit))
                    .font(.subheadline)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
            Button {
                onAttach(selection)
            } label: {
                Text(t(.attachSelectedOutput)).frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget)
            }
            .buttonStyle(.borderedProminent)
            .disabled(!selection.canAttach)
        }
        .padding(.horizontal, 20)
        .padding(.top, 16)
        .padding(.bottom, 16)
        .background(.bar)
    }
}
