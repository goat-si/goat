import Foundation

/// Terminal output captured from a thread's terminal for staging into the thread composer
/// (RN `features/terminal/TerminalContextSheet.tsx`, `packages/contracts/src/composerContext.ts:48`).
public struct ComposerTerminalOutputPayload: Sendable, Equatable {
    /// RN `COMPOSER_CONTEXT_TERMINAL_TEXT_MAX_CHARS = 64_000`.
    public static let maxCharacters = 64_000
    /// RN `createPastedTextComposerAttachment` (`lib/composerImages.ts:78`).
    public static let mimeType = "text/plain;charset=utf-8"

    public let terminalID: String
    public let terminalLabel: String
    public let text: String
    /// Optional 1-based visible line range captured from the terminal buffer.
    public let lineRange: ClosedRange<Int>?

    public init(
        terminalID: String = "default",
        terminalLabel: String = "Terminal",
        text: String,
        lineRange: ClosedRange<Int>? = nil
    ) {
        self.terminalID = terminalID
        self.terminalLabel = terminalLabel
        self.text = text
        self.lineRange = lineRange
    }

    /// RN `TerminalContextSheet.tsx:42-48` display wording.
    public var displayLabel: String {
        let trimmed = terminalLabel.trimmingCharacters(in: .whitespacesAndNewlines)
        let label = trimmed.isEmpty ? GoatL10n.sourceText("Terminal") : trimmed
        if let lineRange {
            return GoatL10n.sourceText("\(label) · visible lines \(lineRange.lowerBound)–\(lineRange.upperBound)")
        }
        return GoatL10n.sourceText("\(label) (visible output)")
    }

    /// Deterministic plain-text filename derived from the terminal label and optional line range
    /// (RN `composerContextLegacySend.ts:50-54`, `composerImages.ts:55-82`).
    public var fileName: String {
        let slug = Self.slug(from: terminalLabel)
        if let lineRange {
            if lineRange.lowerBound == lineRange.upperBound {
                return "\(slug)-line-\(lineRange.lowerBound).txt"
            }
            return "\(slug)-lines-\(lineRange.lowerBound)-\(lineRange.upperBound).txt"
        }
        return "\(slug)-output.txt"
    }

    func validate() throws {
        guard !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            throw ComposerTerminalOutputError.emptyOutput
        }
        guard text.count <= Self.maxCharacters else {
            throw ComposerTerminalOutputError.exceedsCharacterLimit(max: Self.maxCharacters)
        }
    }

    private static func slug(from label: String) -> String {
        let lowered = label.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        var result = ""
        var previousWasDash = false
        for scalar in lowered.unicodeScalars {
            if (scalar.value >= 97 && scalar.value <= 122) || (scalar.value >= 48 && scalar.value <= 57) {
                result.unicodeScalars.append(scalar)
                previousWasDash = false
            } else if !previousWasDash, !result.isEmpty {
                result.append("-")
                previousWasDash = true
            }
        }
        while result.hasSuffix("-") {
            result.removeLast()
        }
        return result.isEmpty ? "terminal" : result
    }
}

/// Validation or I/O failure when staging terminal output as a composer attachment.
public enum ComposerTerminalOutputError: LocalizedError, Sendable, Equatable {
    case emptyOutput
    case exceedsCharacterLimit(max: Int)
    case attachmentLimitReached(max: Int)
    case writeFailed(String)

    public var errorDescription: String? {
        switch self {
        case .emptyOutput:
            return GoatL10n.sourceText("Terminal output is empty.")
        case .exceedsCharacterLimit:
            return GoatL10n.sourceText("Select fewer lines to fit the context limit.")
        case .attachmentLimitReached(let max):
            return GoatL10n.sourceText("You can attach up to \(max) attachments per message.")
        case .writeFailed(let detail):
            return GoatL10n.sourceText("Could not stage terminal output: \(detail)")
        }
    }
}

extension ComposerDraftStore {
    /// Stages terminal output as a durable UTF-8 `.txt` attachment on the thread's draft so Terminal's
    /// "Attach output" works whether or not `ThreadDetailViewModel` is currently mounted.
    @discardableResult
    public func attachTerminalOutput(
        _ payload: ComposerTerminalOutputPayload,
        environmentID: String?,
        threadID: String,
        now: Date = Date()
    ) throws -> ComposerAttachmentItem {
        try payload.validate()
        let key = Self.key(environmentID: environmentID, threadID: threadID)
        let id = "terminal-output-\(UUID().uuidString.lowercased())"
        let data = Data(payload.text.utf8)
        return try appendDurableTextAttachment(
            id: id,
            fileName: payload.fileName,
            mimeType: ComposerTerminalOutputPayload.mimeType,
            data: data,
            for: key,
            now: now
        )
    }
}

extension ThreadDetailViewModel {
    /// Stages terminal output directly onto this thread's composer (persisting through `draftStore` when available,
    /// or staging into the app staging folder for memory-only view models).
    @discardableResult
    public func attachTerminalOutput(
        _ payload: ComposerTerminalOutputPayload,
        stagingDirectory: URL? = nil
    ) throws -> ComposerAttachmentItem {
        if let draftStore {
            let item = try draftStore.attachTerminalOutput(
                payload,
                environmentID: machineID,
                threadID: threadID
            )
            if !stagedAttachments.contains(where: { $0.id == item.id }) {
                isRestoringDraft = true
                defer { isRestoringDraft = false }
                stagedAttachments.append(item)
            }
            return item
        }

        try payload.validate()
        guard stagedAttachments.count < ComposerAttachmentMenuModel.maxAttachments else {
            throw ComposerTerminalOutputError.attachmentLimitReached(max: ComposerAttachmentMenuModel.maxAttachments)
        }
        let targetDir = stagingDirectory ?? Self.defaultAppStagingRootURL()
        let id = "terminal-output-\(UUID().uuidString.lowercased())"
        let fileName = payload.fileName
        let target = targetDir.appendingPathComponent("\(UUID().uuidString.prefix(8))-\(fileName)")
        let data = Data(payload.text.utf8)
        do {
            try FileManager.default.createDirectory(at: targetDir, withIntermediateDirectories: true)
            try data.write(to: target, options: .atomic)
        } catch {
            throw ComposerTerminalOutputError.writeFailed(error.localizedDescription)
        }
        let item = ComposerAttachmentItem(
            id: id,
            fileName: fileName,
            mimeType: ComposerTerminalOutputPayload.mimeType,
            sizeLabel: StorageCacheBreakdown.formatBytes(Int64(data.count)),
            localURI: target.absoluteString
        )
        ownedStagedFileURLsByID[id] = target
        addStagedAttachment(item)
        return item
    }
}
