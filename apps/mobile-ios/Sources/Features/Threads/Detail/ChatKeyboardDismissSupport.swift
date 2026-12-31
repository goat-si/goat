import SwiftUI
#if canImport(UIKit)
import UIKit
#endif

/// What holds the keyboard when a chat feed is tapped.
enum ChatKeyboardOwner: Equatable, Sendable {
    /// Nothing has focus.
    case none
    /// The thread composer's own editor (`ComposerKeyTextView`).
    case composer
    /// Another editable field: the bot composer, a find bar, a card's answer field.
    case otherInput
    /// Selectable feed text. It has no keyboard, and it owns the reader's current text selection.
    case readOnlyText
}

/// Which keyboards a tap on a chat feed closes.
enum ChatKeyboardDismissScope: Equatable, Sendable {
    /// Threads: Find and a pending question's answer keep their keyboard (RN `collapseComposer`,
    /// `ThreadDetailScreen.tsx:1366-1371`).
    case composerOnly
    /// GOAT Bot chat: any editable field gives up the keyboard.
    case anyInput
}

enum ChatKeyboardDismissPolicy {
    static func shouldResign(owner: ChatKeyboardOwner, scope: ChatKeyboardDismissScope) -> Bool {
        switch owner {
        case .none, .readOnlyText: false
        case .composer: true
        case .otherInput: scope == .anyInput
        }
    }
}

/// Keeps the keyboard when the tapped control itself turned to the composer: it asked for focus ("Use template") or
/// wrote a draft ("Edit" on a failed message). The tap and the control's action land in the same touch in either order,
/// so the tap is judged a moment later.
@MainActor
final class ChatKeyboardDismissGate {
    static let judgeDelayMs: UInt64 = 60
    private var pendingTap: Task<Void, Never>?
    private var composerChangedAt: Date?

    func composerChanged(now: Date = Date()) { composerChangedAt = now }

    /// Whether a tap at `tappedAt` closes the keyboard: no control turned to the composer around that touch.
    func closesKeyboard(tappedAt: Date) -> Bool {
        guard let composerChangedAt else { return true }
        return composerChangedAt.timeIntervalSince(tappedAt) < -Double(Self.judgeDelayMs) / 1_000
    }

    func tapped(_ dismiss: @escaping @MainActor () -> Void) {
        let tappedAt = Date()
        pendingTap?.cancel()
        pendingTap = Task { @MainActor [weak self] in
            try? await Task.sleep(for: .milliseconds(Self.judgeDelayMs))
            guard !Task.isCancelled, let self, self.closesKeyboard(tappedAt: tappedAt) else { return }
            dismiss()
        }
    }
}

/// What a control in the feed can change on the composer.
struct ChatComposerActivity: Equatable {
    let focusRequest: UInt64
    let draft: String
}

/// Closes the keyboard from a chat feed: a tap anywhere on the feed, or a drag down into the keyboard. The tap is only
/// watched (`ThreadFeedTapRecognizer` never cancels a touch), so links, buttons and text selection keep working.
struct ChatKeyboardDismissModifier: ViewModifier {
    let scope: ChatKeyboardDismissScope
    /// Read in this modifier's own body, so typing never re-evaluates the feed.
    let composer: @MainActor () -> ChatComposerActivity
    @State private var gate = ChatKeyboardDismissGate()

    func body(content: Content) -> some View {
        content
            // Programmatic scrolls (following a streaming reply) never move the keyboard in this mode; only a finger does.
            .scrollDismissesKeyboard(.interactively)
            .onChange(of: composer()) { _, _ in gate.composerChanged() }
            #if canImport(UIKit)
            .background(ThreadFeedTapRecognizer { [gate, scope] in
                gate.tapped { ChatKeyboardDismisser.dismiss(scope: scope) }
            })
            #endif
    }
}

#if canImport(UIKit)
@MainActor
enum ChatKeyboardDismisser {
    static func owner(of responder: UIResponder?) -> ChatKeyboardOwner {
        switch responder {
        case is ComposerKeyTextView: .composer
        case let text as UITextView: text.isEditable ? .otherInput : .readOnlyText
        case is any UITextInput: .otherInput
        default: .none
        }
    }

    /// Resigns the focused field directly. UIKit commits a half-typed Hangul syllable as the field lets go, so the draft
    /// keeps every letter.
    static func dismiss(scope: ChatKeyboardDismissScope) {
        dismiss(UIResponder.goatCurrentFirstResponder(), scope: scope)
    }

    /// The field with the keyboard. The hidden inputs of a web page or a terminal are not one.
    static func focusedField(in window: UIWindow) -> UIView? {
        let focused = UIResponder.goatCurrentFirstResponder()
        guard let field = (focused as? UITextField) ?? (focused as? UITextView).flatMap({ $0.isEditable ? $0 : nil }) else { return nil }
        return field.window === window ? field : nil
    }

    static func dismiss(_ focused: UIResponder?, scope: ChatKeyboardDismissScope) {
        guard ChatKeyboardDismissPolicy.shouldResign(owner: owner(of: focused), scope: scope) else { return }
        focused?.resignFirstResponder()
    }
}

private extension UIResponder {
    private static weak var reportedFirstResponder: UIResponder?

    static func goatCurrentFirstResponder() -> UIResponder? {
        reportedFirstResponder = nil
        // An action sent to nil is delivered to the first responder.
        UIApplication.shared.sendAction(#selector(goatReportFirstResponder), to: nil, from: nil, for: nil)
        return reportedFirstResponder
    }

    @objc func goatReportFirstResponder() { UIResponder.reportedFirstResponder = self }
}
#endif
