import SwiftUI
#if canImport(UIKit)
import UIKit
import UniformTypeIdentifiers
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
    var onPasteImages: ([ComposerPastedImagePayload]) -> Void = { _ in }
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
            isDark: isDark
        ) {
            context.coordinator.lastHighlightedText = text
            context.coordinator.lastHighlightedIsDark = isDark
        }
        return view
    }

    func updateUIView(_ view: ComposerKeyTextView, context: Context) {
        let coordinator = context.coordinator
        coordinator.parent = self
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
        case .unmarkAndSetText(let nextText):
            view.unmarkText()
            view.text = nextText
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
        let isDark = ComposerInlineTokens.isDarkInterface(for: textColor, traitCollection: view.traitCollection)
        let currentViewText = view.text ?? ""
        if ComposerInlineTokens.shouldApplyLiveHighlight(
            hasMarkedText: view.markedTextRange != nil,
            currentText: currentViewText,
            lastHighlightedText: coordinator.lastHighlightedText,
            currentIsDark: isDark,
            lastHighlightedIsDark: coordinator.lastHighlightedIsDark
        ), ComposerInlineTokens.applyLiveComposerHighlights(
            to: view,
            baseFont: Self.font,
            baseTextColor: textColor,
            isDark: isDark
        ) {
            coordinator.lastHighlightedText = currentViewText
            coordinator.lastHighlightedIsDark = isDark
        }
        view.onPasteImages = onPasteImages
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
        let lineHeight = Self.font.lineHeight
        let maxHeight = lineHeight * Self.maxLines + Self.verticalInset * 2
        let shouldScroll = fitting.height > maxHeight
        if uiView.isScrollEnabled != shouldScroll {
            uiView.isScrollEnabled = shouldScroll
        }
        return CGSize(width: width, height: min(max(fitting.height, lineHeight + Self.verticalInset * 2), maxHeight))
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
        init(_ parent: ComposerTextEditor) { self.parent = parent }

        private func refreshInlineTokenHighlightsIfSafe(in textView: UITextView) {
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
            if ComposerInlineTokens.applyLiveComposerHighlights(
                to: textView,
                baseFont: ComposerTextEditor.font,
                baseTextColor: parent.textColor,
                isDark: isDark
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

/// `UITextView` exposing Return / Shift-Return / Command-Return / Command-Shift-Return as priority key commands
/// and supporting clipboard image paste (`W5-P1-2`).
final class ComposerKeyTextView: UITextView {
    let placeholderLabel = UILabel()
    var onReturn: ((ComposerReturnKeyModifiers) -> Void)?
    var onPasteImages: (([ComposerPastedImagePayload]) -> Void)?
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

    override func canPerformAction(_ action: Selector, withSender sender: Any?) -> Bool {
        if action == #selector(UIResponderStandardEditActions.paste(_:)),
           acceptsInput,
           Self.pasteboardHasImageContent(UIPasteboard.general) {
            return true
        }
        return super.canPerformAction(action, withSender: sender)
    }

    private enum ClipboardImageInput: Sendable {
        case typedData(data: Data, mimeType: String, fileExtension: String)
        case heicData(Data)
        case uiImage(UIImage)
    }

    override func paste(_ sender: Any?) {
        guard acceptsInput else { return }
        let pasteboard = UIPasteboard.general
        let hasPlainText = Self.pasteboardHasPlainText(pasteboard)
        let hasImages = Self.pasteboardHasImageContent(pasteboard)
        if ComposerClipboardPastePolicy.shouldInterceptImagePaste(hasImages: hasImages, hasPlainText: hasPlainText) {
            let rawInputs = Self.snapshotClipboardImages(from: pasteboard)
            guard !rawInputs.isEmpty else {
                super.paste(sender)
                return
            }
            Task { @MainActor [weak self] in
                let payloads = await Task.detached(priority: .userInitiated) {
                    Self.encodeClipboardImagesOffMain(rawInputs)
                }.value
                guard !payloads.isEmpty else { return }
                self?.onPasteImages?(payloads)
            }
            return
        }
        super.paste(sender)
    }

    private static func pasteboardHasPlainText(_ pasteboard: UIPasteboard) -> Bool {
        if let text = pasteboard.string, !text.isEmpty { return true }
        if let strings = pasteboard.strings, strings.contains(where: { !$0.isEmpty }) { return true }
        return false
    }

    private static func pasteboardHasImageContent(_ pasteboard: UIPasteboard) -> Bool {
        if pasteboard.hasImages { return true }
        return pasteboard.contains(pasteboardTypes: [
            UTType.png.identifier,
            UTType.jpeg.identifier,
            UTType.gif.identifier,
            UTType.webP.identifier,
            UTType.heic.identifier,
            UTType.image.identifier,
        ])
    }

    private static func snapshotClipboardImages(from pasteboard: UIPasteboard) -> [ClipboardImageInput] {
        var inputs: [ClipboardImageInput] = []
        let typedCandidates: [(typeID: String, mime: String, ext: String)] = [
            (UTType.png.identifier, "image/png", "png"),
            (UTType.jpeg.identifier, "image/jpeg", "jpg"),
            (UTType.gif.identifier, "image/gif", "gif"),
            (UTType.webP.identifier, "image/webp", "webp"),
        ]
        for itemDict in pasteboard.items.prefix(ComposerClipboardPastePolicy.maxImagesPerPaste) {
            var matched: ClipboardImageInput?
            for candidate in typedCandidates {
                if let rawData = itemDict[candidate.typeID] as? Data, !rawData.isEmpty {
                    matched = .typedData(data: rawData, mimeType: candidate.mime, fileExtension: candidate.ext)
                    break
                }
            }
            if matched == nil, let heicData = itemDict[UTType.heic.identifier] as? Data, !heicData.isEmpty {
                matched = .heicData(heicData)
            }
            if matched == nil {
                for value in itemDict.values {
                    if let image = value as? UIImage {
                        matched = .uiImage(image)
                        break
                    }
                }
            }
            if let matched { inputs.append(matched) }
        }
        if inputs.isEmpty, let images = pasteboard.images {
            for image in images.prefix(ComposerClipboardPastePolicy.maxImagesPerPaste) {
                inputs.append(.uiImage(image))
            }
        }
        return inputs
    }

    private nonisolated static func encodeUIImagePayload(_ image: UIImage, preferJPEG: Bool = false) -> ComposerPastedImagePayload {
        if !preferJPEG, let png = image.pngData(), !png.isEmpty, png.count <= ComposerClipboardPastePolicy.maxImageBytes {
            return ComposerPastedImagePayload(data: png, mimeType: "image/png", fileExtension: "png")
        }
        if let jpeg = image.jpegData(compressionQuality: 0.85), !jpeg.isEmpty {
            if jpeg.count <= ComposerClipboardPastePolicy.maxImageBytes {
                return ComposerPastedImagePayload(data: jpeg, mimeType: "image/jpeg", fileExtension: "jpg")
            }
            return ComposerPastedImagePayload(data: Data(), mimeType: "image/jpeg", fileExtension: "jpg", wasOversized: true)
        }
        return ComposerPastedImagePayload(data: Data(), mimeType: "image/png", fileExtension: "png", wasOversized: true)
    }

    private nonisolated static func encodeClipboardImagesOffMain(_ inputs: [ClipboardImageInput]) -> [ComposerPastedImagePayload] {
        inputs.map { input in
            switch input {
            case .typedData(let rawData, let mime, let ext):
                if rawData.count <= ComposerClipboardPastePolicy.maxImageBytes {
                    return ComposerPastedImagePayload(data: rawData, mimeType: mime, fileExtension: ext)
                }
                if let img = UIImage(data: rawData) {
                    return encodeUIImagePayload(img, preferJPEG: true)
                }
                return ComposerPastedImagePayload(data: Data(), mimeType: mime, fileExtension: ext, wasOversized: true)
            case .heicData(let heicData):
                if let img = UIImage(data: heicData) {
                    return encodeUIImagePayload(img, preferJPEG: true)
                }
                if heicData.count <= ComposerClipboardPastePolicy.maxImageBytes {
                    return ComposerPastedImagePayload(data: heicData, mimeType: "image/heic", fileExtension: "heic")
                }
                return ComposerPastedImagePayload(data: Data(), mimeType: "image/heic", fileExtension: "heic", wasOversized: true)
            case .uiImage(let image):
                return encodeUIImagePayload(image)
            }
        }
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

