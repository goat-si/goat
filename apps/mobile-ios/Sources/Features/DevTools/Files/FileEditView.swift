import SwiftUI
#if canImport(UIKit)
import UIKit
#endif

/// The text of a file being edited, with what stopped the last save above it.
struct FileEditView: View {
    @Environment(\.goatPalette) private var palette
    @Bindable var editor: FileEditModel
    let fontSize: CGFloat
    let locale: Locale
    let onOverwrite: () -> Void
    let onReload: () -> Void

    var body: some View {
        VStack(spacing: 0) {
            if let conflict = editor.conflict {
                notice(title: title(conflict), message: message(conflict)) {
                    GoatSecondaryButton(
                        conflict == .deleted
                            ? FilesL10n.text("Save as new file", ko: "새 파일로 저장", locale)
                            : FilesL10n.text("Overwrite", ko: "덮어쓰기", locale),
                        isDestructive: conflict == .changed, action: onOverwrite
                    )
                    if conflict == .changed {
                        GoatSecondaryButton(FilesL10n.text("Reload", ko: "다시 불러오기", locale), action: onReload)
                    }
                }
            } else if let error = editor.errorMessage {
                notice(title: FilesL10n.text("Not saved", ko: "저장하지 못했어요", locale), message: error) {}
            }
            textEditor
        }
        .disabled(editor.isSaving)
        .background(palette.sheet.color)
    }

    private func title(_ conflict: FileEditModel.Conflict) -> String {
        conflict == .deleted
            ? FilesL10n.text("This file was deleted", ko: "파일이 삭제됐어요", locale)
            : FilesL10n.text("This file changed on the computer", ko: "컴퓨터에서 파일이 바뀌었어요", locale)
    }

    private func message(_ conflict: FileEditModel.Conflict) -> String {
        conflict == .deleted
            ? FilesL10n.text("Your text is still here. Save it to make the file again.", ko: "입력한 내용은 그대로 있어요. 저장하면 파일을 다시 만들어요.", locale)
            : FilesL10n.text(
                "Overwrite it with your text, or reload it and lose your edits.",
                ko: "입력한 내용으로 덮어쓰거나, 다시 불러오고 편집한 내용을 버릴 수 있어요.", locale
            )
    }

    private func notice<Actions: View>(title: String, message: String, @ViewBuilder actions: () -> Actions) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(title).font(.subheadline.weight(.semibold)).foregroundStyle(palette.foreground.color)
            Text(message).font(.caption).foregroundStyle(palette.foregroundMuted.color).fixedSize(horizontal: false, vertical: true)
            HStack(spacing: 8) { actions() }.padding(.top, 4)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.horizontal, 16)
        .padding(.vertical, 12)
        .background(palette.groupedCard.color)
        .overlay(alignment: .bottom) {
            Rectangle().fill(palette.border.color).frame(height: GoatTokens.Layout.hairlineWidth)
        }
        .accessibilityElement(children: .contain)
    }

    @ViewBuilder private var textEditor: some View {
        let label = FilesL10n.text("File contents", ko: "파일 내용", locale)
        #if canImport(UIKit)
        FileTextView(text: $editor.draft, color: UIColor(palette.foreground.color), fontSize: fontSize, isEditable: !editor.isSaving, label: label)
            .ignoresSafeArea(.container, edges: .bottom)
        #else
        TextEditor(text: $editor.draft)
            .font(.system(size: fontSize, design: .monospaced))
            .foregroundStyle(palette.foreground.color)
            .scrollContentBackground(.hidden)
            .autocorrectionDisabled()
            .accessibilityLabel(label)
        #endif
    }
}

#if canImport(UIKit)
/// A plain text view: SwiftUI's own editor keeps smart quotes and dashes on, which would change code.
private struct FileTextView: UIViewRepresentable {
    @Binding var text: String
    let color: UIColor
    let fontSize: CGFloat
    let isEditable: Bool
    let label: String

    func makeCoordinator() -> Coordinator { Coordinator(text: $text) }

    func makeUIView(context: Context) -> UITextView {
        let view = UITextView()
        view.delegate = context.coordinator
        view.backgroundColor = .clear
        view.autocorrectionType = .no
        view.autocapitalizationType = .none
        view.spellCheckingType = .no
        view.smartQuotesType = .no
        view.smartDashesType = .no
        view.smartInsertDeleteType = .no
        view.keyboardDismissMode = .interactive
        view.alwaysBounceVertical = true
        view.textContainerInset = UIEdgeInsets(top: 8, left: 12, bottom: 24, right: 12)
        view.text = text
        return view
    }

    func updateUIView(_ view: UITextView, context: Context) {
        context.coordinator.text = $text
        // Replacing the text while Korean or Japanese is being composed breaks the composition.
        if view.markedTextRange == nil, view.text != text { view.text = text }
        let font = UIFont.monospacedSystemFont(ofSize: fontSize, weight: .regular)
        if view.font != font { view.font = font }
        if view.textColor != color { view.textColor = color }
        view.isEditable = isEditable
        view.accessibilityLabel = label
    }

    @MainActor final class Coordinator: NSObject, UITextViewDelegate {
        var text: Binding<String>
        init(text: Binding<String>) { self.text = text }
        func textViewDidChange(_ view: UITextView) { text.wrappedValue = view.text }
    }
}
#endif
