import SwiftUI
#if canImport(UIKit)
import UIKit
#endif

/// Modifier keys held with a hardware Return.
public struct ComposerReturnKeyModifiers: OptionSet, Sendable, Hashable, CustomStringConvertible {
    public let rawValue: Int
    public init(rawValue: Int) { self.rawValue = rawValue }

    public static let shift = ComposerReturnKeyModifiers(rawValue: 1 << 0)
    public static let command = ComposerReturnKeyModifiers(rawValue: 1 << 1)

    public var description: String {
        [contains(.command) ? "command" : nil, contains(.shift) ? "shift" : nil]
            .compactMap { $0 }
            .joined(separator: "+")
    }
}

/// What a hardware Return does. RN `GoatComposerEditorCoreView.swift:113-183`: in `send` mode Return sends,
/// Shift-Return inserts a newline, Command-Return sends the alternate; in `newline` mode Return and Shift-Return
/// insert a newline, Command-Return sends, Command-Shift-Return sends the alternate.
public enum ComposerReturnKeyDecision: Sendable, Equatable {
    case send(alternate: Bool)
    case newline

    public static func decide(
        enterBehavior: ComposerEnterBehavior,
        modifiers: ComposerReturnKeyModifiers
    ) -> ComposerReturnKeyDecision {
        let command = modifiers.contains(.command)
        let shift = modifiers.contains(.shift)
        switch enterBehavior {
        case .send:
            if command { return .send(alternate: true) }
            return shift ? .newline : .send(alternate: false)
        case .newline:
            if command { return .send(alternate: shift) }
            return .newline
        }
    }
}

/// Pure state-machine logic synchronizing `UITextView` Korean/CJK IME composition with SwiftUI bindings (`P0-01`).
/// Ensures Hangul composition (e.g. `"네"`, `"확인"`) immediately hides the placeholder and syncs live draft text
/// so tapping Send commits `"확인"` without truncating to `"확"`, while preventing SwiftUI re-renders from
/// clobbering active `markedTextRange` state.
public enum ComposerIMESyncEngine {
    public struct TextChangeOutcome: Sendable, Equatable {
        public let syncedText: String
        public let hidePlaceholder: Bool

        public init(syncedText: String, hidePlaceholder: Bool) {
            self.syncedText = syncedText
            self.hidePlaceholder = hidePlaceholder
        }
    }

    public enum ExternalTextAction: Sendable, Equatable {
        case noop
        case setText(String)
        case unmarkAndSetText(String)
    }

    public struct SendCommitOutcome: Sendable, Equatable {
        public let shouldUnmark: Bool
        public let committedText: String

        public init(shouldUnmark: Bool, committedText: String) {
            self.shouldUnmark = shouldUnmark
            self.committedText = committedText
        }
    }

    /// Always syncs text and hides placeholder even when `hasMarkedText == true` (Korean Hangul composition).
    public static func handleTextChange(viewText: String, hasMarkedText: Bool) -> TextChangeOutcome {
        TextChangeOutcome(
            syncedText: viewText,
            hidePlaceholder: !viewText.isEmpty || hasMarkedText
        )
    }

    /// Decides whether an incoming SwiftUI `bindingText` update should touch `UITextView.text`.
    /// - When `hasMarkedText == false` and `viewText != bindingText`, always returns `.setText(bindingText)` so
    ///   prefilled/restored drafts populate even on initial mount (`C-Gate P1`).
    /// - When `hasMarkedText == true` and `bindingText == lastSyncedText`, returns `.noop` so active Korean/CJK IME
    ///   composition is never clobbered by SwiftUI re-renders.
    /// - When `hasMarkedText == true` and an external reset clears `bindingText` to `""` (e.g. Send), returns
    ///   `.unmarkAndSetText("")` so stale Hangul text clears cleanly.
    public static func resolveExternalTextUpdate(
        bindingText: String,
        viewText: String,
        lastSyncedText: String,
        hasMarkedText: Bool
    ) -> ExternalTextAction {
        if hasMarkedText {
            guard bindingText != lastSyncedText else { return .noop }
            return bindingText.isEmpty ? .unmarkAndSetText(bindingText) : .noop
        }
        return viewText != bindingText ? .setText(bindingText) : .noop
    }

    /// Placeholder visibility guard covering active IME composition and non-empty text.
    public static func shouldHidePlaceholder(
        viewText: String,
        bindingText: String,
        hasMarkedText: Bool
    ) -> Bool {
        !viewText.isEmpty || !bindingText.isEmpty || hasMarkedText
    }

    /// Commits active IME composition synchronously before Send reads the draft text.
    public static func commitOnSend(viewText: String, hasMarkedText: Bool) -> SendCommitOutcome {
        SendCommitOutcome(shouldUnmark: hasMarkedText, committedText: viewText)
    }
}

#if os(iOS)
/// Native multi-line composer editor: a `UITextView` whose hardware Return key commands take priority over
/// the system newline (RN `GoatComposerEditorCoreView.swift:113-142`), growing from one to six lines.
struct ComposerTextEditor: UIViewRepresentable {
    @Binding var text: String
    let placeholder: String
    let textColor: UIColor
    let placeholderColor: UIColor
    let tintColor: UIColor
    let enterBehavior: ComposerEnterBehavior
    /// Caret as a UTF-16 offset (end of the selection), reported only when no IME text is marked.
    var onSelectionChange: (Int) -> Void = { _ in }
    /// A caret to apply after a programmatic insert (an @ mention); cleared through onCursorApplied.
    var cursorRequest: Int?
    var onCursorApplied: () -> Void = {}
    /// A one-shot request to take focus and move the caret (e.g. after "Use template"); cleared through onFocusApplied.
    var focusRequest: ComposerFocusRequest? = nil
    var onFocusApplied: (UInt64) -> Void = { _ in }
    /// Each new value asks this text view, and nothing else, to give up the keyboard (a feed tap, RN collapseComposer).
    var blurRequests = 0
    /// False while the composer slot is hidden (a question is pending): the text view takes no focus, no typing and no
    /// hardware Return.
    var acceptsInput = true
    let onSubmit: (_ alternate: Bool) -> Void

    static let font = UIFont.systemFont(ofSize: 16)
    static let maxLines: CGFloat = 6
    static let verticalInset: CGFloat = 8

    func makeCoordinator() -> Coordinator { Coordinator(self) }

    func makeUIView(context: Context) -> ComposerKeyTextView {
        let view = ComposerKeyTextView()
        view.delegate = context.coordinator
        view.font = Self.font
        view.backgroundColor = .clear
        view.isScrollEnabled = false
        view.textContainerInset = UIEdgeInsets(top: Self.verticalInset, left: 0, bottom: Self.verticalInset, right: 0)
        view.textContainer.lineFragmentPadding = 0
        view.adjustsFontForContentSizeCategory = true
        view.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        view.addSubview(view.placeholderLabel)
        view.placeholderLabel.font = Self.font
        view.text = text
        view.placeholderLabel.isHidden = ComposerIMESyncEngine.shouldHidePlaceholder(
            viewText: text,
            bindingText: text,
            hasMarkedText: false
        )
        // Requests made before this view existed are not for it.
        context.coordinator.lastBlurRequests = blurRequests
        context.coordinator.lastSyncedText = text
        return view
    }

    func updateUIView(_ view: ComposerKeyTextView, context: Context) {
        context.coordinator.parent = self
        view.acceptsInput = acceptsInput
        let hasMarked = view.markedTextRange != nil
        switch ComposerIMESyncEngine.resolveExternalTextUpdate(
            bindingText: text,
            viewText: view.text ?? "",
            lastSyncedText: context.coordinator.lastSyncedText,
            hasMarkedText: hasMarked
        ) {
        case .noop:
            break
        case .setText(let nextText):
            view.text = nextText
            context.coordinator.lastSyncedText = nextText
        case .unmarkAndSetText(let nextText):
            view.unmarkText()
            view.text = nextText
            context.coordinator.lastSyncedText = nextText
        }
        if let request = cursorRequest, view.markedTextRange == nil {
            let length = (view.text as NSString).length
            view.selectedRange = NSRange(location: min(max(request, 0), length), length: 0)
            DispatchQueue.main.async { onCursorApplied() }
        }
        if blurRequests != context.coordinator.lastBlurRequests {
            context.coordinator.lastBlurRequests = blurRequests
            // Only its own focus: a feed tap while Find or a card field holds the keyboard ends nothing (RN blur is a
            // no-op on an unfocused editor).
            if view.isFirstResponder { view.resignFirstResponder() }
        }
        if let request = focusRequest, context.coordinator.lastAppliedFocusRequestID != request.id {
            context.coordinator.lastAppliedFocusRequestID = request.id
            // A hidden composer consumes the request without taking focus.
            if acceptsInput, !view.isFirstResponder {
                view.becomeFirstResponder()
            }
            if acceptsInput, view.markedTextRange == nil,
               let offset = ComposerFocusSelectionResolver.utf16Offset(for: request.selection, text: view.text) {
                view.selectedRange = NSRange(location: offset, length: 0)
                onSelectionChange(offset)
            }
            let requestID = request.id
            DispatchQueue.main.async { onFocusApplied(requestID) }
        }
        view.textColor = textColor
        view.tintColor = tintColor
        view.placeholderLabel.text = placeholder
        view.placeholderLabel.textColor = placeholderColor
        view.placeholderLabel.isHidden = ComposerIMESyncEngine.shouldHidePlaceholder(
            viewText: view.text ?? "",
            bindingText: text,
            hasMarkedText: view.markedTextRange != nil
        )
        view.accessibilityLabel = placeholder
        view.onReturn = { [weak coordinator = context.coordinator] modifiers in
            let decision = ComposerReturnKeyDecision.decide(enterBehavior: enterBehavior, modifiers: modifiers)
            switch decision {
            case .send(let alternate):
                let commit = ComposerIMESyncEngine.commitOnSend(
                    viewText: view.text ?? "",
                    hasMarkedText: view.markedTextRange != nil
                )
                if commit.shouldUnmark {
                    view.unmarkText()
                }
                let finalText = view.text ?? commit.committedText
                coordinator?.lastSyncedText = finalText
                if text != finalText {
                    text = finalText
                }
                onSubmit(alternate)
            case .newline:
                view.insertText("\n")
            }
        }
    }

    func sizeThatFits(_ proposal: ProposedViewSize, uiView: ComposerKeyTextView, context: Context) -> CGSize? {
        let width = proposal.width ?? uiView.bounds.width
        guard width > 0 else { return nil }
        let fitting = uiView.sizeThatFits(CGSize(width: width, height: .greatestFiniteMagnitude))
        let lineHeight = Self.font.lineHeight
        let maxHeight = lineHeight * Self.maxLines + Self.verticalInset * 2
        uiView.isScrollEnabled = fitting.height > maxHeight
        return CGSize(width: width, height: min(max(fitting.height, lineHeight + Self.verticalInset * 2), maxHeight))
    }

    final class Coordinator: NSObject, UITextViewDelegate {
        var parent: ComposerTextEditor
        var lastAppliedFocusRequestID: UInt64?
        var lastBlurRequests = 0
        var lastSyncedText = ""
        init(_ parent: ComposerTextEditor) { self.parent = parent }

        func textViewDidChange(_ textView: UITextView) {
            let outcome = ComposerIMESyncEngine.handleTextChange(
                viewText: textView.text ?? "",
                hasMarkedText: textView.markedTextRange != nil
            )
            lastSyncedText = outcome.syncedText
            if parent.text != outcome.syncedText {
                parent.text = outcome.syncedText
            }
            (textView as? ComposerKeyTextView)?.placeholderLabel.isHidden = outcome.hidePlaceholder
        }

        func textViewDidChangeSelection(_ textView: UITextView) {
            let range = textView.selectedRange
            parent.onSelectionChange(range.location + range.length)
        }

        func textViewDidEndEditing(_ textView: UITextView) {
            let finalText = textView.text ?? ""
            lastSyncedText = finalText
            if parent.text != finalText {
                parent.text = finalText
            }
            (textView as? ComposerKeyTextView)?.placeholderLabel.isHidden = ComposerIMESyncEngine.shouldHidePlaceholder(
                viewText: finalText,
                bindingText: finalText,
                hasMarkedText: textView.markedTextRange != nil
            )
        }
    }
}

/// `UITextView` exposing Return / Shift-Return / Command-Return / Command-Shift-Return as priority key commands.
final class ComposerKeyTextView: UITextView {
    let placeholderLabel = UILabel()
    var onReturn: ((ComposerReturnKeyModifiers) -> Void)?
    /// False while the composer slot is hidden: no focus (hardware Tab included), no typing, no Return key commands.
    var acceptsInput = true {
        didSet {
            guard acceptsInput != oldValue else { return }
            isEditable = acceptsInput
            if !acceptsInput, isFirstResponder { resignFirstResponder() }
        }
    }

    override var canBecomeFirstResponder: Bool {
        acceptsInput && super.canBecomeFirstResponder
    }

    override var keyCommands: [UIKeyCommand]? {
        guard acceptsInput else { return [] }
        let combos: [(UIKeyModifierFlags, ComposerReturnKeyModifiers)] = [
            ([], []), (.shift, .shift), (.command, .command), ([.command, .shift], [.command, .shift]),
        ]
        return combos.map { flags, _ in
            let command = UIKeyCommand(input: "\r", modifierFlags: flags, action: #selector(handleReturn(_:)))
            command.wantsPriorityOverSystemBehavior = true
            return command
        }
    }

    @objc private func handleReturn(_ sender: UIKeyCommand) {
        guard acceptsInput else { return }
        var modifiers: ComposerReturnKeyModifiers = []
        if sender.modifierFlags.contains(.shift) { modifiers.insert(.shift) }
        if sender.modifierFlags.contains(.command) { modifiers.insert(.command) }
        // Commit active IME composition (e.g. final Korean syllable in "확인") before notifying onReturn.
        if markedTextRange != nil {
            unmarkText()
            delegate?.textViewDidChange?(self)
            // Only swallow plain Return when no modifier was held; onReturn handles .send vs .newline cleanly.
            if modifiers.isEmpty {
                return
            }
        }
        onReturn?(modifiers)
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        placeholderLabel.frame = CGRect(
            x: textContainerInset.left,
            y: textContainerInset.top,
            width: bounds.width - textContainerInset.left - textContainerInset.right,
            height: placeholderLabel.font.lineHeight
        )
    }
}
#endif

