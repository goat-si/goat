// GOAT 2 Native Share Extension principal controller.
// Target: `GOAT2NativeShareExtension` (`si.goat.goat2.native.share`, App Group `group.si.goat.goat2.native`).
// Stages shared text, URLs, images, and files into the native App Group container and hands off
// to `goat2-native://share-handoff?id=<uuid>` with strict size, scheme, and filename bounds.

#if canImport(UIKit) && os(iOS)
import Foundation
import SwiftUI
import UIKit
import UniformTypeIdentifiers

private enum ShareExtensionConstants {
    static let appGroupID = "group.si.goat.goat2.native"
    static let urlScheme = "goat2-native"
    static let inboxDirectoryName = "ShareHandoffInbox"
    static let maxAttachments = 10
    static let maxAttachmentBytes: Int64 = 25 * 1024 * 1024
    static let maxTextUTF8Bytes = 32 * 1024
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

    private func cancelShare() {
        extensionContext?.cancelRequest(
            withError: NSError(domain: "si.goat.goat2.native.share", code: NSUserCancelledError)
        )
    }

    private func stageAndHandoff(noteText: String) async {
        guard let containerURL = FileManager.default.containerURL(
            forSecurityApplicationGroupIdentifier: ShareExtensionConstants.appGroupID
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
        let envelope = ShareEnvelope(
            version: 1,
            id: handoffID,
            createdAtMs: Int64(Date().timeIntervalSince1970 * 1000),
            text: collected.text,
            urlString: collected.urlString,
            attachments: collected.attachments
        )

        do {
            let encoder = JSONEncoder()
            encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
            let data = try encoder.encode(envelope)
            let manifestURL = inboxURL.appendingPathComponent("\(handoffID).json")
            try data.write(to: manifestURL, options: [.atomic])
            if let handoffURL = URL(string: "\(ShareExtensionConstants.urlScheme)://share-handoff?id=\(handoffID)") {
                openContainingApp(handoffURL)
            }
            extensionContext?.completeRequest(returningItems: nil)
        } catch {
            cancelShare()
        }
    }

    private func collectItems(
        into inboxURL: URL,
        handoffID: String,
        noteText: String
    ) async -> (text: String?, urlString: String?, attachments: [ShareEnvelopeAttachment]) {
        var textParts: [String] = []
        let trimmedNote = noteText.trimmingCharacters(in: .whitespacesAndNewlines)
        if !trimmedNote.isEmpty {
            textParts.append(trimmedNote)
        }
        var foundURL: String?
        var attachments: [ShareEnvelopeAttachment] = []

        let items = (extensionContext?.inputItems as? [NSExtensionItem]) ?? []
        for item in items {
            if let attributed = item.attributedContentText?.string.trimmingCharacters(in: .whitespacesAndNewlines),
               !attributed.isEmpty,
               !textParts.contains(attributed)
            {
                textParts.append(attributed)
            }
            for provider in item.attachments ?? [] {
                guard attachments.count < ShareExtensionConstants.maxAttachments else { break }
                if foundURL == nil, provider.hasItemConformingToTypeIdentifier(UTType.url.identifier) {
                    if let url = await loadURL(from: provider),
                       let scheme = url.scheme?.lowercased(),
                       scheme == "https" || scheme == "http"
                    {
                        foundURL = url.absoluteString
                        continue
                    }
                }
                if provider.hasItemConformingToTypeIdentifier(UTType.fileURL.identifier) {
                    if let staged = await stageFile(from: provider, inboxURL: inboxURL, handoffID: handoffID, index: attachments.count) {
                        attachments.append(staged)
                    }
                } else if provider.hasItemConformingToTypeIdentifier(UTType.image.identifier) {
                    if let staged = await stageImageData(from: provider, inboxURL: inboxURL, handoffID: handoffID, index: attachments.count) {
                        attachments.append(staged)
                    }
                } else if provider.hasItemConformingToTypeIdentifier(UTType.plainText.identifier) {
                    if let text = await loadPlainText(from: provider), !text.isEmpty, !textParts.contains(text) {
                        textParts.append(text)
                    }
                }
            }
        }

        let joined = textParts.joined(separator: "\n")
        let boundedText = joined.isEmpty ? nil : clampUTF8(joined, maxBytes: ShareExtensionConstants.maxTextUTF8Bytes)
        return (boundedText, foundURL, attachments)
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
    ) async -> ShareEnvelopeAttachment? {
        await withCheckedContinuation { continuation in
            provider.loadFileRepresentation(forTypeIdentifier: UTType.item.identifier) { sourceURL, _ in
                guard let sourceURL, sourceURL.isFileURL else {
                    continuation.resume(returning: nil)
                    return
                }
                let fm = FileManager.default
                guard let values = try? sourceURL.resourceValues(forKeys: [.isRegularFileKey, .fileSizeKey, .contentTypeKey]),
                      values.isRegularFile == true,
                      let size = values.fileSize,
                      size > 0,
                      Int64(size) <= ShareExtensionConstants.maxAttachmentBytes
                else {
                    continuation.resume(returning: nil)
                    return
                }
                let cleanName = Self.sanitizeFileName(sourceURL.lastPathComponent, fallback: "shared-\(index)")
                let relative = "\(handoffID)-\(index)-\(cleanName)"
                let destURL = inboxURL.appendingPathComponent(relative)
                do {
                    try fm.copyItem(at: sourceURL, to: destURL)
                    let mime = values.contentType?.preferredMIMEType ?? "application/octet-stream"
                    continuation.resume(
                        returning: ShareEnvelopeAttachment(
                            relativeFileName: relative,
                            mimeType: mime,
                            byteCount: Int64(size)
                        )
                    )
                } catch {
                    continuation.resume(returning: nil)
                }
            }
        }
    }

    private func stageImageData(
        from provider: NSItemProvider,
        inboxURL: URL,
        handoffID: String,
        index: Int
    ) async -> ShareEnvelopeAttachment? {
        await withCheckedContinuation { continuation in
            provider.loadDataRepresentation(forTypeIdentifier: UTType.image.identifier) { data, _ in
                guard let data, !data.isEmpty, Int64(data.count) <= ShareExtensionConstants.maxAttachmentBytes else {
                    continuation.resume(returning: nil)
                    return
                }
                let relative = "\(handoffID)-\(index)-image.png"
                let destURL = inboxURL.appendingPathComponent(relative)
                do {
                    try data.write(to: destURL, options: [.atomic])
                    continuation.resume(
                        returning: ShareEnvelopeAttachment(
                            relativeFileName: relative,
                            mimeType: "image/png",
                            byteCount: Int64(data.count)
                        )
                    )
                } catch {
                    continuation.resume(returning: nil)
                }
            }
        }
    }

    private func openContainingApp(_ url: URL) {
        var responder: UIResponder? = self
        while let current = responder {
            if let application = current as? UIApplication {
                application.open(url, options: [:], completionHandler: nil)
                return
            }
            responder = current.next
        }
    }

    private static func sanitizeFileName(_ raw: String, fallback: String) -> String {
        let base = URL(fileURLWithPath: raw).lastPathComponent
        let filtered = base.unicodeScalars.filter { scalar in
            scalar.value >= 0x20 && scalar.value != 0x7F && scalar != "/" && scalar != "\\"
        }
        var cleaned = String(String.UnicodeScalarView(filtered)).trimmingCharacters(in: .whitespacesAndNewlines)
        while cleaned.hasPrefix(".") { cleaned.removeFirst() }
        cleaned = cleaned.replacingOccurrences(of: "..", with: "_")
        return cleaned.isEmpty ? fallback : String(cleaned.prefix(80))
    }

    private func clampUTF8(_ value: String, maxBytes: Int) -> String {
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
}

private struct GoatShareSheetView: View {
    @State private var noteText = ""
    let onCancel: () -> Void
    let onSend: (String) -> Void

    var body: some View {
        NavigationStack {
            VStack(alignment: .leading, spacing: 12) {
                Text("Add a note for GOAT 2")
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
            .navigationTitle("Share to GOAT 2")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Cancel", action: onCancel)
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button("Send") {
                        onSend(noteText)
                    }
                    .fontWeight(.semibold)
                }
            }
        }
    }
}
#endif
