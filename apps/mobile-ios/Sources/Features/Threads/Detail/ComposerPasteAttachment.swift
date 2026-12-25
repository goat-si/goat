import Foundation

/// What a paste into the composer becomes.
enum ComposerPastePlan: Equatable { case inline, attach(String), tooLarge }

/// What the text view does after asking: insert the text itself, or nothing because a file took it or it was refused.
/// `replace` inserts other text instead, such as the paste without its keys.
enum ComposerPasteHandling: Equatable { case insert, attached, refused, replace(String) }

/// RN `classifyComposerPaste` and `nextPastedTextFileName` (`packages/goat2-client/src/composerPaste.ts`).
enum ComposerPasteAttachment {
    static let collapseMinBytes = 5 * 1024
    static let collapseMinLines = 25
    static let maxInputCharacters = 120_000

    static func plan(text: String, draft: String, selectionLength: Int, canAttach: (Int) -> Bool) -> ComposerPastePlan {
        let clean = sanitize(text)
        guard !clean.isEmpty else { return .inline }
        let bytes = clean.utf8.count
        // Past the send limit even a link or a short paste has to become a file.
        if draft.utf16.count - max(0, selectionLength) + clean.utf16.count > maxInputCharacters {
            return canAttach(bytes) ? .attach(clean) : .tooLarge
        }
        let isLong = clean.utf16.count >= collapseMinBytes || bytes >= collapseMinBytes
            || lineCount(clean) >= collapseMinLines
        guard isLong, !isSingleURL(clean), canAttach(bytes) else { return .inline }
        return .attach(clean)
    }

    /// `pasted-text.txt`, then `pasted-text-2.txt`, …
    static func nextFileName(_ existing: [String]) -> String {
        let names = Set(existing.map { $0.lowercased() })
        guard names.contains("pasted-text.txt") else { return "pasted-text.txt" }
        var sequence = 2
        while names.contains("pasted-text-\(sequence).txt") { sequence += 1 }
        return "pasted-text-\(sequence).txt"
    }

    /// LF line endings, without a byte-order mark, bidi overrides or invisible tag characters.
    static func sanitize(_ raw: String) -> String {
        var scalars = String.UnicodeScalarView()
        var afterReturn = false
        for (index, scalar) in raw.unicodeScalars.enumerated() {
            let value = scalar.value
            defer { afterReturn = value == 0x0D }
            if index == 0, value == 0xFEFF { continue }
            if (0x202A...0x202E).contains(value) || (0x2066...0x2069).contains(value)
                || (0xE0000...0xE007F).contains(value) { continue }
            if value == 0x0A, afterReturn { continue }
            scalars.append(value == 0x0D || value == 0x2028 || value == 0x2029 ? "\n" : scalar)
        }
        return String(scalars)
    }

    private static func lineCount(_ text: String) -> Int {
        var bytes = text.utf8[...]
        if bytes.count > 1, bytes.last == 0x0A { bytes = bytes.dropLast() }
        return bytes.reduce(1) { $1 == 0x0A ? $0 + 1 : $0 }
    }

    private static func isSingleURL(_ text: String) -> Bool {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.range(of: "^(?:https?|goat-thread|codex)://\\S+$", options: [.regularExpression, .caseInsensitive]) != nil
    }
}

extension ThreadDetailViewModel {
    /// RN `onPasteText` (`ThreadComposer.tsx`): a long paste is staged as a text file and the draft stays as it is.
    func handlePastedText(_ text: String, selectionLength: Int) -> ComposerPasteHandling {
        var text = text, hidesKey = false
        if let handled = handlePastedSecret(text) {
            guard case .replace(let clean) = handled else { return handled }
            (text, hidesKey) = (clean, true)
        }
        // Review comments alone become chips. The editor would go on showing their tags, because its own text did not change.
        let pasted = ComposerReviewComments.split(text)
        if selectionLength == 0, !pasted.comments.isEmpty, pasted.text.allSatisfy(\.isWhitespace) {
            draftText = ComposerReviewComments.join(draftText, pasted.comments.filter { !draftText.contains($0) })
            return .attached
        }
        let capabilities = attachmentCapabilities
        let plan = ComposerPasteAttachment.plan(text: text, draft: draftText, selectionLength: selectionLength) { bytes in
            capabilities.fileAttachments && capabilities.attachmentUploads
                && editingQueuedEntry == nil
                && stagedAttachments.count < Self.maxAttachmentsPerMessage
                && Int64(bytes) <= min(capabilities.maxUploadBytes.map(Int64.init) ?? Self.maxFileAttachmentBytes, Self.maxFileAttachmentBytes)
        }
        let isKorean = GoatL10n.isKoreanLocale(GoatL10n.activeLocale)
        switch plan {
        case .inline:
            return hidesKey ? .replace(text) : .insert
        case .tooLarge:
            sendErrorMessage = isKorean
                ? "붙여넣은 글이 이 메시지에 넣기에 너무 큽니다. 글이나 첨부 파일을 줄인 뒤 다시 붙여넣으세요."
                : "Pasted text is too large for this message. Remove some text or an attachment, then paste again."
            return .refused
        case .attach(let clean):
            do {
                try attachPastedText(clean)
                return .attached
            } catch {
                sendErrorMessage = (isKorean ? "붙여넣은 글을 첨부할 수 없습니다: " : "Could not attach pasted text: ")
                    + error.localizedDescription
                return .refused
            }
        }
    }

    /// Stored with the thread's draft, as Terminal's attached output is.
    private func attachPastedText(_ text: String) throws {
        let id = "pasted-text-\(UUID().uuidString.lowercased())"
        let fileName = ComposerPasteAttachment.nextFileName(stagedAttachments.map(\.fileName))
        let data = Data(text.utf8)
        if let draftStore {
            let item = try draftStore.appendDurableTextAttachment(
                id: id, fileName: fileName, mimeType: ComposerTerminalOutputPayload.mimeType,
                data: data, for: draftKey, now: Date()
            )
            isRestoringDraft = true
            defer { isRestoringDraft = false }
            stagedAttachments.append(item)
            return
        }
        let directory = Self.defaultAppStagingRootURL()
        let target = directory.appendingPathComponent("\(UUID().uuidString.prefix(8))-\(fileName)")
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        try data.write(to: target, options: .atomic)
        ownedStagedFileURLsByID[id] = target
        addStagedAttachment(ComposerAttachmentItem(
            id: id, fileName: fileName, mimeType: ComposerTerminalOutputPayload.mimeType,
            sizeLabel: StorageCacheBreakdown.formatBytes(Int64(data.count)), localURI: target.absoluteString
        ))
    }
}
