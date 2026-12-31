#if os(iOS)
import SwiftUI
import UIKit
import UniformTypeIdentifiers

/// `UITextView` exposing Return / Shift-Return / Command-Return / Command-Shift-Return as priority key commands
/// and supporting clipboard image paste (`W5-P1-2`).
final class ComposerKeyTextView: UITextView {
    let placeholderLabel = UILabel()
    var onReturn: ((ComposerReturnKeyModifiers) -> Void)?
    var beginImagePaste: (@MainActor (Int) -> ComposerImagePasteHandler?)?
    /// Asked with pasted text and the selected UTF-16 length before the text view inserts it.
    var onPasteText: ((_ text: String, _ selectionLength: Int) -> ComposerPasteHandling)?
    /// Where the picked references stand in a text.
    var mentionRanges: (String) -> [NSRange] = { _ in [] }
    /// False while the composer slot is hidden: no focus (hardware Tab included), no typing, no Return key commands.
    var acceptsInput = true {
        didSet {
            guard acceptsInput != oldValue else { return }
            isEditable = acceptsInput
            if !acceptsInput, isFirstResponder { resignFirstResponder() }
        }
    }

    /// The whole text fits into the tallest composer. The caret then never scrolls it: a new line would move the text up for a
    /// frame, until the composer has grown.
    private var fitsComposer: Bool { contentSize.height <= ComposerTextEditor.maxHeight + 0.5 }

    override var contentOffset: CGPoint {
        get { super.contentOffset }
        set { super.contentOffset = fitsComposer ? .zero : newValue }
    }

    override func setContentOffset(_ contentOffset: CGPoint, animated: Bool) {
        super.setContentOffset(fitsComposer ? .zero : contentOffset, animated: animated && !fitsComposer)
    }

    override func deleteBackward() {
        if markedTextRange == nil, let whole = ComposerMentionText.deletion(selection: selectedRange, mentions: mentionRanges(text ?? "")) {
            selectedRange = whole
        }
        super.deleteBackward()
    }

    override var canBecomeFirstResponder: Bool {
        acceptsInput && super.canBecomeFirstResponder
    }

    override func canPerformAction(_ action: Selector, withSender sender: Any?) -> Bool {
        if action == #selector((any UIResponderStandardEditActions).paste(_:)),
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
            guard let deliver = beginImagePaste?(rawInputs.count) else { return }
            Task { @MainActor in
                let payloads = await Task.detached(priority: .userInitiated) {
                    Self.encodeClipboardImagesOffMain(rawInputs)
                }.value
                deliver(payloads)
            }
            return
        }
        if let onPasteText, let text = pasteboard.string, !text.isEmpty {
            // Commit a composing Hangul syllable first, so replacing the selection cannot split it.
            if markedTextRange != nil {
                unmarkText()
                delegate?.textViewDidChange?(self)
            }
            switch onPasteText(text, selectedRange.length) {
            case .insert:
                break
            case .refused:
                return
            case .replace(let clean):
                insertText(clean)
                return
            case .attached:
                if let selected = selectedTextRange, !selected.isEmpty {
                    replace(selected, withText: "")
                    delegate?.textViewDidChange?(self)
                }
                return
            }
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
