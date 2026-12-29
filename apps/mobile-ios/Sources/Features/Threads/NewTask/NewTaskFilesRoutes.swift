import Foundation
import SwiftUI
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

/// RN `FilesUnavailable` / `ThreadFilesRouteScreen` / `AttachmentDocumentBody` unavailable copy.
public enum NewTaskFilesUnavailableCopy {
    public static var filesTitle: String { GoatL10n.sourceText("Files unavailable") }
    public static var noWorkspaceDetail: String { GoatL10n.sourceText("This thread does not have an active workspace path.") }
    public static var fileTitle: String { GoatL10n.sourceText("File unavailable") }
    public static var invalidPathDetail: String { GoatL10n.sourceText("This file path is invalid.") }
    public static var missingAttachmentDetail: String { GoatL10n.sourceText("This draft attachment could not be found.") }
}

/// Resolved presentation model for a local draft attachment preview.
public enum NewTaskAttachmentPreviewKind: Equatable, Sendable {
    case missing
    case image(url: URL, fileName: String, subtitle: String)
    case text(url: URL, fileName: String, subtitle: String, contents: String, truncated: Bool)
    case file(fileName: String, mimeType: String, subtitle: String, fileExists: Bool)
}

/// Pure helpers for building `.newTaskFiles`, `.newTaskFile`, and `.newTaskAttachment` inputs from `NewTaskFlowStore`.
public enum NewTaskFilesRouteSupport {
    private static let maxInlineTextPreviewBytes = 1_048_576
    private static let imageExtensions: Set<String> = [
        "png", "jpg", "jpeg", "gif", "webp", "heic", "heif", "bmp", "tiff", "tif",
    ]
    private static let textExtensions: Set<String> = [
        "txt", "md", "markdown", "json", "yaml", "yml", "toml", "xml", "csv", "tsv",
        "swift", "ts", "tsx", "js", "jsx", "rs", "go", "py", "sh", "zsh", "css", "html", "log",
    ]

    /// Builds `GoatFilesContext` from the active draft's project (RN `ThreadFilesTreeScreen` / `ThreadFileScreen`).
    @MainActor
    public static func filesContext(for flow: NewTaskFlowStore) -> GoatFilesContext? {
        guard let record = flow.activeRecord,
              let project = flow.project(for: record) else {
            return nil
        }
        let cwd = (record.workspace.worktreePath ?? project.workspaceRoot).trimmingCharacters(in: .whitespacesAndNewlines)
        guard !cwd.isEmpty else { return nil }
        return GoatFilesContext(
            environmentId: project.environmentId,
            projectId: project.id,
            cwd: cwd,
            projectName: newTaskShownProjectTitle(project.title)
        )
    }

    @MainActor
    public static func attachment(
        for flow: NewTaskFlowStore,
        attachmentId: String
    ) -> ComposerAttachmentItem? {
        flow.activeRecord?.attachmentItems.first { $0.id == attachmentId }
    }

    public static func localFileURL(for localURI: String) -> URL? {
        let trimmed = localURI.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }
        if let url = URL(string: trimmed), url.isFileURL {
            return url
        }
        if trimmed.hasPrefix("/") {
            return URL(fileURLWithPath: trimmed)
        }
        return nil
    }

    /// RN `AttachmentFileScreen.tsx:246`: `"Draft attachment · <size>"`.
    public static func attachmentSubtitle(sizeLabel: String, localURL: URL?) -> String {
        let trimmed = sizeLabel.trimmingCharacters(in: .whitespacesAndNewlines)
        if !trimmed.isEmpty {
            return GoatL10n.sourceText("Draft attachment · \(trimmed)")
        }
        if let localURL,
           let attributes = try? FileManager.default.attributesOfItem(atPath: localURL.path),
           let byteCount = attributes[.size] as? NSNumber,
           byteCount.int64Value > 0 {
            let formatted = ByteCountFormatter.string(fromByteCount: byteCount.int64Value, countStyle: .file)
            return GoatL10n.sourceText("Draft attachment · \(formatted)")
        }
        return GoatL10n.sourceText("Draft attachment")
    }

    @MainActor
    public static func attachmentPreview(
        for flow: NewTaskFlowStore,
        attachmentId: String
    ) -> NewTaskAttachmentPreviewKind {
        guard let item = attachment(for: flow, attachmentId: attachmentId) else {
            return .missing
        }
        let localURL = localFileURL(for: item.localURI)
        let fileExists = localURL.map { FileManager.default.fileExists(atPath: $0.path) } ?? false
        let subtitle = attachmentSubtitle(sizeLabel: item.sizeLabel, localURL: fileExists ? localURL : nil)
        let lowerMime = item.mimeType.lowercased()
        let ext = (item.fileName as NSString).pathExtension.lowercased()

        if let localURL, fileExists, lowerMime.hasPrefix("image/") || imageExtensions.contains(ext) {
            return .image(url: localURL, fileName: item.fileName, subtitle: subtitle)
        }

        if let localURL, fileExists, isTextAttachment(lowerMime: lowerMime, ext: ext),
           let decoded = textHead(of: localURL).flatMap({ AttachmentDocument.decodeText($0, limit: maxInlineTextPreviewBytes) }) {
            return .text(
                url: localURL,
                fileName: item.fileName,
                subtitle: subtitle,
                contents: decoded.text,
                truncated: decoded.truncated
            )
        }

        return .file(
            fileName: item.fileName,
            mimeType: item.mimeType,
            subtitle: subtitle,
            fileExists: fileExists
        )
    }

    /// One byte past the preview limit, enough to know whether the file goes on.
    private static func textHead(of url: URL) -> Data? {
        guard let handle = try? FileHandle(forReadingFrom: url) else { return nil }
        defer { try? handle.close() }
        return try? handle.read(upToCount: maxInlineTextPreviewBytes + 1) ?? Data()
    }

    private static func isTextAttachment(lowerMime: String, ext: String) -> Bool {
        if lowerMime.hasPrefix("text/") || lowerMime == "application/json" || lowerMime == "application/xml" {
            return true
        }
        return textExtensions.contains(ext)
    }
}

// MARK: - .newTaskFiles

/// Workspace files browser for the active new-task draft (`GoatRoute.newTaskFiles`, RN `Stack.tsx:869-873`).
public struct NewTaskFilesScreen: View {
    @Environment(\.goatPalette) private var palette
    @Bindable private var flow: NewTaskFlowStore
    private let client: any GoatCoreClientProtocol
    private let onOpenFile: (String) -> Void

    public init(
        flow: NewTaskFlowStore,
        client: any GoatCoreClientProtocol,
        onOpenFile: @escaping (String) -> Void
    ) {
        self.flow = flow
        self.client = client
        self.onOpenFile = onOpenFile
    }

    public var body: some View {
        Group {
            if let context = NewTaskFilesRouteSupport.filesContext(for: flow) {
                NewTaskFilesBrowserHost(
                    context: context,
                    client: client,
                    onOpenFile: onOpenFile
                )
                .id(context)
            } else if flow.isLoadingContext {
                ProgressView(GoatL10n.sourceText("Opening files..."))
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .background(palette.sheet.color.ignoresSafeArea())
                    .navigationTitle(GoatL10n.sourceText("Files"))
                    #if os(iOS)
                    .navigationBarTitleDisplayMode(.inline)
                    #endif
            } else {
                NewTaskFilesUnavailableView(
                    navigationTitle: GoatL10n.sourceText("Files"),
                    title: NewTaskFilesUnavailableCopy.filesTitle,
                    detail: NewTaskFilesUnavailableCopy.noWorkspaceDetail
                )
            }
        }
        .task {
            await flow.reloadIfNeeded()
        }
    }
}

/// Hosts `FilesBrowserView` with a local `GoatNavigator` interceptor so file taps call `onOpenFile`
/// (pushing `.newTaskFile`) instead of routing to `.threadFile`.
private struct NewTaskFilesBrowserHost: View {
    @State private var viewModel: FilesBrowserViewModel
    @State private var fileOpenInterceptor: GoatNavigator

    init(
        context: GoatFilesContext,
        client: any GoatCoreClientProtocol,
        onOpenFile: @escaping (String) -> Void
    ) {
        _viewModel = State(initialValue: FilesBrowserViewModel(context: context, client: client))
        _fileOpenInterceptor = State(
            initialValue: GoatNavigator(
                registry: GoatDestinationRegistry(),
                effects: .none,
                onUnregisteredRoute: { route in
                    if case .threadFile(_, let path, _) = route {
                        onOpenFile(path)
                    }
                }
            )
        )
    }

    var body: some View {
        FilesBrowserView(viewModel: viewModel)
            .environment(fileOpenInterceptor)
    }
}

// MARK: - .newTaskFile(path:)

/// Workspace file viewer for the active new-task draft (`GoatRoute.newTaskFile`, RN `Stack.tsx:874-878`).
public struct NewTaskFileScreen: View {
    @Environment(\.goatPalette) private var palette
    @Bindable private var flow: NewTaskFlowStore
    private let client: any GoatCoreClientProtocol
    private let path: String
    private let line: Int?

    public init(
        flow: NewTaskFlowStore,
        client: any GoatCoreClientProtocol,
        path: String,
        line: Int? = nil
    ) {
        self.flow = flow
        self.client = client
        self.path = path
        self.line = line
    }

    public var body: some View {
        let trimmedPath = path.trimmingCharacters(in: .whitespacesAndNewlines)
        Group {
            if let context = NewTaskFilesRouteSupport.filesContext(for: flow) {
                if trimmedPath.isEmpty {
                    NewTaskFilesUnavailableView(
                        navigationTitle: GoatL10n.sourceText("Files"),
                        title: NewTaskFilesUnavailableCopy.fileTitle,
                        detail: NewTaskFilesUnavailableCopy.invalidPathDetail
                    )
                } else {
                    FileRouteScreen(
                        context: context,
                        path: trimmedPath,
                        line: line,
                        client: client
                    )
                    .id("\(context.environmentId)|\(context.cwd ?? "")|\(trimmedPath)|\(line.map(String.init) ?? "")")
                }
            } else if flow.isLoadingContext {
                ProgressView(GoatL10n.sourceText("Opening file..."))
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .background(palette.sheet.color.ignoresSafeArea())
                    .navigationTitle((trimmedPath as NSString).lastPathComponent.isEmpty ? GoatL10n.sourceText("Files") : (trimmedPath as NSString).lastPathComponent)
                    #if os(iOS)
                    .navigationBarTitleDisplayMode(.inline)
                    #endif
            } else {
                NewTaskFilesUnavailableView(
                    navigationTitle: GoatL10n.sourceText("Files"),
                    title: NewTaskFilesUnavailableCopy.filesTitle,
                    detail: NewTaskFilesUnavailableCopy.noWorkspaceDetail
                )
            }
        }
        .task {
            await flow.reloadIfNeeded()
        }
    }
}

// MARK: - .newTaskAttachment(attachmentId:)

/// Draft attachment preview (`GoatRoute.newTaskAttachment`, RN `AttachmentFileScreen.tsx` & `Stack.tsx:879-883`).
public struct NewTaskAttachmentScreen: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.dismiss) private var dismiss
    @Bindable private var flow: NewTaskFlowStore
    private let attachmentId: String
    private let onBack: (() -> Void)?

    public init(
        flow: NewTaskFlowStore,
        attachmentId: String,
        onBack: (() -> Void)? = nil
    ) {
        self.flow = flow
        self.attachmentId = attachmentId
        self.onBack = onBack
    }

    public var body: some View {
        let preview = NewTaskFilesRouteSupport.attachmentPreview(for: flow, attachmentId: attachmentId)
        Group {
            switch preview {
            case .missing:
                NewTaskFilesUnavailableView(
                    navigationTitle: GoatL10n.sourceText("Attachment"),
                    title: NewTaskFilesUnavailableCopy.fileTitle,
                    detail: NewTaskFilesUnavailableCopy.missingAttachmentDetail
                )
            case .image(let url, let fileName, let subtitle):
                imageAttachmentBody(url: url, fileName: fileName, subtitle: subtitle)
            case .text(_, let fileName, let subtitle, _, _), .file(let fileName, _, let subtitle, true):
                if let item = NewTaskFilesRouteSupport.attachment(for: flow, attachmentId: attachmentId),
                   let url = NewTaskFilesRouteSupport.localFileURL(for: item.localURI) {
                    documentBody(item, url: url, fileName: fileName, subtitle: subtitle)
                }
            case .file(let fileName, _, let subtitle, false):
                unavailableFileBody(fileName: fileName, subtitle: subtitle)
            }
        }
    }

    private func imageAttachmentBody(url: URL, fileName: String, subtitle: String) -> some View {
        ScrollView {
            VStack(spacing: 16) {
                localImageView(url: url, fileName: fileName)
                attachmentMetadataCard(fileName: fileName, subtitle: subtitle, symbolName: "photo")
            }
            .padding(GoatTokens.Layout.screenHorizontalPadding)
        }
        .background(palette.sheet.color.ignoresSafeArea())
        .navigationTitle(fileName)
        #if os(iOS)
        .navigationBarTitleDisplayMode(.inline)
        #endif
        .toolbar { attachmentToolbar(title: fileName, subtitle: subtitle) }
    }

    @ViewBuilder
    private func localImageView(url: URL, fileName: String) -> some View {
        if let data = try? Data(contentsOf: url) {
            #if canImport(UIKit)
            if let image = UIImage(data: data) {
                Image(uiImage: image)
                    .resizable()
                    .scaledToFit()
                    .clipShape(RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous))
                    .accessibilityLabel(fileName)
            } else {
                unavailableImageCard
            }
            #elseif canImport(AppKit)
            if let image = NSImage(data: data) {
                Image(nsImage: image)
                    .resizable()
                    .scaledToFit()
                    .clipShape(RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous))
                    .accessibilityLabel(fileName)
            } else {
                unavailableImageCard
            }
            #endif
        } else {
            unavailableImageCard
        }
    }

    private var unavailableImageCard: some View {
        VStack(spacing: 8) {
            Image(systemName: "photo")
                .font(.system(size: 28, weight: .medium))
                .foregroundStyle(palette.iconMuted.color)
            Text(GoatL10n.sourceText("Image unavailable"))
                .font(GoatTokens.Typography.rowTitle)
                .foregroundStyle(palette.foreground.color)
        }
        .frame(maxWidth: .infinity)
        .padding(.vertical, 36)
        .background(palette.groupedCard.color)
        .clipShape(RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous))
    }

    @ViewBuilder
    private func documentBody(_ item: ComposerAttachmentItem, url: URL, fileName: String, subtitle: String) -> some View {
        let actions = AttachmentDocumentActions(
            addToChat: AttachmentDocument.isZip(name: fileName, mimeType: item.mimeType) ? addToDraft : nil,
            pasteInline: AttachmentDocument(name: fileName, mimeType: item.mimeType).kind == .text ? pasteInline : nil,
            removeFromDraft: removeFromDraft
        )
        if AttachmentDocument.isZip(name: fileName, mimeType: item.mimeType) {
            ZipArchiveView(name: fileName, subtitle: subtitle, source: .file(url), actions: actions)
        } else {
            AttachmentDocumentViewer(name: fileName, mimeType: item.mimeType, subtitle: subtitle, source: .file(url), actions: actions)
        }
    }

    /// Adds a file from an open ZIP to the draft that holds the ZIP. Returns why when it cannot.
    private func addToDraft(name: String, mimeType: String, file: SentAttachmentFile) async -> String? {
        await flow.addDraftFile(name: name, mimeType: mimeType, file: file)
    }

    private func pasteInline(_ text: String) -> String? {
        let message = flow.pasteAttachmentInline(attachmentId, text: text)
        if message == nil { close() }
        return message
    }

    private func unavailableFileBody(fileName: String, subtitle: String) -> some View {
        VStack(spacing: 16) {
            attachmentMetadataCard(fileName: fileName, subtitle: subtitle, symbolName: "doc")
            VStack(spacing: 6) {
                Text(NewTaskFilesUnavailableCopy.fileTitle)
                    .font(GoatTokens.Typography.rowTitle)
                    .foregroundStyle(palette.foreground.color)
                Text(GoatL10n.sourceText("The local attachment file could not be opened."))
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .multilineTextAlignment(.center)
            }
            .padding(.horizontal, 16)
        }
        .padding(GoatTokens.Layout.screenHorizontalPadding)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(palette.sheet.color.ignoresSafeArea())
        .navigationTitle(fileName)
        #if os(iOS)
        .navigationBarTitleDisplayMode(.inline)
        #endif
        .toolbar { attachmentToolbar(title: fileName, subtitle: subtitle) }
    }

    private func attachmentMetadataCard(
        fileName: String,
        subtitle: String,
        symbolName: String
    ) -> some View {
        HStack(spacing: 12) {
            Image(systemName: symbolName)
                .font(.system(size: 20, weight: .medium))
                .foregroundStyle(palette.iconMuted.color)
                .frame(width: 28, height: 28)
                .accessibilityHidden(true)

            VStack(alignment: .leading, spacing: 2) {
                Text(fileName)
                    .font(GoatTokens.Typography.rowTitle)
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(2)
                Text(subtitle)
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .lineLimit(1)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .padding(16)
        .background(palette.groupedCard.color)
        .clipShape(RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous))
    }

    @ToolbarContentBuilder
    private func attachmentToolbar(title: String, subtitle: String) -> some ToolbarContent {
        ToolbarItem(placement: .principal) {
            VStack(spacing: 1) {
                Text(title)
                    .font(.headline)
                    .lineLimit(1)
                Text(subtitle)
                    .font(.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .lineLimit(1)
            }
        }
        ToolbarItem(placement: .primaryAction) {
            Menu {
                Button(role: .destructive) {
                    removeFromDraft()
                } label: {
                    Label(GoatL10n.sourceText("Remove from draft"), systemImage: "trash")
                }
            } label: {
                Image(systemName: "ellipsis.circle")
                    .foregroundStyle(palette.foreground.color)
            }
            .accessibilityLabel(GoatL10n.sourceText("File actions"))
        }
    }

    private func removeFromDraft() {
        if let draftId = flow.activeDraftId {
            flow.store.update(draftId) { record in
                record.attachments.removeAll { $0.id == attachmentId }
            }
        }
        close()
    }

    private func close() {
        if let onBack {
            onBack()
        } else {
            dismiss()
        }
    }
}

// MARK: - Draft edits from an attachment

extension NewTaskFlowStore {
    /// Stages bytes in the active draft within its attachment count and the composer's size limits.
    func addDraftFile(name: String, mimeType: String, data: Data) async -> String? {
        guard let draftId = activeDraftId, store.record(draftId) != nil else { return GoatL10n.sourceText("This draft is no longer open.") }
        let limit = context?.maxAttachments ?? NewTaskDraftViewModel.defaultMaxAttachments
        if !mimeType.lowercased().hasPrefix("image/"), Int64(data.count) > ThreadDetailViewModel.maxFileAttachmentBytes {
            return ThreadDetailViewModel.fileSizeLimitErrorMessage(fileName: name, isKorean: GoatL10n.isKoreanLocale(GoatL10n.activeLocale))
        }
        do {
            let (sent, file) = try await Task.detached(priority: .userInitiated) {
                let sent = try ComposerImageFit.sendable(data, name: name, mimeType: mimeType)
                return (sent, try SentAttachmentFile(data: sent.data, name: sent.name))
            }.value
            guard let record = store.record(draftId) else { return GoatL10n.sourceText("This draft is no longer open.") }
            guard record.attachments.count < limit else {
                return GoatL10n.sourceText("This message already has as many attachments as it can hold.")
            }
            let item = ComposerAttachmentItem(
                id: "att-\(makeID())", fileName: sent.name, mimeType: sent.mimeType,
                sizeLabel: StorageCacheBreakdown.formatBytes(Int64(sent.data.count)), localURI: file.url.absoluteString
            )
            // The store copies the file into the draft folder before this returns; the staged one goes with `file`.
            store.update(draftId) { $0.attachments.append(ComposerDraftRecord.Attachment(item)) }
            withExtendedLifetime(file) {}
            let saved = store.record(draftId)?.attachmentItems.first { $0.id == item.id }
            guard let saved, saved.localURI != item.localURI else {
                store.update(draftId) { $0.attachments.removeAll { $0.id == item.id } }
                return store.lastWriteError ?? GoatL10n.sourceText("The file could not be saved to this draft.")
            }
            return nil
        } catch {
            return error.localizedDescription
        }
    }

    /// Moves a text attachment into the draft's message and drops the attachment in the same edit.
    func pasteAttachmentInline(_ attachmentId: String, text: String) -> String? {
        guard let draftId = activeDraftId, let record = store.record(draftId),
              record.attachments.contains(where: { $0.id == attachmentId }) else { return NewTaskFilesUnavailableCopy.missingAttachmentDetail }
        switch AttachmentPasteInline.merge(current: record.text, paste: text) {
        case .text(let merged):
            store.update(draftId) {
                $0.text = merged
                $0.attachments.removeAll { $0.id == attachmentId }
            }
            return nil
        case .tooLargeForInline:
            return GoatL10n.sourceText("This text is too long to paste inline.")
        case .exceedsInputLimit:
            return GoatL10n.sourceText("Pasting this text would exceed the message character limit.")
        }
    }
}

// MARK: - Shared Unavailable View

private struct NewTaskFilesUnavailableView: View {
    @Environment(\.goatPalette) private var palette
    let navigationTitle: String
    let title: String
    let detail: String

    var body: some View {
        VStack(spacing: 8) {
            Text(title)
                .font(GoatTokens.Typography.rowTitle)
                .foregroundStyle(palette.foreground.color)
                .multilineTextAlignment(.center)
            Text(detail)
                .font(GoatTokens.Typography.body)
                .foregroundStyle(palette.foregroundMuted.color)
                .multilineTextAlignment(.center)
                .frame(maxWidth: 320)
        }
        .padding(24)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(palette.sheet.color.ignoresSafeArea())
        .navigationTitle(navigationTitle)
        #if os(iOS)
        .navigationBarTitleDisplayMode(.inline)
        #endif
    }
}
