import SwiftUI
#if canImport(UIKit)
import UIKit
import UniformTypeIdentifiers
#endif

typealias ComposerImagePasteHandler = @MainActor ([ComposerPastedImagePayload]) -> Void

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

    /// Stateful external-update guard preventing SwiftUI re-renders (such as incoming tool calls or
    /// `read_page` refreshes) from clobbering active typing, jumping the caret, or unmarking Korean
    /// Hangul IME composition when `bindingText` lags behind `UITextView.text`.
    public struct ExternalSyncState: Sendable, Equatable {
        public private(set) var lastSyncedText: String
        public private(set) var lastObservedBindingText: String
        public private(set) var recentLocalSyncs: [String]
        public private(set) var lastAppliedExternalRevision: UInt64

        public static let maxRecentLocalSyncs = 64

        public init(initialText: String = "", initialExternalRevision: UInt64 = 0) {
            self.lastSyncedText = initialText
            self.lastObservedBindingText = initialText
            self.recentLocalSyncs = []
            self.lastAppliedExternalRevision = initialExternalRevision
        }

        /// Records a user keystroke / IME update emitted by `UITextViewDelegate.textViewDidChange`.
        public mutating func recordLocalChange(_ syncedText: String) {
            lastSyncedText = syncedText
            if recentLocalSyncs.last != syncedText {
                recentLocalSyncs.append(syncedText)
                if recentLocalSyncs.count > Self.maxRecentLocalSyncs {
                    recentLocalSyncs.removeFirst(recentLocalSyncs.count - Self.maxRecentLocalSyncs)
                }
            }
        }

        /// Records an explicit local commit (e.g. end editing or Return-key send commit).
        public mutating func recordCommittedLocalText(_ text: String) {
            recordLocalChange(text)
        }

        /// Resolves whether `updateUIView` should mutate `UITextView.text` / `markedTextRange`.
        /// When `tracksExternalMutations == true` (Thread & NewTask composers), ONLY an explicit
        /// `externalMutationRevision` change may overwrite a focused editor — guaranteeing that even
        /// heavy tool-call stalls after 16+ Hangul keystrokes NEVER call `unmarkText()`, NEVER
        /// overwrite `view.text`, and NEVER move `selectedRange`.
        public mutating func resolveExternalUpdate(
            bindingText: String,
            viewText: String,
            hasMarkedText: Bool,
            isFirstResponder: Bool,
            externalMutationRevision: UInt64,
            tracksExternalMutations: Bool = false
        ) -> ExternalTextAction {
            if externalMutationRevision != lastAppliedExternalRevision {
                lastAppliedExternalRevision = externalMutationRevision
                lastObservedBindingText = bindingText
                recentLocalSyncs.removeAll()
                lastSyncedText = bindingText
                guard viewText != bindingText else { return .noop }
                return hasMarkedText ? .unmarkAndSetText(bindingText) : .setText(bindingText)
            }

            if bindingText == viewText {
                lastObservedBindingText = bindingText
                lastSyncedText = bindingText
                if bindingText == recentLocalSyncs.last {
                    recentLocalSyncs.removeAll()
                } else if let idx = recentLocalSyncs.lastIndex(of: bindingText) {
                    recentLocalSyncs.removeFirst(idx + 1)
                }
                return .noop
            }

            if isFirstResponder {
                if tracksExternalMutations {
                    // Caller bumps `externalMutationRevision` on every genuine programmatic draft mutation;
                    // any unversioned mismatch while focused is strictly a stale SwiftUI render.
                    return .noop
                }
                if bindingText == lastObservedBindingText {
                    return .noop
                }
                if let idx = recentLocalSyncs.firstIndex(of: bindingText) {
                    recentLocalSyncs.removeFirst(idx + 1)
                    lastObservedBindingText = bindingText
                    return .noop
                }
                if hasMarkedText {
                    return .noop
                }
                lastObservedBindingText = bindingText
                lastSyncedText = bindingText
                recentLocalSyncs.removeAll()
                return .setText(bindingText)
            }

            lastObservedBindingText = bindingText
            if hasMarkedText {
                guard bindingText.isEmpty else { return .noop }
                lastSyncedText = bindingText
                recentLocalSyncs.removeAll()
                return .unmarkAndSetText(bindingText)
            }
            lastSyncedText = bindingText
            recentLocalSyncs.removeAll()
            return .setText(bindingText)
        }
    }
}

/// Non-observable `@MainActor` tracker distinguishing user-typed `ComposerTextEditor` edits from
/// programmatic external `draftText` mutations (Send clear, `restoreFailedDraft`, `startSideChat`,
/// `releaseResolvedDecisions`, "Use template", Mention/Slash/Dictation, queued edit) without
/// causing extra SwiftUI re-renders or false bumps on unrelated `sendErrorMessage` updates.
@MainActor
public final class ComposerDraftOriginTracker {
    private var pendingEditorEmits: [String] = []
    private static let maxPending = 64

    public init() {}

    /// Records a value written by `ComposerTextEditor`'s binding setter during user typing.
    public func recordEditorEmit(_ text: String) {
        if pendingEditorEmits.last != text {
            pendingEditorEmits.append(text)
            if pendingEditorEmits.count > Self.maxPending {
                pendingEditorEmits.removeFirst(pendingEditorEmits.count - Self.maxPending)
            }
        }
    }

    /// Returns `true` if `observedDraft` matches a pending editor-emitted value (consuming up to it),
    /// or `false` if `observedDraft` came from an external programmatic mutation (clearing pending emits).
    public func consumeEditorEmitIfMatching(_ observedDraft: String) -> Bool {
        if let idx = pendingEditorEmits.firstIndex(of: observedDraft) {
            pendingEditorEmits.removeFirst(idx + 1)
            return true
        }
        pendingEditorEmits.removeAll()
        return false
    }

    /// Clears pending editor emits after an explicit programmatic reset (e.g. Send).
    public func resetPending() {
        pendingEditorEmits.removeAll()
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
    /// Monotonic counter bumped only on explicit programmatic draft mutations (Send clear, Mention/Slash insert,
    /// Dictation commit, template fill, queued-message edit/cancel, side-chat clear, failed-send restore) so
    /// SwiftUI tool-call re-renders never clobber active typing or Korean Hangul IME composition.
    var externalMutationRevision: UInt64 = 0
    /// True when the host view wires `ComposerDraftOriginTracker` and bumps `externalMutationRevision` on every
    /// programmatic mutation, allowing `updateUIView` to unconditionally ignore unversioned stale bindings while focused.
    var tracksExternalMutations: Bool = false
    /// False while the composer slot is hidden (a question is pending): the text view takes no focus, no typing and no
    /// hardware Return.
    var acceptsInput = true
    /// Called when the person pastes one or more clipboard images without plain text (`W5-P1-2`).
    var onPasteImages: ComposerImagePasteHandler = { _ in }
    /// Reserve the destination before a large clipboard image is encoded off the main actor.
    var beginImagePaste: (@MainActor (Int) -> ComposerImagePasteHandler?)?
    /// Called with pasted text; anything but `.insert` keeps it out of the field.
    var onPasteText: (_ text: String, _ selectionLength: Int) -> ComposerPasteHandling = { _, _ in .insert }
    /// Where the picked references stand in this text, to tint each as one token.
    var mentionRanges: (String) -> [NSRange] = { _ in [] }
    let onSubmit: (_ alternate: Bool) -> Void

    static let font = UIFont.systemFont(ofSize: 16)
    static let maxLines: CGFloat = 6
    static let verticalInset: CGFloat = 8
    /// One line, in whole points. A line with Hangul in it is a fraction higher than one without.
    static let lineStep = font.lineHeight.rounded(.up)
    static let maxHeight = lineStep * maxLines + verticalInset * 2

    /// The height of the lines that a text of this height has. The same number of lines always gives the same height.
    static func height(fitting textHeight: CGFloat) -> CGFloat {
        let lines = ((textHeight - verticalInset * 2) / font.lineHeight).rounded()
        return min(max(lines, 1), maxLines) * lineStep + verticalInset * 2
    }

    func makeCoordinator() -> Coordinator { Coordinator(self) }

    func makeUIView(context: Context) -> ComposerKeyTextView {
        let view = ComposerKeyTextView()
        view.delegate = context.coordinator
        view.font = Self.font
        view.backgroundColor = .clear
        // For good: turning it on and off while the height is measured lays the text out again under the caret.
        view.isScrollEnabled = true
        view.showsVerticalScrollIndicator = false
        view.textContainerInset = UIEdgeInsets(top: Self.verticalInset, left: 0, bottom: Self.verticalInset, right: 0)
        view.textContainer.lineFragmentPadding = 0
        view.adjustsFontForContentSizeCategory = true
        view.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        view.addSubview(view.placeholderLabel)
        view.placeholderLabel.font = Self.font
        view.text = text
        view.textColor = textColor
        view.tintColor = tintColor
        view.placeholderLabel.text = placeholder
        view.placeholderLabel.textColor = placeholderColor
        let hidePlaceholder = ComposerIMESyncEngine.shouldHidePlaceholder(
            viewText: text,
            bindingText: text,
            hasMarkedText: false
        )
        view.placeholderLabel.isHidden = hidePlaceholder
        view.accessibilityLabel = placeholder
        // Requests made before this view existed are not for it.
        context.coordinator.lastBlurRequests = blurRequests
        context.coordinator.syncState = ComposerIMESyncEngine.ExternalSyncState(
            initialText: text,
            initialExternalRevision: externalMutationRevision
        )
        context.coordinator.lastAppliedTextColor = textColor
        context.coordinator.lastAppliedTintColor = tintColor
        context.coordinator.lastAppliedPlaceholderColor = placeholderColor
        context.coordinator.lastAppliedPlaceholder = placeholder
        context.coordinator.lastAppliedPlaceholderHidden = hidePlaceholder
        context.coordinator.lastAppliedAccessibilityLabel = placeholder
        let isDark = ComposerInlineTokens.isDarkInterface(for: textColor, traitCollection: view.traitCollection)
        if ComposerInlineTokens.applyLiveComposerHighlights(
            to: view,
            baseFont: Self.font,
            baseTextColor: textColor,
            isDark: isDark,
            mentions: mentionRanges(text)
        ) {
            context.coordinator.lastHighlightedText = text
            context.coordinator.lastHighlightedIsDark = isDark
        }
        return view
    }

    func updateUIView(_ view: ComposerKeyTextView, context: Context) {
        let coordinator = context.coordinator
        coordinator.parent = self
        coordinator.noteUpdate()
        coordinator.isUpdatingView = true
        defer { coordinator.isUpdatingView = false }
        if view.acceptsInput != acceptsInput {
            view.acceptsInput = acceptsInput
        }
        let hasMarked = view.markedTextRange != nil
        switch coordinator.syncState.resolveExternalUpdate(
            bindingText: text,
            viewText: view.text ?? "",
            hasMarkedText: hasMarked,
            isFirstResponder: view.isFirstResponder,
            externalMutationRevision: externalMutationRevision,
            tracksExternalMutations: tracksExternalMutations
        ) {
        case .noop:
            break
        case .setText(let nextText):
            view.text = nextText
            coordinator.lastHighlightedText = nil
        case .unmarkAndSetText(let nextText):
            view.unmarkText()
            view.text = nextText
            coordinator.lastHighlightedText = nil
        }
        if let request = cursorRequest {
            if view.markedTextRange == nil, coordinator.lastAppliedCursorRequest != request {
                coordinator.lastAppliedCursorRequest = request
                let length = (view.text as NSString).length
                let clamped = min(max(request, 0), length)
                let desired = NSRange(location: clamped, length: 0)
                if view.selectedRange != desired {
                    view.selectedRange = desired
                }
                DispatchQueue.main.async { onCursorApplied() }
            }
        } else {
            coordinator.lastAppliedCursorRequest = nil
        }
        if blurRequests != coordinator.lastBlurRequests {
            coordinator.lastBlurRequests = blurRequests
            // Only its own focus: a feed tap while Find or a card field holds the keyboard ends nothing (RN blur is a
            // no-op on an unfocused editor).
            if view.isFirstResponder { view.resignFirstResponder() }
        }
        if let request = focusRequest, coordinator.lastAppliedFocusRequestID != request.id {
            coordinator.lastAppliedFocusRequestID = request.id
            // A hidden composer consumes the request without taking focus.
            if acceptsInput, !view.isFirstResponder {
                view.becomeFirstResponder()
            }
            if ComposerFocusHookPolicy.shouldApplySelection(
                acceptsInput: acceptsInput,
                hasMarkedText: view.markedTextRange != nil
            ), let offset = ComposerFocusSelectionResolver.utf16Offset(for: request.selection, text: view.text) {
                let desired = NSRange(location: offset, length: 0)
                if view.selectedRange != desired {
                    view.selectedRange = desired
                }
                coordinator.lastReportedSelectionUTF16 = offset
                DispatchQueue.main.async { onSelectionChange(offset) }
            }
            let requestID = request.id
            DispatchQueue.main.async { onFocusApplied(requestID) }
        }
        // Guard every UIKit visual mutation against last-applied values so tool-call re-renders never
        // rewrite `UITextView.textColor` / `typingAttributes` / `tintColor` mid-Hangul composition.
        if !Self.colorsMatch(coordinator.lastAppliedTextColor, textColor, traits: view.traitCollection) {
            view.textColor = textColor
            coordinator.lastAppliedTextColor = textColor
            coordinator.lastHighlightedText = nil
        }
        if !Self.colorsMatch(coordinator.lastAppliedTintColor, tintColor, traits: view.traitCollection) {
            view.tintColor = tintColor
            coordinator.lastAppliedTintColor = tintColor
        }
        if coordinator.lastAppliedPlaceholder != placeholder {
            view.placeholderLabel.text = placeholder
            coordinator.lastAppliedPlaceholder = placeholder
        }
        if !Self.colorsMatch(coordinator.lastAppliedPlaceholderColor, placeholderColor, traits: view.traitCollection) {
            view.placeholderLabel.textColor = placeholderColor
            coordinator.lastAppliedPlaceholderColor = placeholderColor
        }
        let hidePlaceholder = ComposerIMESyncEngine.shouldHidePlaceholder(
            viewText: view.text ?? "",
            bindingText: text,
            hasMarkedText: view.markedTextRange != nil
        )
        if coordinator.lastAppliedPlaceholderHidden != hidePlaceholder {
            view.placeholderLabel.isHidden = hidePlaceholder
            coordinator.lastAppliedPlaceholderHidden = hidePlaceholder
        }
        if coordinator.lastAppliedAccessibilityLabel != placeholder {
            view.accessibilityLabel = placeholder
            coordinator.lastAppliedAccessibilityLabel = placeholder
        }
        coordinator.refreshInlineTokenHighlightsIfSafe(in: view)
        view.beginImagePaste = beginImagePaste ?? { [onPasteImages] _ in onPasteImages }
        view.onPasteText = onPasteText
        view.mentionRanges = mentionRanges
        view.onReturn = { [weak coordinator] modifiers in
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
                coordinator?.syncState.recordCommittedLocalText(finalText)
                if text != finalText {
                    text = finalText
                }
                onSubmit(alternate)
            case .newline:
                view.insertText("\n")
            }
        }
    }

    private static func colorsMatch(_ lhs: UIColor?, _ rhs: UIColor, traits: UITraitCollection) -> Bool {
        guard let lhs else { return false }
        let resolvedLHS = lhs.resolvedColor(with: traits)
        let resolvedRHS = rhs.resolvedColor(with: traits)
        if resolvedLHS === resolvedRHS || resolvedLHS.isEqual(resolvedRHS) { return true }
        var lr: CGFloat = 0, lg: CGFloat = 0, lb: CGFloat = 0, la: CGFloat = 0
        var rr: CGFloat = 0, rg: CGFloat = 0, rb: CGFloat = 0, ra: CGFloat = 0
        guard resolvedLHS.getRed(&lr, green: &lg, blue: &lb, alpha: &la),
              resolvedRHS.getRed(&rr, green: &rg, blue: &rb, alpha: &ra) else {
            return false
        }
        return abs(lr - rr) < 0.001 && abs(lg - rg) < 0.001 && abs(lb - rb) < 0.001 && abs(la - ra) < 0.001
    }

    func sizeThatFits(_ proposal: ProposedViewSize, uiView: ComposerKeyTextView, context: Context) -> CGSize? {
        let width = proposal.width ?? uiView.bounds.width
        guard width > 0 else { return nil }
        let fitting = uiView.sizeThatFits(CGSize(width: width, height: .greatestFiniteMagnitude))
        // It never changes with the measured height, or a probe would lay the text out again.
        let shouldScroll = true
        if uiView.isScrollEnabled != shouldScroll {
            uiView.isScrollEnabled = shouldScroll
        }
        return CGSize(width: width, height: Self.height(fitting: fitting.height))
    }

    final class Coordinator: NSObject, UITextViewDelegate {
        var parent: ComposerTextEditor
        var lastAppliedFocusRequestID: UInt64?
        var lastAppliedCursorRequest: Int?
        var lastBlurRequests = 0
        var lastReportedSelectionUTF16: Int?
        var syncState = ComposerIMESyncEngine.ExternalSyncState()
        var lastAppliedTextColor: UIColor?
        var lastAppliedTintColor: UIColor?
        var lastAppliedPlaceholderColor: UIColor?
        var lastAppliedPlaceholder: String?
        var lastAppliedPlaceholderHidden: Bool?
        var lastAppliedAccessibilityLabel: String?
        var lastHighlightedText: String?
        var lastHighlightedIsDark: Bool?
        private var isApplyingHighlights = false
        /// SwiftUI is making or updating the text view, and drops a state change made meanwhile.
        var isUpdatingView = true
        /// How often SwiftUI asked for an update.
        private(set) var updates = 0
        init(_ parent: ComposerTextEditor) { self.parent = parent }

        func noteUpdate() { updates += 1 }

        func refreshInlineTokenHighlightsIfSafe(in textView: UITextView) {
            guard !isApplyingHighlights else { return }
            let currentText = textView.text ?? ""
            let isDark = ComposerInlineTokens.isDarkInterface(
                for: parent.textColor,
                traitCollection: textView.traitCollection
            )
            guard ComposerInlineTokens.shouldApplyLiveHighlight(
                hasMarkedText: textView.markedTextRange != nil,
                currentText: currentText,
                lastHighlightedText: lastHighlightedText,
                currentIsDark: isDark,
                lastHighlightedIsDark: lastHighlightedIsDark
            ) else {
                return
            }
            isApplyingHighlights = true
            defer { isApplyingHighlights = false }
            if ComposerInlineTokens.applyLiveComposerHighlights(
                to: textView,
                baseFont: ComposerTextEditor.font,
                baseTextColor: parent.textColor,
                isDark: isDark,
                mentions: parent.mentionRanges(currentText)
            ) {
                lastHighlightedText = currentText
                lastHighlightedIsDark = isDark
            }
        }

        func textViewDidChange(_ textView: UITextView) {
            let outcome = ComposerIMESyncEngine.handleTextChange(
                viewText: textView.text ?? "",
                hasMarkedText: textView.markedTextRange != nil
            )
            syncState.recordLocalChange(outcome.syncedText)
            if parent.text != outcome.syncedText {
                parent.text = outcome.syncedText
            }
            if lastAppliedPlaceholderHidden != outcome.hidePlaceholder {
                (textView as? ComposerKeyTextView)?.placeholderLabel.isHidden = outcome.hidePlaceholder
                lastAppliedPlaceholderHidden = outcome.hidePlaceholder
            }
            refreshInlineTokenHighlightsIfSafe(in: textView)
        }

        func textViewDidChangeSelection(_ textView: UITextView) {
            guard textView.markedTextRange == nil else { return }
            refreshInlineTokenHighlightsIfSafe(in: textView)
            // The caret moved with a text or a caret set from outside. Nobody heard of it, so the next move counts wherever it
            // goes, or the '/' and '@' menus would miss a tap right there.
            guard !isUpdatingView else {
                lastReportedSelectionUTF16 = nil
                return
            }
            let range = textView.selectedRange
            let offset = range.location + range.length
            guard offset != lastReportedSelectionUTF16 else { return }
            lastReportedSelectionUTF16 = offset
            parent.onSelectionChange(offset)
        }

        func textViewDidEndEditing(_ textView: UITextView) {
            let finalText = textView.text ?? ""
            syncState.recordCommittedLocalText(finalText)
            if parent.text != finalText {
                parent.text = finalText
            }
            let hidePlaceholder = ComposerIMESyncEngine.shouldHidePlaceholder(
                viewText: finalText,
                bindingText: finalText,
                hasMarkedText: textView.markedTextRange != nil
            )
            if lastAppliedPlaceholderHidden != hidePlaceholder {
                (textView as? ComposerKeyTextView)?.placeholderLabel.isHidden = hidePlaceholder
                lastAppliedPlaceholderHidden = hidePlaceholder
            }
            refreshInlineTokenHighlightsIfSafe(in: textView)
        }
    }
}
#endif
