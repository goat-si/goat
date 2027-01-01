import SwiftUI
import UniformTypeIdentifiers
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

/// The viewer's content card body (`ArtifactsBrowser.tsx:689-736`): opening, waiting, unavailable, source,
/// sandboxed web view (HTML and SVG), native chart, markdown, or source for the other kinds.
struct ArtifactContentView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.openURL) private var openURL
    let model: ArtifactViewerModel
    let connected: Bool
    let connecting: Bool

    var body: some View {
        switch model.text {
        case .loading:
            spinnerLine(GoatL10n.sourceText("Opening artifact..."))
        case .unavailable(let message) where message == nil && !connected && connecting:
            spinnerLine(GoatL10n.sourceText("Waiting for connection…"))
                .accessibilityIdentifier("artifact-text-waiting")
        case .unavailable(let message):
            VStack(alignment: .leading, spacing: 8) {
                ArtifactSourceBadge(source: .unavailable)
                Text(message ?? GoatL10n.sourceText("This version was never opened on this phone. Connect to \(model.route.machineLabel) to read it."))
                    .font(.subheadline)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
            .padding(.vertical, 8)
            .accessibilityIdentifier("artifact-unavailable")
        case .ready(let text, _):
            rendered(text)
        }
    }

    private func spinnerLine(_ label: String) -> some View {
        HStack(spacing: 8) {
            ProgressView().controlSize(.small)
            Text(label).font(.subheadline).foregroundStyle(palette.foregroundMuted.color)
        }
        .padding(.vertical, 24)
    }

    @ViewBuilder
    private func rendered(_ text: String) -> some View {
        let kind = model.artifact?.kind ?? ""
        let title = model.artifact?.title ?? ""
        if model.showSource {
            ArtifactSourceTextView(text: text, kind: kind, title: title)
        } else {
            switch model.mode {
            case .sandboxedHTML:
                LiveHtmlWebView(
                    fragment: text,
                    mode: kind == "svg" ? .svg : .liveHtml,
                    displayMode: .wide,
                    isFinal: true,
                    chromeStyle: kind == "svg" ? .card : .document,
                    title: title,
                    slotID: "artifact:" + (model.currentVersion?.versionId ?? model.route.artifactID),
                    byteLimit: LiveHtmlSecurityPolicy.maxArtifactBytes,
                    onOpenExternalURL: { openURL($0) },
                    onShowSource: { model.showSource = true }
                )
                // Another version is another page: its errors and its scroll position are its own.
                .id(model.version)
            case .chart:
                NativeChartCardView(rawJSON: text, title: title, isFinal: true)
            case .markdown:
                ThreadMarkdownRendererView(markdown: text)
                    // RN GoatBotMarkdown with no follow-up, prefill or thread (ArtifactsBrowser.tsx:726-732): cards with
                    // their own intents only; the host's buttons render disabled.
                    .environment(\.genUiHost, GenUiHostActions())
            case .mermaid:
                MermaidDiagramView(source: text, slotID: "artifact:" + (model.currentVersion?.versionId ?? model.route.artifactID))
            case .source:
                ArtifactSourceTextView(text: text, kind: kind, title: title)
            }
        }
    }
}

/// RN `ArtifactSourceText` (`ArtifactsBrowser.tsx:158-173`): language capsule, line numbers, selectable syntax-highlighted mono text.
struct ArtifactSourceTextView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.colorScheme) private var colorScheme
    let text: String
    let kind: String
    let title: String

    var body: some View {
        let languageTag = ArtifactsModel.language(kind: kind, title: title)
        VStack(alignment: .leading, spacing: 12) {
            Text(ArtifactsModel.sourceLabel(kind: kind, title: title))
                .font(.caption)
                .foregroundStyle(palette.foregroundMuted.color)
                .padding(.horizontal, 12)
                .padding(.vertical, 4)
                .background(palette.groupedCard.color)
                .clipShape(Capsule())
            // Past this size nothing is colored, so the lines are only laid out as they scroll into view.
            if text.utf8.count > SourceCodeSyntaxHighlighter.maxHighlightedBytes {
                LargeSourceTextView(text: text)
            } else {
                highlightedText(SourceSyntaxLanguage.detect(languageTag: languageTag))
            }
        }
    }

    private func highlightedText(_ language: SourceSyntaxLanguage) -> some View {
        ScrollView(.horizontal) {
            HStack(alignment: .top, spacing: 16) {
                Text(ArtifactsModel.lineNumbers(text))
                    .font(.caption.monospaced())
                    .monospacedDigit()
                    .foregroundStyle(palette.foregroundMuted.color)
                    .multilineTextAlignment(.trailing)
                    .accessibilityHidden(true)
                Text(SourceCodeSyntaxHighlighter.attributedDocument(
                    text, language: language, palette: palette, isDark: colorScheme == .dark
                ))
                    .font(.caption.monospaced())
                    .textSelection(.enabled)
                    .accessibilityIdentifier("artifact-source-text")
            }
        }
    }
}

/// A multi-format file for "Save file" (RN `saveArtifactFile`, `ArtifactsBrowser.tsx:109-118`)
/// supporting all 6 canonical formats (`html`, `markdown`, `svg`, `mermaid`, `chart_json`, `code`).
struct ArtifactExportFile: Transferable {
    let descriptor: ArtifactExportDescriptor

    init(descriptor: ArtifactExportDescriptor) {
        self.descriptor = descriptor
    }

    init(title: String, kind: String, text: String) {
        self.descriptor = ArtifactsModel.exportDescriptor(title: title, kind: kind, text: text)
    }

    static var transferRepresentation: some TransferRepresentation {
        DataRepresentation(exportedContentType: .html) { $0.descriptor.data }
            .suggestedFileName { $0.descriptor.fileName }
            .exportingCondition { $0.descriptor.format == .html }
        DataRepresentation(exportedContentType: .svg) { $0.descriptor.data }
            .suggestedFileName { $0.descriptor.fileName }
            .exportingCondition { $0.descriptor.format == .svg }
        DataRepresentation(exportedContentType: .json) { $0.descriptor.data }
            .suggestedFileName { $0.descriptor.fileName }
            .exportingCondition { $0.descriptor.format == .chartJSON }
        DataRepresentation(exportedContentType: .plainText) { $0.descriptor.data }
            .suggestedFileName { $0.descriptor.fileName }
    }
}

/// The Share, More and Versions sheets (`ArtifactsBrowser.tsx:755-810`) as native sheets with detents.
struct ArtifactViewerSheet: View {
    @FocusState private var renameFocused: Bool
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.dismiss) private var dismiss
    @Bindable var model: ArtifactViewerModel
    let sheet: ArtifactViewerModel.Sheet
    let onDeleted: () -> Void

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    var body: some View {
        NavigationStack {
            List {
                switch sheet {
                case .share: shareRows
                case .more: moreRows
                case .versions: versionRows
                case .edit: EmptyView()
                }
                if let error = model.actionError {
                    Text(error).foregroundStyle(palette.foreground.color)
                }
                if sheet == .versions, model.actionError != nil, model.connected {
                    Button(GoatL10n.string(.actionRefresh, locale: effectiveLocale)) { Task { await model.refreshAfterError() } }
                }
            }
            .navigationTitle(sheetTitle)
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                // RN `Sheet` header: title plus an xmark labelled "Close {title}" (components/ui/Sheet.tsx:51-62).
                GoatSheetCloseItem(label: GoatL10n.sourceText("Close \(sheetTitle)")) { close() }
            }
        }
        // Monochrome rows like RN's `text-foreground` actions; destructive Delete keeps its role color.
        .tint(palette.foreground.color)
        .presentationDetents([.fraction(0.5), .fraction(0.9)])
        .onDisappear {
            model.renameOpen = false
            model.confirmDelete = false
        }
    }

    private var sheetTitle: String {
        switch sheet {
        case .share: return GoatL10n.string(.actionShare, locale: effectiveLocale)
        case .more: return GoatL10n.sourceText("More")
        case .versions: return GoatL10n.sourceText("Versions")
        case .edit: return ArtifactL10n.string(.editText, locale: effectiveLocale)
        }
    }

    private func close() {
        model.sheet = nil
        dismiss()
    }

    private var readyText: String? {
        if case .ready(let text, _) = model.text { return text }
        return nil
    }

    // MARK: Share (U5-42)

    @ViewBuilder
    private var shareRows: some View {
        if let text = readyText {
            ShareLink(item: text) { Text(GoatL10n.sourceText("Share text")) }
                .accessibilityIdentifier("artifact-share-text")
            Button(GoatL10n.string(.actionCopy, locale: effectiveLocale)) { copy(text) }
                .accessibilityIdentifier("artifact-copy")
            ShareLink(
                item: ArtifactExportFile(
                    title: model.artifact?.title ?? "",
                    kind: model.artifact?.kind ?? "",
                    text: text
                ),
                preview: SharePreview(model.artifact?.title ?? GoatL10n.sourceText("Artifact"))
            ) { Text(GoatL10n.sourceText("Save file")) }
                .accessibilityIdentifier("artifact-save-file")
        }
    }

    private func copy(_ text: String) {
        _ = GoatSecurePasteboard.copy(text, sensitivity: .auto())
    }

    // MARK: More (U5-43)

    @ViewBuilder
    private var moreRows: some View {
        let busy = model.actionBusy
        if model.renameOpen {
            TextField("", text: Binding(get: { model.renameValue }, set: { model.editRename($0) }))
                .submitLabel(.done)
                .focused($renameFocused)
                .onAppear { renameFocused = true }
                .onSubmit {
                    guard model.writable, !busy else { return }
                    Task { await model.performRename() }
                }
                .accessibilityLabel(GoatL10n.sourceText("Rename"))
                .accessibilityIdentifier("artifact-rename-input")
            if model.renameError {
                Text(GoatL10n.sourceText("Enter a title of 1 to 200 characters without control characters."))
                    .foregroundStyle(palette.foreground.color)
            }
            Button(GoatL10n.string(.actionSave, locale: effectiveLocale)) { Task { await model.performRename() } }
                .disabled(!model.writable || busy)
            Button(GoatL10n.string(.actionCancel, locale: effectiveLocale)) { model.renameOpen = false }
        } else if model.confirmDelete {
            let count = model.artifact?.versionCount ?? model.versions.count
            Text(GoatL10n.format(.diagnosticsDeleteVersionsConfirm, locale: effectiveLocale, model.artifact?.title ?? "", Int64(count)))
            Button(GoatL10n.string(.actionDelete, locale: effectiveLocale), role: .destructive) {
                Task {
                    if await model.performDelete() {
                        dismiss()
                        onDeleted()
                    }
                }
            }
            .disabled(!model.writable || busy)
            Button(GoatL10n.string(.actionCancel, locale: effectiveLocale)) { model.confirmDelete = false }
        } else {
            Button(ArtifactL10n.string(.editText, locale: effectiveLocale)) { model.beginEditing() }
                .disabled(!model.canEditText)
                .accessibilityIdentifier("artifact-edit-text")
            Button(GoatL10n.sourceText("Rename")) { model.beginRename() }
                .disabled(!model.writable || busy)
            Button(model.artifact?.starred == true ? GoatL10n.sourceText("Unstar") : GoatL10n.sourceText("Star")) { Task { await model.performStar() } }
                .disabled(!model.writable || busy)
            Button(GoatL10n.string(.actionDelete, locale: effectiveLocale)) { model.confirmDelete = true }
                .disabled(!model.writable || busy || model.detailSource != .live)
        }
    }

    // MARK: Versions (U5-43)

    @ViewBuilder
    private var versionRows: some View {
        ForEach(model.versions) { version in
            HStack(spacing: 12) {
                Button("v\(version.version)") { Task { await model.selectVersion(version.version) } }
                    .buttonStyle(.borderless)
                    .monospacedDigit()
                    .accessibilityAddTraits(version.version == model.version ? .isSelected : [])
                // A page that fills the screen has no version line above it.
                if version.version == model.version {
                    Image(systemName: "checkmark").foregroundStyle(palette.icon.color).accessibilityHidden(true)
                }
                Spacer(minLength: 0)
                Button(version.pinned
                    ? GoatL10n.string(.threadsUnpin, locale: effectiveLocale)
                    : GoatL10n.string(.threadsPin, locale: effectiveLocale)) {
                    Task { await model.togglePin(version: version.version, pinned: !version.pinned) }
                }
                .buttonStyle(.borderless)
                .disabled(
                    ArtifactsModel.pinToggle(model.versions, version: version.version, connected: model.writable).disabled
                        || model.actionBusy || model.pinBusy
                )
                Button(GoatL10n.string(.genuiRestore, locale: effectiveLocale)) { Task { await model.performRestore(version: version.version) } }
                    .buttonStyle(.borderless)
                    .disabled(!model.writable || model.actionBusy)
                    .accessibilityIdentifier("artifact-restore-\(version.version)")
            }
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
        }
        if let message = model.pinMessage {
            Text(message).foregroundStyle(palette.foreground.color)
        }
    }
}
