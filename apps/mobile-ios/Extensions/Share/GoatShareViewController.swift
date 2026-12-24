// GOAT 2 Native Share Extension principal controller.
// Target: `GOAT2NativeShareExtension` (resolves App Group and URL scheme dynamically from Bundle/Info.plist
// so Preview, Dev, and Cutover builds route to their own App Group container and custom URL scheme).
// Stages shared text, URLs, images, and files into the App Group container and hands off
// to `<urlScheme>://share-handoff?id=<uuid>` with strict size, scheme, symlink, and UTF-8 filename bounds.

#if canImport(UIKit) && os(iOS)
import Foundation
import SwiftUI
import UIKit
import UniformTypeIdentifiers

private struct ShareExtensionIdentity: Sendable, Equatable {
    let bundleIdentifier: String
    let appGroupID: String
    let urlScheme: String

    static func resolve(
        infoDictionary: [String: Any]? = Bundle.main.infoDictionary,
        bundleIdentifier: String? = Bundle.main.bundleIdentifier
    ) -> ShareExtensionIdentity {
        let resolvedExtBundleID = cleanString(bundleIdentifier)
            ?? cleanString(infoDictionary?["CFBundleIdentifier"])
            ?? "si.goat.goat2.native.share"
        let hostBundleID = deriveHostBundleIdentifier(from: resolvedExtBundleID)
        let appGroupID: String = {
            if let configured = cleanString(infoDictionary?["GOATAppGroupIdentifier"]),
               hostBundleID.lowercased() == "si.goat.goat2.native" || configured != "group.si.goat.goat2.native"
            {
                return configured
            }
            return "group.\(hostBundleID)"
        }()
        let urlScheme: String = {
            if let configured = (cleanString(infoDictionary?["GOATURLScheme"])
                ?? cleanString(infoDictionary?["GOATAppURLScheme"]))?.lowercased(),
               hostBundleID.lowercased() == "si.goat.goat2.native" || configured != "goat2-native"
            {
                return configured
            }
            return defaultURLScheme(forHostBundleID: hostBundleID).lowercased()
        }()
        return ShareExtensionIdentity(
            bundleIdentifier: resolvedExtBundleID,
            appGroupID: appGroupID,
            urlScheme: urlScheme
        )
    }

    private static func deriveHostBundleIdentifier(from extensionBundleID: String) -> String {
        let lowered = extensionBundleID.lowercased()
        for suffix in [".share", ".sharing", ".shareextension"] where lowered.hasSuffix(suffix) {
            let trimmed = String(extensionBundleID.dropLast(suffix.count))
            if !trimmed.isEmpty { return trimmed }
        }
        if let dot = extensionBundleID.lastIndex(of: ".") {
            let parent = String(extensionBundleID[..<dot])
            if !parent.isEmpty { return parent }
        }
        return extensionBundleID
    }

    private static func defaultURLScheme(forHostBundleID hostBundleID: String) -> String {
        switch hostBundleID.lowercased() {
        case "si.goat.goat2.mobile": return "goat2"
        case "si.goat.goat2.mobile.dev": return "goat2-dev"
        case "si.goat.goat2.native.dev": return "goat2-native-dev"
        default: return "goat2-native"
        }
    }

    private static func cleanString(_ raw: Any?) -> String? {
        guard let str = raw as? String else { return nil }
        let trimmed = str.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, !trimmed.contains("$(") else { return nil }
        return trimmed
    }
}

private enum ShareExtensionConstants {
    static let inboxDirectoryName = "ShareHandoffInbox"
    static let maxAttachments = 10
    static let maxAttachmentBytes: Int64 = 25 * 1024 * 1024
    static let maxTextUTF8Bytes = 32 * 1024
    static let maxRelativeFileNameUTF8Bytes = 128
}

private struct ShareEnvelopeAttachment: Codable, Sendable {
    var relativeFileName: String
    var mimeType: String
    var byteCount: Int64
}

private struct ShareEnvelope: Codable, Sendable {
    var version: Int
    var id: String
    var createdAtMs: Int64
    var text: String?
    var urlString: String?
    var attachments: [ShareEnvelopeAttachment]
    var omitted: ShareOmittedFiles?
}

/// Files this share leaves out. The app reads it as `ShareExtensionOmittedFiles` and says it in the draft too.
private struct ShareOmittedFiles: Codable, Sendable {
    var overCount = 0
    var overSize = 0
    var unreadable = 0

    var isEmpty: Bool { overCount + overSize + unreadable == 0 }

    func message(isKorean: Bool) -> String {
        let limit = ShareExtensionConstants.maxAttachments
        let megabytes = ShareExtensionConstants.maxAttachmentBytes / (1024 * 1024)
        func files(_ count: Int) -> String { count == 1 ? "1 file" : "\(count) files" }
        var lines: [String] = []
        if overCount > 0 {
            lines.append(isKorean
                ? "한 번에 \(limit)개까지만 공유할 수 있습니다. 파일 \(overCount)개가 빠집니다."
                : "You can share up to \(limit) at a time. \(files(overCount)) will be left out.")
        }
        if overSize > 0 {
            lines.append(isKorean
                ? "\(megabytes) MB를 넘는 파일 \(overSize)개가 빠집니다."
                : "\(files(overSize)) larger than \(megabytes) MB will be left out.")
        }
        if unreadable > 0 {
            lines.append(isKorean ? "읽을 수 없는 파일 \(unreadable)개가 빠집니다." : "\(files(unreadable)) could not be read.")
        }
        return lines.joined(separator: "\n")
    }
}

private enum ShareStagingResult: Sendable {
    case staged(ShareEnvelopeAttachment)
    case tooLarge
    case unreadable
}

private enum ShareExtensionHelpers {
    static func buildSafeRelativeFileName(
        handoffID: String,
        index: Int,
        rawName: String,
        fallback: String
    ) -> String {
        let prefix = "\(handoffID)-\(index)-"
        let budget = max(1, ShareExtensionConstants.maxRelativeFileNameUTF8Bytes - prefix.utf8.count)
        let base = URL(fileURLWithPath: rawName).lastPathComponent
        let filtered = base.unicodeScalars.filter { scalar in
            scalar.value >= 0x20 && scalar.value != 0x7F && scalar != "/" && scalar != "\\"
        }
        var cleaned = String(String.UnicodeScalarView(filtered)).trimmingCharacters(in: .whitespacesAndNewlines)
        while cleaned.hasPrefix(".") { cleaned.removeFirst() }
        cleaned = cleaned.replacingOccurrences(of: "..", with: "_")
        if cleaned.isEmpty {
            cleaned = fallback
        }
        let bounded = clampFileNamePreservingExtension(cleaned, maxUTF8Bytes: budget)
        return prefix + bounded
    }

    static func clampFileNamePreservingExtension(_ name: String, maxUTF8Bytes: Int) -> String {
        guard name.utf8.count > maxUTF8Bytes else { return name }
        if let dot = name.lastIndex(of: "."), dot != name.startIndex {
            let ext = String(name[dot...])
            if ext.utf8.count < maxUTF8Bytes {
                let stemBudget = maxUTF8Bytes - ext.utf8.count
                let stem = clampUTF8(String(name[..<dot]), maxBytes: stemBudget)
                if !stem.isEmpty {
                    return stem + ext
                }
            }
        }
        let truncated = clampUTF8(name, maxBytes: maxUTF8Bytes)
        return truncated.isEmpty ? "file" : truncated
    }

    static func clampUTF8(_ value: String, maxBytes: Int) -> String {
        guard value.utf8.count > maxBytes else { return value }
        var used = 0
        var kept = ""
        for scalar in value.unicodeScalars {
            let bytes = String(scalar).utf8.count
            if used + bytes > maxBytes { break }
            kept.unicodeScalars.append(scalar)
            used += bytes
        }
        return kept
    }

    static func sniffImageFormat(from data: Data) -> (ext: String, mime: String)? {
        guard data.count >= 4 else { return nil }
        let bytes = Array(data.prefix(12))
        if bytes.count >= 8,
           bytes[0] == 0x89, bytes[1] == 0x50, bytes[2] == 0x4E, bytes[3] == 0x47,
           bytes[4] == 0x0D, bytes[5] == 0x0A, bytes[6] == 0x1A, bytes[7] == 0x0A
        {
            return ("png", "image/png")
        }
        if bytes[0] == 0xFF, bytes[1] == 0xD8, bytes[2] == 0xFF {
            return ("jpg", "image/jpeg")
        }
        if bytes.count >= 6,
           bytes[0] == 0x47, bytes[1] == 0x49, bytes[2] == 0x46, bytes[3] == 0x38,
           (bytes[4] == 0x37 || bytes[4] == 0x39), bytes[5] == 0x61
        {
            return ("gif", "image/gif")
        }
        if bytes.count >= 12,
           bytes[0] == 0x52, bytes[1] == 0x49, bytes[2] == 0x46, bytes[3] == 0x46,
           bytes[8] == 0x57, bytes[9] == 0x45, bytes[10] == 0x42, bytes[11] == 0x50
        {
            return ("webp", "image/webp")
        }
        if bytes.count >= 12,
           bytes[4] == 0x66, bytes[5] == 0x74, bytes[6] == 0x79, bytes[7] == 0x70
        {
            let brand = String(bytes: bytes[8..<12], encoding: .ascii)?.lowercased() ?? ""
            if brand.hasPrefix("hei") || brand.hasPrefix("hev") || brand == "mif1" || brand == "msf1" {
                return ("heic", "image/heic")
            }
            if brand == "avif" || brand == "avis" {
                return ("avif", "image/avif")
            }
        }
        return nil
    }
}

@MainActor
@objc(GoatShareViewController)
final class GoatShareViewController: UIViewController {
    private var hostingController: UIHostingController<GoatShareSheetView>?

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .systemBackground

        let rootView = GoatShareSheetView(
            onCancel: { [weak self] in
                self?.cancelShare()
            },
            onSend: { [weak self] noteText in
                guard let self else { return }
                Task { @MainActor in
                    await self.stageAndHandoff(noteText: noteText)
                }
            }
        )
        let host = UIHostingController(rootView: rootView)
        addChild(host)
        host.view.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(host.view)
        NSLayoutConstraint.activate([
            host.view.topAnchor.constraint(equalTo: view.topAnchor),
            host.view.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            host.view.trailingAnchor.constraint(equalTo: view.trailingAnchor),
            host.view.bottomAnchor.constraint(equalTo: view.bottomAnchor),
        ])
        host.didMove(toParent: self)
        hostingController = host
    }

    private let identity = ShareExtensionIdentity.resolve()

    private func cancelShare() {
        extensionContext?.cancelRequest(
            withError: NSError(domain: identity.bundleIdentifier, code: NSUserCancelledError)
        )
    }

    private func stageAndHandoff(noteText: String) async {
        guard let containerURL = FileManager.default.containerURL(
            forSecurityApplicationGroupIdentifier: identity.appGroupID
        ) else {
            cancelShare()
            return
        }

        let inboxURL = containerURL.appendingPathComponent(ShareExtensionConstants.inboxDirectoryName, isDirectory: true)
        do {
            try FileManager.default.createDirectory(at: inboxURL, withIntermediateDirectories: true)
        } catch {
            cancelShare()
            return
        }

        let handoffID = UUID().uuidString.lowercased()
        let collected = await collectItems(into: inboxURL, handoffID: handoffID, noteText: noteText)
        if !collected.omitted.isEmpty {
            let hasContent = collected.text != nil || collected.urlString != nil || !collected.attachments.isEmpty
            guard await confirmLeavingOut(collected.omitted, hasContent: hasContent) else {
                for file in collected.attachments {
                    try? FileManager.default.removeItem(at: inboxURL.appendingPathComponent(file.relativeFileName))
                }
                cancelShare()
                return
            }
        }
        let envelope = ShareEnvelope(
            version: 1,
            id: handoffID,
            createdAtMs: Int64(Date().timeIntervalSince1970 * 1000),
            text: collected.text,
            urlString: collected.urlString,
            attachments: collected.attachments,
            omitted: collected.omitted.isEmpty ? nil : collected.omitted
        )

        do {
            let encoder = JSONEncoder()
            encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
            let data = try encoder.encode(envelope)
            let manifestURL = inboxURL.appendingPathComponent("\(handoffID).json")
            try data.write(to: manifestURL, options: [.atomic])
            if let handoffURL = URL(string: "\(identity.urlScheme)://share-handoff?id=\(handoffID)") {
                openContainingApp(handoffURL) { [weak self] in
                    self?.extensionContext?.completeRequest(returningItems: nil)
                }
            } else {
                extensionContext?.completeRequest(returningItems: nil)
            }
        } catch {
            cancelShare()
        }
    }

    /// Says which files stay behind before anything is sent. Returns whether to go on without them.
    private func confirmLeavingOut(_ omitted: ShareOmittedFiles, hasContent: Bool) async -> Bool {
        let isKorean = Locale.current.language.languageCode?.identifier.lowercased() == "ko"
        return await withCheckedContinuation { continuation in
            let alert = UIAlertController(
                title: isKorean ? "일부 파일을 공유할 수 없음" : "Some files can't be shared",
                message: omitted.message(isKorean: isKorean),
                preferredStyle: .alert
            )
            if hasContent {
                alert.addAction(UIAlertAction(title: isKorean ? "취소" : "Cancel", style: .cancel) { _ in
                    continuation.resume(returning: false)
                })
                alert.addAction(UIAlertAction(title: isKorean ? "나머지 보내기" : "Send the rest", style: .default) { _ in
                    continuation.resume(returning: true)
                })
            } else {
                alert.addAction(UIAlertAction(title: isKorean ? "확인" : "OK", style: .cancel) { _ in
                    continuation.resume(returning: false)
                })
            }
            present(alert, animated: true)
        }
    }

    private func collectItems(
        into inboxURL: URL,
        handoffID: String,
        noteText: String
    ) async -> (text: String?, urlString: String?, attachments: [ShareEnvelopeAttachment], omitted: ShareOmittedFiles) {
        var textParts: [String] = []
        let trimmedNote = noteText.trimmingCharacters(in: .whitespacesAndNewlines)
        if !trimmedNote.isEmpty {
            textParts.append(trimmedNote)
        }
        var foundURL: String?
        var attachments: [ShareEnvelopeAttachment] = []
        var omitted = ShareOmittedFiles()

        let items = (extensionContext?.inputItems as? [NSExtensionItem]) ?? []
        for item in items {
            if let attributed = item.attributedContentText?.string.trimmingCharacters(in: .whitespacesAndNewlines),
               !attributed.isEmpty,
               !textParts.contains(attributed)
            {
                textParts.append(attributed)
            }
            for provider in item.attachments ?? [] {
                if foundURL == nil, provider.hasItemConformingToTypeIdentifier(UTType.url.identifier) {
                    if let url = await loadURL(from: provider),
                       let scheme = url.scheme?.lowercased(),
                       scheme == "https" || scheme == "http"
                    {
                        foundURL = url.absoluteString
                        continue
                    }
                }
                let isFile = provider.hasItemConformingToTypeIdentifier(UTType.fileURL.identifier)
                if isFile || provider.hasItemConformingToTypeIdentifier(UTType.image.identifier) {
                    guard attachments.count < ShareExtensionConstants.maxAttachments else {
                        omitted.overCount += 1
                        continue
                    }
                    let result = isFile
                        ? await stageFile(from: provider, inboxURL: inboxURL, handoffID: handoffID, index: attachments.count)
                        : await stageImageData(from: provider, inboxURL: inboxURL, handoffID: handoffID, index: attachments.count)
                    switch result {
                    case .staged(let attachment): attachments.append(attachment)
                    case .tooLarge: omitted.overSize += 1
                    case .unreadable: omitted.unreadable += 1
                    }
                } else if provider.hasItemConformingToTypeIdentifier(UTType.plainText.identifier) {
                    if let text = await loadPlainText(from: provider), !text.isEmpty, !textParts.contains(text) {
                        textParts.append(text)
                    }
                }
            }
        }

        let joined = textParts.joined(separator: "\n")
        let boundedText = joined.isEmpty
            ? nil
            : ShareExtensionHelpers.clampUTF8(joined, maxBytes: ShareExtensionConstants.maxTextUTF8Bytes)
        return (boundedText, foundURL, attachments, omitted)
    }

    private func loadURL(from provider: NSItemProvider) async -> URL? {
        await withCheckedContinuation { continuation in
            provider.loadItem(forTypeIdentifier: UTType.url.identifier, options: nil) { item, _ in
                continuation.resume(returning: item as? URL)
            }
        }
    }

    private func loadPlainText(from provider: NSItemProvider) async -> String? {
        await withCheckedContinuation { continuation in
            provider.loadItem(forTypeIdentifier: UTType.plainText.identifier, options: nil) { item, _ in
                let raw = (item as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
                continuation.resume(returning: raw)
            }
        }
    }

    private func stageFile(
        from provider: NSItemProvider,
        inboxURL: URL,
        handoffID: String,
        index: Int
    ) async -> ShareStagingResult {
        await withCheckedContinuation { continuation in
            provider.loadFileRepresentation(forTypeIdentifier: UTType.item.identifier) { sourceURL, _ in
                guard let sourceURL, sourceURL.isFileURL else {
                    continuation.resume(returning: .unreadable)
                    return
                }
                let fm = FileManager.default
                guard let values = try? sourceURL.resourceValues(
                    forKeys: [.isRegularFileKey, .isSymbolicLinkKey, .fileSizeKey, .contentTypeKey]
                ),
                      values.isRegularFile == true,
                      values.isSymbolicLink != true,
                      let size = values.fileSize,
                      size > 0
                else {
                    continuation.resume(returning: .unreadable)
                    return
                }
                guard Int64(size) <= ShareExtensionConstants.maxAttachmentBytes else {
                    continuation.resume(returning: .tooLarge)
                    return
                }
                let relative = ShareExtensionHelpers.buildSafeRelativeFileName(
                    handoffID: handoffID,
                    index: index,
                    rawName: sourceURL.lastPathComponent,
                    fallback: "shared-\(index)"
                )
                let destURL = inboxURL.appendingPathComponent(relative)
                do {
                    try fm.copyItem(at: sourceURL, to: destURL)
                    let mime = values.contentType?.preferredMIMEType ?? "application/octet-stream"
                    continuation.resume(
                        returning: .staged(ShareEnvelopeAttachment(
                            relativeFileName: relative,
                            mimeType: mime,
                            byteCount: Int64(size)
                        ))
                    )
                } catch {
                    continuation.resume(returning: .unreadable)
                }
            }
        }
    }

    private func stageImageData(
        from provider: NSItemProvider,
        inboxURL: URL,
        handoffID: String,
        index: Int
    ) async -> ShareStagingResult {
        await withCheckedContinuation { continuation in
            provider.loadDataRepresentation(forTypeIdentifier: UTType.image.identifier) { data, _ in
                if let data, Int64(data.count) > ShareExtensionConstants.maxAttachmentBytes {
                    continuation.resume(returning: .tooLarge)
                    return
                }
                guard let data,
                      !data.isEmpty,
                      let format = ShareExtensionHelpers.sniffImageFormat(from: data)
                else {
                    continuation.resume(returning: .unreadable)
                    return
                }
                let relative = ShareExtensionHelpers.buildSafeRelativeFileName(
                    handoffID: handoffID,
                    index: index,
                    rawName: "image.\(format.ext)",
                    fallback: "image.\(format.ext)"
                )
                let destURL = inboxURL.appendingPathComponent(relative)
                do {
                    try data.write(to: destURL, options: [.atomic])
                    continuation.resume(
                        returning: .staged(ShareEnvelopeAttachment(
                            relativeFileName: relative,
                            mimeType: format.mime,
                            byteCount: Int64(data.count)
                        ))
                    )
                } catch {
                    continuation.resume(returning: .unreadable)
                }
            }
        }
    }

    private func openContainingApp(_ url: URL, completion: @escaping @MainActor () -> Void) {
        var responder: UIResponder? = self
        while let current = responder {
            if let application = current as? UIApplication {
                application.open(url, options: [:]) { _ in
                    Task { @MainActor in
                        completion()
                    }
                }
                return
            }
            responder = current.next
        }
        completion()
    }
}

private struct GoatShareSheetView: View {
    @Environment(\.locale) private var locale
    @State private var noteText = ""
    let onCancel: () -> Void
    let onSend: (String) -> Void

    private var isKorean: Bool {
        locale.language.languageCode?.identifier.lowercased() == "ko"
    }

    var body: some View {
        NavigationStack {
            VStack(alignment: .leading, spacing: 12) {
                Text(isKorean ? "GOAT 2에 보낼 메모 추가" : "Add a note for GOAT 2")
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(.secondary)
                TextEditor(text: $noteText)
                    .font(.system(size: 15))
                    .frame(minHeight: 110)
                    .padding(8)
                    .overlay(
                        RoundedRectangle(cornerRadius: 10)
                            .stroke(Color.secondary.opacity(0.25), lineWidth: 1)
                    )
                Spacer(minLength: 0)
            }
            .padding(16)
            .navigationTitle(isKorean ? "GOAT 2로 공유" : "Share to GOAT 2")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(isKorean ? "취소" : "Cancel", action: onCancel)
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button(isKorean ? "보내기" : "Send") {
                        onSend(noteText)
                    }
                    .fontWeight(.semibold)
                }
            }
        }
    }
}
#endif
