#if os(iOS)
import SwiftUI
import UIKit

/// The live view's text field. SwiftUI's field cannot report a Delete with nothing left to delete, so this one passes it on,
/// together with Return and the special keys of a hardware keyboard.
struct RemoteBrowserTextField: UIViewRepresentable {
    let placeholder: String
    @Binding var text: String
    @Binding var isEditing: Bool
    let onSubmit: () -> Void
    let onKey: (RemoteBrowserKey) -> Void

    func makeCoordinator() -> Coordinator { Coordinator(self) }

    func makeUIView(context: Context) -> KeyForwardingField {
        let field = KeyForwardingField()
        field.delegate = context.coordinator
        field.font = .preferredFont(forTextStyle: .body)
        field.adjustsFontForContentSizeCategory = true
        field.autocorrectionType = .no
        field.autocapitalizationType = .none
        field.spellCheckingType = .no
        field.returnKeyType = .send
        field.setContentHuggingPriority(.defaultLow, for: .horizontal)
        field.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        field.addTarget(context.coordinator, action: #selector(Coordinator.changed(_:)), for: .editingChanged)
        return field
    }

    func updateUIView(_ field: KeyForwardingField, context: Context) {
        context.coordinator.parent = self
        field.onKey = onKey
        field.accessibilityLabel = placeholder
        field.attributedPlaceholder = NSAttributedString(string: placeholder, attributes: [
            .foregroundColor: UIColor(context.environment.goatPalette.foregroundMuted.color),
        ])
        field.textColor = UIColor(context.environment.goatPalette.foreground.color)
        // Never rewrite the text under a Korean, Japanese or Chinese composition that is still open. Send and the key row empty
        // the text, and that ends a composition too, or the next key would bring back what was already sent.
        if field.text != text, field.markedTextRange == nil || text.isEmpty {
            field.text = text
            context.coordinator.known = text
        }
        if isEditing, !field.isFirstResponder {
            Task { @MainActor in if field.window != nil { field.becomeFirstResponder() } }
        } else if !isEditing, field.isFirstResponder {
            Task { @MainActor in field.resignFirstResponder() }
        }
    }

    @MainActor
    final class Coordinator: NSObject, UITextFieldDelegate {
        var parent: RemoteBrowserTextField
        /// What the field held when it and the draft last agreed.
        var known = ""
        init(_ parent: RemoteBrowserTextField) { self.parent = parent }

        @objc func changed(_ field: UITextField) { take(field) }

        /// Text that could not be sent returns in front of the draft. The field does not show it while a composition is open or once it
        /// goes away, so what it holds must not replace it.
        private func take(_ field: UITextField) {
            let typed = field.text ?? "", draft = parent.text
            let returned = draft != known && draft.hasSuffix(known) ? draft.dropLast(known.count) : ""
            parent.text = returned + typed
            known = typed
        }

        func textFieldDidEndEditing(_ field: UITextField) {
            take(field)
            parent.isEditing = false
        }

        /// The keyboard stays up, so several lines or fields can follow.
        func textFieldShouldReturn(_ field: UITextField) -> Bool {
            if field.markedTextRange != nil { field.unmarkText() }
            take(field)
            parent.onSubmit()
            field.text = parent.text
            known = parent.text
            return false
        }
    }

    final class KeyForwardingField: UITextField {
        var onKey: ((RemoteBrowserKey) -> Void)?

        private static let forwarded: [String: RemoteBrowserKey] = [
            "\t": .tab, UIKeyCommand.inputEscape: .escape,
            UIKeyCommand.inputLeftArrow: .arrowLeft, UIKeyCommand.inputUpArrow: .arrowUp,
            UIKeyCommand.inputDownArrow: .arrowDown, UIKeyCommand.inputRightArrow: .arrowRight,
        ]

        private var isEmpty: Bool { (text ?? "").isEmpty && markedTextRange == nil }

        /// While the field holds text, the arrows and Escape of a hardware keyboard edit that text.
        override var keyCommands: [UIKeyCommand]? {
            guard isEmpty else { return super.keyCommands }
            return Self.forwarded.keys.sorted().map { input in
                let command = UIKeyCommand(input: input, modifierFlags: [], action: #selector(forward(_:)))
                command.wantsPriorityOverSystemBehavior = true
                return command
            }
        }

        @objc private func forward(_ command: UIKeyCommand) {
            if let input = command.input, let key = Self.forwarded[input] { onKey?(key) }
        }

        override func deleteBackward() {
            let wasEmpty = isEmpty
            super.deleteBackward()
            if wasEmpty { onKey?(.backspace) }
        }
    }
}
#endif
