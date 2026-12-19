import Foundation
import SwiftUI
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

/// RN `FilesUnavailable` / `ThreadFilesRouteScreen` / `AttachmentDocumentBody` unavailable copy.
public enum NewTaskFilesUnavailableCopy {
    public static let filesTitle = "Files unavailable"
    public static let noWorkspaceDetail = "This thread does not have an active workspace path."
    public static let fileTitle = "File unavailable"
    public static let invalidPathDetail = "This file path is invalid."
    public static let missingAttachmentDetail = "This draft attachment could not be found."
    public static let noPreviewTitle = "No preview for this file"
    public static let noPreviewDetail = "No app on this device can show this format."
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
            projectName: project.title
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
            return "Draft attachment · \(trimmed)"
        }
        if let localURL,
           let attributes = try? FileManager.default.attributesOfItem(atPath: localURL.path),
           let byteCount = attributes[.size] as? NSNumber,
           byteCount.int64Value > 0 {
            let formatted = ByteCountFormatter.string(fromByteCount: byteCount.int64Value, countStyle: .file)
            return "Draft attachment · \(formatted)"
        }
        return "Draft attachment"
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
           let data = try? Data(contentsOf: localURL) {
            let truncated = data.count > maxInlineTextPreviewBytes
            let slice = truncated ? data.prefix(maxInlineTextPreviewBytes) : data[...]
            if let text = String(data: slice, encoding: .utf8) {
                return .text(
                    url: localURL,
                    fileName: item.fileName,
                    subtitle: subtitle,
                    contents: text,
                    truncated: truncated
                )
            }
        }

        return .file(
            fileName: item.fileName,
            mimeType: item.mimeType,
            subtitle: subtitle,
            fileExists: fileExists
        )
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
                ProgressView("Opening files...")
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .background(palette.sheet.color.ignoresSafeArea())
                    .navigationTitle("Files")
                    #if os(iOS)
                    .navigationBarTitleDisplayMode(.inline)
                    #endif
            } else {
                NewTaskFilesUnavailableView(
                    navigationTitle: "Files",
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
                        navigationTitle: "Files",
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
                ProgressView("Opening file...")
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .background(palette.sheet.color.ignoresSafeArea())
                    .navigationTitle((trimmedPath as NSString).lastPathComponent.isEmpty ? "Files" : (trimmedPath as NSString).lastPathComponent)
                    #if os(iOS)
                    .navigationBarTitleDisplayMode(.inline)
                    #endif
            } else {
                NewTaskFilesUnavailableView(
                    navigationTitle: "Files",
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
                    navigationTitle: "Attachment",
                    title: NewTaskFilesUnavailableCopy.fileTitle,
                    detail: NewTaskFilesUnavailableCopy.missingAttachmentDetail
                )
            case .image(let url, let fileName, let subtitle):
                imageAttachmentBody(url: url, fileName: fileName, subtitle: subtitle)
            case .text(_, let fileName, let subtitle, let contents, let truncated):
                textAttachmentBody(fileName: fileName, subtitle: subtitle, contents: contents, truncated: truncated)
            case .file(let fileName, let mimeType, let subtitle, let fileExists):
                genericFileAttachmentBody(fileName: fileName, mimeType: mimeType, subtitle: subtitle, fileExists: fileExists)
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
            Text("Image unavailable")
                .font(GoatTokens.Typography.rowTitle)
                .foregroundStyle(palette.foreground.color)
        }
        .frame(maxWidth: .infinity)
        .padding(.vertical, 36)
        .background(palette.groupedCard.color)
        .clipShape(RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous))
    }

    private func textAttachmentBody(
        fileName: String,
        subtitle: String,
        contents: String,
        truncated: Bool
    ) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            if truncated {
                VStack(alignment: .leading, spacing: 2) {
                    Text("Partial file")
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(palette.foreground.color)
                    Text("Preview limited to the first 1 MB.")
                        .font(.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
                .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
                .padding(.vertical, 10)
            }
            ScrollView {
                Text(contents)
                    .font(GoatTokens.Typography.mono)
                    .foregroundStyle(palette.foreground.color)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .textSelection(.enabled)
                    .padding(GoatTokens.Layout.screenHorizontalPadding)
            }
        }
        .background(palette.sheet.color.ignoresSafeArea())
        .navigationTitle(fileName)
        #if os(iOS)
        .navigationBarTitleDisplayMode(.inline)
        #endif
        .toolbar { attachmentToolbar(title: fileName, subtitle: subtitle) }
    }

    private func genericFileAttachmentBody(
        fileName: String,
        mimeType: String,
        subtitle: String,
        fileExists: Bool
    ) -> some View {
        VStack(spacing: 16) {
            attachmentMetadataCard(fileName: fileName, subtitle: subtitle, symbolName: "doc")
            VStack(spacing: 6) {
                Text(fileExists ? NewTaskFilesUnavailableCopy.noPreviewTitle : NewTaskFilesUnavailableCopy.fileTitle)
                    .font(GoatTokens.Typography.rowTitle)
                    .foregroundStyle(palette.foreground.color)
                Text(
                    fileExists
                        ? (mimeType.isEmpty ? NewTaskFilesUnavailableCopy.noPreviewDetail : "\(mimeType) · \(NewTaskFilesUnavailableCopy.noPreviewDetail)")
                        : "The local attachment file could not be opened."
                )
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
                    Label("Remove from draft", systemImage: "trash")
                }
            } label: {
                Image(systemName: "ellipsis.circle")
                    .foregroundStyle(palette.foreground.color)
            }
            .accessibilityLabel("File actions")
        }
    }

    private func removeFromDraft() {
        if let draftId = flow.activeDraftId {
            flow.store.update(draftId) { record in
                record.attachments.removeAll { $0.id == attachmentId }
            }
        }
        if let onBack {
            onBack()
        } else {
            dismiss()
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
