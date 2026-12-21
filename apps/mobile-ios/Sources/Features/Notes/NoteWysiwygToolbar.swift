import SwiftUI

// MARK: - Formatting Actions & Pure Markdown Engine

/// Native Markdown formatting commands exposed by `NoteWysiwygToolbar` (`U-P0-5`).
public enum NoteMarkdownFormatAction: String, CaseIterable, Identifiable, Sendable, Equatable, Hashable {
    case heading
    case bold
    case italic
    case code
    case checklist
    case bulletList
    case numberedList
    case link

    public var id: String { rawValue }
}

/// Output of applying one Markdown formatting command to a note body and selection.
public struct NoteMarkdownEditResult: Sendable, Equatable {
    public let text: String
    public let selectionRange: Range<String.Index>

    public init(text: String, selectionRange: Range<String.Index>) {
        self.text = text
        self.selectionRange = selectionRange
    }

    public var utf16Range: NSRange {
        NSRange(selectionRange, in: text)
    }
}

/// Pure, Unicode/Korean-safe Markdown formatting engine for `NoteDetailView`.
public enum NoteMarkdownFormatter {
    public static func apply(
        _ action: NoteMarkdownFormatAction,
        to text: String,
        selection: Range<String.Index>? = nil,
        linkTitle: String? = nil,
        linkURL: String? = nil
    ) -> NoteMarkdownEditResult {
        let range = clampedSelection(selection, in: text)
        switch action {
        case .heading:
            return toggleHeading(in: text, selection: range)
        case .bold:
            return toggleWrap(in: text, selection: range, prefix: "**", suffix: "**")
        case .italic:
            return toggleWrap(in: text, selection: range, prefix: "*", suffix: "*")
        case .code:
            let selected = String(text[range])
            if selected.contains("\n") {
                return toggleWrap(in: text, selection: range, prefix: "```\n", suffix: "\n```")
            }
            return toggleWrap(in: text, selection: range, prefix: "`", suffix: "`")
        case .checklist:
            return toggleLinePrefix(in: text, selection: range, prefix: "- [ ] ")
        case .bulletList:
            return toggleLinePrefix(in: text, selection: range, prefix: "- ")
        case .numberedList:
            return toggleNumberedList(in: text, selection: range)
        case .link:
            return insertLink(in: text, selection: range, title: linkTitle, url: linkURL)
        }
    }

    private static func clampedSelection(_ selection: Range<String.Index>?, in text: String) -> Range<String.Index> {
        guard let selection else {
            return text.endIndex..<text.endIndex
        }
        let lower = max(text.startIndex, min(selection.lowerBound, text.endIndex))
        let upper = max(lower, min(selection.upperBound, text.endIndex))
        return lower..<upper
    }

    private static func toggleWrap(
        in text: String,
        selection: Range<String.Index>,
        prefix: String,
        suffix: String
    ) -> NoteMarkdownEditResult {
        let selected = String(text[selection])
        let before = String(text[..<selection.lowerBound])
        let after = String(text[selection.upperBound...])

        if !selected.isEmpty,
           selected.hasPrefix(prefix),
           selected.hasSuffix(suffix),
           selected.count >= prefix.count + suffix.count {
            let inner = String(selected.dropFirst(prefix.count).dropLast(suffix.count))
            let updated = before + inner + after
            let start = updated.index(updated.startIndex, offsetBy: before.count)
            let end = updated.index(start, offsetBy: inner.count)
            return NoteMarkdownEditResult(text: updated, selectionRange: start..<end)
        }

        if before.hasSuffix(prefix), after.hasPrefix(suffix) {
            let trimmedBefore = String(before.dropLast(prefix.count))
            let trimmedAfter = String(after.dropFirst(suffix.count))
            let updated = trimmedBefore + selected + trimmedAfter
            let start = updated.index(updated.startIndex, offsetBy: trimmedBefore.count)
            let end = updated.index(start, offsetBy: selected.count)
            return NoteMarkdownEditResult(text: updated, selectionRange: start..<end)
        }

        let updated = before + prefix + selected + suffix + after
        let start = updated.index(updated.startIndex, offsetBy: before.count + prefix.count)
        let end = updated.index(start, offsetBy: selected.count)
        return NoteMarkdownEditResult(text: updated, selectionRange: start..<end)
    }

    private static func lineBounds(in text: String, for selection: Range<String.Index>) -> Range<String.Index> {
        var lineStart = selection.lowerBound
        while lineStart > text.startIndex {
            let prev = text.index(before: lineStart)
            if text[prev] == "\n" { break }
            lineStart = prev
        }
        var lineEnd = selection.upperBound
        while lineEnd < text.endIndex, text[lineEnd] != "\n" {
            lineEnd = text.index(after: lineEnd)
        }
        return lineStart..<lineEnd
    }

    private static func toggleHeading(in text: String, selection: Range<String.Index>) -> NoteMarkdownEditResult {
        let bounds = lineBounds(in: text, for: selection)
        let before = String(text[..<bounds.lowerBound])
        let block = String(text[bounds])
        let after = String(text[bounds.upperBound...])

        let lines = block.split(separator: "\n", omittingEmptySubsequences: false).map(String.init)
        let transformed = lines.map { line -> String in
            if line.hasPrefix("### ") {
                return String(line.dropFirst(4))
            } else if line.hasPrefix("## ") {
                return "### " + String(line.dropFirst(3))
            } else if line.hasPrefix("# ") {
                return "## " + String(line.dropFirst(2))
            } else {
                return "# " + line
            }
        }
        let replacement = transformed.joined(separator: "\n")
        let updated = before + replacement + after
        let cursor = updated.index(updated.startIndex, offsetBy: before.count + replacement.count)
        return NoteMarkdownEditResult(text: updated, selectionRange: cursor..<cursor)
    }

    private static func toggleLinePrefix(
        in text: String,
        selection: Range<String.Index>,
        prefix: String
    ) -> NoteMarkdownEditResult {
        let bounds = lineBounds(in: text, for: selection)
        let before = String(text[..<bounds.lowerBound])
        let block = String(text[bounds])
        let after = String(text[bounds.upperBound...])

        let lines = block.split(separator: "\n", omittingEmptySubsequences: false).map(String.init)
        let allHavePrefix = !lines.isEmpty && lines.allSatisfy { $0.hasPrefix(prefix) }
        let transformed = lines.map { line -> String in
            if allHavePrefix {
                return String(line.dropFirst(prefix.count))
            }
            return prefix + line
        }
        let replacement = transformed.joined(separator: "\n")
        let updated = before + replacement + after
        let cursor = updated.index(updated.startIndex, offsetBy: before.count + replacement.count)
        return NoteMarkdownEditResult(text: updated, selectionRange: cursor..<cursor)
    }

    private static func toggleNumberedList(in text: String, selection: Range<String.Index>) -> NoteMarkdownEditResult {
        let bounds = lineBounds(in: text, for: selection)
        let before = String(text[..<bounds.lowerBound])
        let block = String(text[bounds])
        let after = String(text[bounds.upperBound...])

        let lines = block.split(separator: "\n", omittingEmptySubsequences: false).map(String.init)
        let allNumbered = !lines.isEmpty && lines.allSatisfy { stripNumberPrefix($0) != nil }
        let transformed: [String]
        if allNumbered {
            transformed = lines.map { stripNumberPrefix($0) ?? $0 }
        } else {
            transformed = lines.enumerated().map { idx, line in "\(idx + 1). \(line)" }
        }
        let replacement = transformed.joined(separator: "\n")
        let updated = before + replacement + after
        let cursor = updated.index(updated.startIndex, offsetBy: before.count + replacement.count)
        return NoteMarkdownEditResult(text: updated, selectionRange: cursor..<cursor)
    }

    private static func stripNumberPrefix(_ line: String) -> String? {
        var idx = line.startIndex
        var digits = 0
        while idx < line.endIndex, line[idx].isNumber {
            idx = line.index(after: idx)
            digits += 1
        }
        guard digits > 0, idx < line.endIndex, line[idx] == "." else { return nil }
        let afterDot = line.index(after: idx)
        guard afterDot < line.endIndex, line[afterDot] == " " else { return nil }
        return String(line[line.index(after: afterDot)...])
    }

    private static func insertLink(
        in text: String,
        selection: Range<String.Index>,
        title: String?,
        url: String?
    ) -> NoteMarkdownEditResult {
        let before = String(text[..<selection.lowerBound])
        let selected = String(text[selection])
        let after = String(text[selection.upperBound...])

        let trimmedTitle = title?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        let trimmedURL = url?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""

        let label = !trimmedTitle.isEmpty ? trimmedTitle : (selected.isEmpty ? "link" : selected)
        let href = !trimmedURL.isEmpty ? trimmedURL : "https://"
        let snippet = "[\(label)](\(href))"
        let updated = before + snippet + after

        if trimmedURL.isEmpty {
            let urlOffset = before.count + 1 + label.count + 2
            let start = updated.index(updated.startIndex, offsetBy: urlOffset)
            let end = updated.index(start, offsetBy: href.count)
            return NoteMarkdownEditResult(text: updated, selectionRange: start..<end)
        } else {
            let cursor = updated.index(updated.startIndex, offsetBy: before.count + snippet.count)
            return NoteMarkdownEditResult(text: updated, selectionRange: cursor..<cursor)
        }
    }
}

// MARK: - Bounded Undo / Redo History Stack

/// Bounded in-memory undo/redo stack for `NoteDetailView` (`U-P0-5`).
public struct NoteUndoHistory: Sendable, Equatable {
    private var entries: [String]
    private var currentIndex: Int
    public let maxEntries: Int

    public init(initialText: String, maxEntries: Int = 100) {
        self.maxEntries = max(2, maxEntries)
        self.entries = [initialText]
        self.currentIndex = 0
    }

    public var currentText: String { entries[currentIndex] }
    public var count: Int { entries.count }
    public var canUndo: Bool { currentIndex > 0 }
    public var canRedo: Bool { currentIndex < entries.count - 1 }

    public mutating func reset(to text: String) {
        entries = [text]
        currentIndex = 0
    }

    public mutating func record(_ text: String) {
        guard entries[currentIndex] != text else { return }
        if currentIndex < entries.count - 1 {
            entries.removeSubrange((currentIndex + 1)..<entries.count)
        }
        entries.append(text)
        if entries.count > maxEntries {
            entries.removeFirst(entries.count - maxEntries)
        }
        currentIndex = entries.count - 1
    }

    public mutating func undo() -> String? {
        guard canUndo else { return nil }
        currentIndex -= 1
        return entries[currentIndex]
    }

    public mutating func redo() -> String? {
        guard canRedo else { return nil }
        currentIndex += 1
        return entries[currentIndex]
    }
}

// MARK: - Localization (EN / KO)

public enum NoteWysiwygL10n {
    private static func pick(_ en: String, ko: String, locale: Locale) -> String {
        GoatL10n.isKoreanLocale(locale) ? ko : en
    }

    public static func undo(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Undo", ko: "실행 취소", locale: locale)
    }

    public static func redo(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Redo", ko: "다시 실행", locale: locale)
    }

    public static func preview(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Preview", ko: "미리보기", locale: locale)
    }

    public static func editMarkdown(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Edit Markdown", ko: "마크다운 편집", locale: locale)
    }

    public static func label(for action: NoteMarkdownFormatAction, locale: Locale = GoatL10n.activeLocale) -> String {
        switch action {
        case .heading: return pick("Heading", ko: "제목", locale: locale)
        case .bold: return pick("Bold", ko: "굵게", locale: locale)
        case .italic: return pick("Italic", ko: "기울임", locale: locale)
        case .code: return pick("Code", ko: "코드", locale: locale)
        case .checklist: return pick("Checklist", ko: "체크리스트", locale: locale)
        case .bulletList: return pick("Bullet list", ko: "글머리 기호 목록", locale: locale)
        case .numberedList: return pick("Numbered list", ko: "번호 매기기 목록", locale: locale)
        case .link: return pick("Insert link", ko: "링크 삽입", locale: locale)
        }
    }

    public static func linkSheetTitle(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Insert link", ko: "링크 삽입", locale: locale)
    }

    public static func linkTitlePlaceholder(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Link text", ko: "링크 텍스트", locale: locale)
    }

    public static func linkURLPlaceholder(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("https://example.com", ko: "https://example.com", locale: locale)
    }

    public static func insertAction(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Insert", ko: "삽입", locale: locale)
    }
}

// MARK: - Native SwiftUI WYSIWYG Formatting Toolbar

/// Fixed-height tactile monochrome Markdown formatting toolbar with Undo/Redo & live preview toggle (`U-P0-5`).
/// Keeps a constant 44pt height across all state changes for zero layout jitter.
public struct NoteWysiwygToolbar: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale

    public let isDisabled: Bool
    public let canUndo: Bool
    public let canRedo: Bool
    public let isPreviewing: Bool
    public let onFormat: (NoteMarkdownFormatAction) -> Void
    public let onUndo: () -> Void
    public let onRedo: () -> Void
    public let onTogglePreview: () -> Void

    public init(
        isDisabled: Bool = false,
        canUndo: Bool,
        canRedo: Bool,
        isPreviewing: Bool,
        onFormat: @escaping (NoteMarkdownFormatAction) -> Void,
        onUndo: @escaping () -> Void,
        onRedo: @escaping () -> Void,
        onTogglePreview: @escaping () -> Void
    ) {
        self.isDisabled = isDisabled
        self.canUndo = canUndo
        self.canRedo = canRedo
        self.isPreviewing = isPreviewing
        self.onFormat = onFormat
        self.onUndo = onUndo
        self.onRedo = onRedo
        self.onTogglePreview = onTogglePreview
    }

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    public var body: some View {
        HStack(spacing: 4) {
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 2) {
                    iconButton(
                        systemImage: "arrow.uturn.backward",
                        label: NoteWysiwygL10n.undo(locale: effectiveLocale),
                        disabled: isDisabled || !canUndo,
                        action: onUndo
                    )
                    iconButton(
                        systemImage: "arrow.uturn.forward",
                        label: NoteWysiwygL10n.redo(locale: effectiveLocale),
                        disabled: isDisabled || !canRedo,
                        action: onRedo
                    )

                    toolbarDivider

                    glyphButton(
                        glyph: "H",
                        weight: .bold,
                        italic: false,
                        action: .heading
                    )
                    glyphButton(
                        glyph: "B",
                        weight: .bold,
                        italic: false,
                        action: .bold
                    )
                    glyphButton(
                        glyph: "I",
                        weight: .semibold,
                        italic: true,
                        action: .italic
                    )
                    formatIconButton(systemImage: "chevron.left.forwardslash.chevron.right", action: .code)
                    formatIconButton(systemImage: "checklist", action: .checklist)
                    formatIconButton(systemImage: "list.bullet", action: .bulletList)
                    formatIconButton(systemImage: "list.number", action: .numberedList)
                    formatIconButton(systemImage: "link", action: .link)
                }
                .padding(.horizontal, 6)
            }

            toolbarDivider

            Button(action: onTogglePreview) {
                HStack(spacing: 4) {
                    Image(systemName: isPreviewing ? "pencil" : "eye")
                        .font(.system(size: 13, weight: .semibold))
                    Text(isPreviewing
                        ? NoteWysiwygL10n.editMarkdown(locale: effectiveLocale)
                        : NoteWysiwygL10n.preview(locale: effectiveLocale))
                        .font(.system(size: 12, weight: .semibold))
                        .lineLimit(1)
                }
                .foregroundStyle(isPreviewing ? palette.primaryForeground.color : palette.foreground.color)
                .padding(.horizontal, 10)
                .frame(height: 30)
                .background(
                    Capsule(style: .continuous)
                        .fill(isPreviewing ? palette.primary.color : palette.groupedCard.color)
                )
            }
            .buttonStyle(GoatPlainChromeButtonStyle())
            .accessibilityLabel(isPreviewing
                ? NoteWysiwygL10n.editMarkdown(locale: effectiveLocale)
                : NoteWysiwygL10n.preview(locale: effectiveLocale))
            .padding(.trailing, 8)
        }
        .frame(height: 44)
        .background(palette.card.color)
    }

    private var toolbarDivider: some View {
        Rectangle()
            .fill(palette.hairlineColor)
            .frame(width: GoatTokens.Layout.hairlineWidth, height: 20)
            .padding(.horizontal, 2)
    }

    private func glyphButton(
        glyph: String,
        weight: Font.Weight,
        italic: Bool,
        action: NoteMarkdownFormatAction
    ) -> some View {
        let disabled = isDisabled || isPreviewing
        return Button {
            onFormat(action)
        } label: {
            Text(glyph)
                .font(.system(size: 15, weight: weight, design: .serif))
                .italic(italic)
                .foregroundStyle(disabled ? palette.foregroundMuted.color.opacity(0.45) : palette.foreground.color)
                .frame(width: 34, height: 36)
                .contentShape(Rectangle())
        }
        .buttonStyle(GoatPlainChromeButtonStyle())
        .disabled(disabled)
        .accessibilityLabel(NoteWysiwygL10n.label(for: action, locale: effectiveLocale))
    }

    private func formatIconButton(systemImage: String, action: NoteMarkdownFormatAction) -> some View {
        iconButton(
            systemImage: systemImage,
            label: NoteWysiwygL10n.label(for: action, locale: effectiveLocale),
            disabled: isDisabled || isPreviewing
        ) {
            onFormat(action)
        }
    }

    private func iconButton(
        systemImage: String,
        label: String,
        disabled: Bool,
        action: @escaping () -> Void
    ) -> some View {
        Button(action: action) {
            Image(systemName: systemImage)
                .font(.system(size: 14, weight: .medium))
                .foregroundStyle(disabled ? palette.foregroundMuted.color.opacity(0.45) : palette.foreground.color)
                .frame(width: 34, height: 36)
                .contentShape(Rectangle())
        }
        .buttonStyle(GoatPlainChromeButtonStyle())
        .disabled(disabled)
        .accessibilityLabel(label)
    }
}

/// Compact link insertion sheet invoked from `NoteWysiwygToolbar` `.link`.
public struct NoteLinkInsertSheet: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.dismiss) private var dismiss

    @State private var titleText: String
    @State private var urlText: String
    private let onInsert: (String, String) -> Void

    public init(initialTitle: String = "", onInsert: @escaping (String, String) -> Void) {
        self._titleText = State(initialValue: initialTitle)
        self._urlText = State(initialValue: "https://")
        self.onInsert = onInsert
    }

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    public var body: some View {
        NavigationStack {
            VStack(alignment: .leading, spacing: 12) {
                TextField(NoteWysiwygL10n.linkTitlePlaceholder(locale: effectiveLocale), text: $titleText)
                    .font(GoatTokens.Typography.body)
                    .foregroundStyle(palette.foreground.color)
                    .padding(12)
                    .goatCardStyle(palette)

                TextField(NoteWysiwygL10n.linkURLPlaceholder(locale: effectiveLocale), text: $urlText)
                    .font(GoatTokens.Typography.body)
                    .foregroundStyle(palette.foreground.color)
                    #if os(iOS)
                    .keyboardType(.URL)
                    .textInputAutocapitalization(.never)
                    #endif
                    .autocorrectionDisabled()
                    .padding(12)
                    .goatCardStyle(palette)

                Spacer(minLength: 0)
            }
            .padding(GoatTokens.Layout.screenHorizontalPadding)
            .background(palette.sheet.color.ignoresSafeArea())
            .navigationTitle(NoteWysiwygL10n.linkSheetTitle(locale: effectiveLocale))
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(GoatL10n.string(.actionCancel, locale: effectiveLocale)) { dismiss() }
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button(NoteWysiwygL10n.insertAction(locale: effectiveLocale)) {
                        onInsert(titleText, urlText)
                        dismiss()
                    }
                    .disabled(urlText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                }
            }
        }
        #if os(iOS)
        .presentationDetents([.height(260)])
        .presentationDragIndicator(.visible)
        #endif
    }
}
