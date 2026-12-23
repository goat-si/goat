import SwiftUI

/// A file's text with line numbers, colors, find marks and lines chosen for a comment.
struct FileSourceView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.colorScheme) private var colorScheme
    let viewModel: FileScreenViewModel
    let contents: String
    let locale: Locale
    @State private var viewport = CGSize.zero

    private var axes: Axis.Set { viewModel.wordWrap ? .vertical : [.vertical, .horizontal] }

    var body: some View {
        let isDark = colorScheme == .dark
        let lines = viewModel.cachedSourceTokens.isEmpty
            ? SourceCodeSyntaxHighlighter.tokenizeLines(contents, language: SourceSyntaxLanguage.detect(path: viewModel.path))
            : viewModel.cachedSourceTokens
        if viewModel.selectingText {
            // RN SourceFileSurface.tsx:287-332: one selectable text view permits multi-line document selection.
            ScrollView(axes) {
                Text(SourceCodeSyntaxHighlighter.attributedDocument(tokenizedLines: lines, palette: palette, isDark: isDark))
                    .font(GoatTokens.Typography.mono)
                    .lineSpacing(4)
                    .textSelection(.enabled)
                    .fixedSize(horizontal: !viewModel.wordWrap, vertical: true)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal, 12)
                    .padding(.vertical, 8)
            }
            .refreshable { await viewModel.refresh() }
        } else {
            numberedLines(lines, isDark: isDark)
        }
    }

    private func numberedLines(_ lines: [[SourceSyntaxToken]], isDark: Bool) -> some View {
        let digits = max(2, String(max(1, lines.count)).count)
        let gutterWidth = CGFloat(digits * 9 + 18)
        return ScrollViewReader { proxy in
            ScrollView(axes) {
                LazyVStack(alignment: .leading, spacing: 0) {
                    ForEach(Array(lines.enumerated()), id: \.offset) { index, tokens in
                        line(tokens, number: index + 1, gutterWidth: gutterWidth, isDark: isDark).id(index + 1)
                    }
                }
                .padding(.top, 8)
                .padding(.bottom, viewModel.lineSelection == nil ? 24 : 96)
                // Without word wrap the scroll view would center a short file and end each row where its text does.
                .frame(minWidth: viewport.width, minHeight: viewport.height, alignment: .topLeading)
            }
            .onGeometryChange(for: CGSize.self) { $0.size } action: { viewport = $0 }
            .refreshable { await viewModel.refresh() }
            .onAppear { show(viewModel.presentation.line, proxy) }
            .onChange(of: viewModel.scrollRequest) { _, _ in show(viewModel.presentation.line, proxy) }
            .onChange(of: viewModel.find?.current) { _, match in
                if let match { proxy.scrollTo(match.line, anchor: .center) }
            }
        }
    }

    private func show(_ line: Int?, _ proxy: ScrollViewProxy) {
        if let line { proxy.scrollTo(line, anchor: .top) }
    }

    @ViewBuilder
    private func line(_ tokens: [SourceSyntaxToken], number: Int, gutterWidth: CGFloat, isDark: Bool) -> some View {
        let isChosen = viewModel.lineSelection?.contains(number) == true
        let row = HStack(alignment: .firstTextBaseline, spacing: 12) {
            Text("\(number)")
                .font(GoatTokens.Typography.mono)
                .monospacedDigit()
                .foregroundStyle(palette.foregroundMuted.color)
                .frame(width: gutterWidth, alignment: .trailing)
                .accessibilityHidden(true)
            Text(text(tokens, number: number, isDark: isDark))
                .font(GoatTokens.Typography.mono)
                .fixedSize(horizontal: !viewModel.wordWrap, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
        .padding(.trailing, 16)
        .padding(.vertical, 2)
        .frame(minHeight: 20, alignment: .leading)
        .background(background(number: number, isChosen: isChosen))
        if viewModel.commentThread == nil {
            row
        } else {
            row
                .contentShape(Rectangle())
                .onTapGesture { viewModel.extendLineSelection(to: number) }
                .onLongPressGesture(minimumDuration: 0.35) {
                    GoatHaptics.shared.trigger(.selectionTick)
                    viewModel.startLineSelection(number)
                }
                .accessibilityAddTraits(isChosen ? .isSelected : [])
                .accessibilityAction(named: FilesL10n.text("Comment on line \(number)", ko: "\(number)번 줄에 댓글 달기", locale)) {
                    viewModel.startLineSelection(number)
                }
        }
    }

    private func background(number: Int, isChosen: Bool) -> Color {
        if isChosen { return palette.rowSelected.color }
        return viewModel.presentation.line == number ? palette.primary.color.opacity(0.1) : .clear
    }

    private func text(_ tokens: [SourceSyntaxToken], number: Int, isDark: Bool) -> AttributedString {
        var text = SourceCodeSyntaxHighlighter.attributedLine(tokens, palette: palette, isDark: isDark)
        guard let find = viewModel.find else { return text }
        let matches = find.matches(onLine: number)
        guard !matches.isEmpty else { return text }
        text.markCharacters(matches.map(\.range), background: palette.primary.color.opacity(0.16))
        if let current = find.current, current.line == number {
            text.markCharacters([current.range], background: palette.primary.color.opacity(0.38))
        }
        return text
    }
}
