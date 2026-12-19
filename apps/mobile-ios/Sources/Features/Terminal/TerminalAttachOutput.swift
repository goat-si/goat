import Foundation

/// The visible terminal output Attach output captured, with the line range the person picked
/// (RN TerminalContextSheet.tsx:30-37): every line starts selected; a tap sets the first line, the next tap the last.
public struct TerminalContextSelection: Equatable, Sendable {
    public let lines: [String]
    /// Zero-based, inclusive.
    public private(set) var range: ClosedRange<Int>
    public private(set) var anchor: Int?

    /// RN drops the trailing newlines and splits on each newline (TerminalContextSheet.tsx:31).
    public init(capturedText: String) {
        var text = capturedText
        while text.hasSuffix("\n") { text.removeLast() }
        lines = text.components(separatedBy: "\n")
        range = 0...max(0, lines.count - 1)
        anchor = nil
    }

    public mutating func tap(line index: Int) {
        guard lines.indices.contains(index) else { return }
        if let anchor {
            range = min(anchor, index)...max(anchor, index)
            self.anchor = nil
        } else {
            anchor = index
            range = index...index
        }
    }

    public func isSelected(_ index: Int) -> Bool { range.contains(index) }

    public var selectedText: String { lines[range].joined(separator: "\n") }

    /// One-based, as the attachment names it.
    public var lineRange: ClosedRange<Int> { (range.lowerBound + 1)...(range.upperBound + 1) }

    /// RN COMPOSER_CONTEXT_TERMINAL_TEXT_MAX_CHARS (TerminalContextSheet.tsx:34).
    public var isTooLarge: Bool { selectedText.count > ComposerTerminalOutputPayload.maxCharacters }

    public var canAttach: Bool {
        !selectedText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && !isTooLarge
    }
}

/// Terminal's Attach output (RN TerminalOverlayControls.tsx:245-251, TerminalContextSheet.tsx:36-66): the selected
/// visible lines become a `.txt` attachment on the thread's draft.
@MainActor
enum TerminalAttachOutput {
    @discardableResult
    static func attach(
        sessionID: String,
        label: String,
        selection: TerminalContextSelection,
        thread: GoatThreadRef,
        store: ComposerDraftStore = .live
    ) throws -> ComposerAttachmentItem? {
        let payload = ComposerTerminalOutputPayload(
            terminalID: sessionID,
            terminalLabel: label,
            text: selection.selectedText,
            lineRange: selection.lineRange
        )
        return try store.attachTerminalOutput(
            payload,
            environmentID: thread.environmentId.isEmpty ? nil : thread.environmentId,
            threadID: thread.threadId
        )
    }
}
