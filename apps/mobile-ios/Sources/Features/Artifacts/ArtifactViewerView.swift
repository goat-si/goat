import SwiftUI
import UniformTypeIdentifiers
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

/// Transferable file representation enabling native iOS/macOS Save-to-Files & Share Sheet export
/// with sanitized filename and artifact kind extension (mirrors RN `saveArtifactFile`).
public struct GoatArtifactExportFile: Transferable, Sendable {
    public let filename: String
    public let content: String

    public init(artifact: GoatArtifactRecord) {
        self.filename = artifact.sanitizedExportFilename
        self.content = artifact.resolvedContent
    }

    public static var transferRepresentation: some TransferRepresentation {
        DataRepresentation(exportedContentType: .plainText) { file in
            Data(file.content.utf8)
        }
        .suggestedFileName { $0.filename }
    }
}

/// Full versioned Artifact Viewer with segmented Preview/Source control, version history menu,
/// copy/share/export/rename/star/delete actions, optimistic conflict recovery, and pluggable preview builder.
///
/// Rich renderers from `Wave 10E-iOS` (`LiveHtmlWebView`, `NativeChartCardView`, `MermaidDiagramView`)
/// plug straight into `previewBuilder`.
public struct ArtifactViewerView<PreviewContent: View>: View {
    @Environment(\.goatPalette) private var palette
    @Bindable public var viewModel: ArtifactsViewModel
    public let onBack: (() -> Void)?
    public let previewBuilder: (GoatArtifactRecord) -> PreviewContent

    @State private var isRenameSheetPresented: Bool = false
    @State private var renameDraft: String = ""
    @State private var renameValidationError: String?
    @State private var didCopyContent: Bool = false

    public init(
        viewModel: ArtifactsViewModel,
        onBack: (() -> Void)? = nil,
        @ViewBuilder previewBuilder: @escaping (GoatArtifactRecord) -> PreviewContent
    ) {
        self.viewModel = viewModel
        self.onBack = onBack
        self.previewBuilder = previewBuilder
    }

    public var body: some View {
        VStack(spacing: 0) {
            if let artifact = viewModel.selectedArtifact {
                viewerHeader(for: artifact)
                Divider().overlay(palette.hairlineColor)

                ScrollView {
                    VStack(alignment: .leading, spacing: 14) {
                        segmentedDisplayBar

                        if let detailError = viewModel.viewerErrorMessage, !artifact.resolvedContent.isEmpty {
                            detailRefreshFailureBanner(message: detailError, artifact: artifact)
                        }

                        if let conflict = viewModel.activeConflict, conflict.id == artifact.id {
                            conflictRecoveryBanner(conflict)
                        }

                        if let error = viewModel.actionErrorMessage,
                           error != viewModel.activeConflict?.message {
                            actionErrorBanner(error)
                        } else if viewModel.activeConflict == nil,
                                  let banner = viewModel.statusBannerMessage {
                            statusBanner(banner)
                        }

                        if !artifact.isViewingLatest {
                            olderVersionNotice(for: artifact)
                        }

                        viewerCanvas(for: artifact)
                    }
                    .padding(GoatTokens.Layout.screenHorizontalPadding)
                }

                Divider().overlay(palette.hairlineColor)
                actionToolbar(for: artifact)
            } else {
                GoatEmptyStateView(
                    symbolName: "doc.text",
                    title: "No artifact selected",
                    subtitle: "Choose an artifact from the browser to inspect its versions and content.",
                    actionTitle: onBack == nil ? nil : "Back",
                    onAction: onBack
                )
            }
        }
        .background(palette.screen.color)
        .onChange(of: viewModel.selectedArtifact?.id) { _, _ in
            didCopyContent = false
        }
        .onChange(of: viewModel.selectedArtifact?.version) { _, _ in
            didCopyContent = false
        }
        .confirmationDialog(
            "Delete artifact?",
            isPresented: Binding(
                get: { viewModel.pendingDeleteArtifact != nil },
                set: { isPresented in
                    if !isPresented {
                        viewModel.cancelDelete()
                    }
                }
            ),
            titleVisibility: .visible
        ) {
            Button("Delete", role: .destructive) {
                // Synchronously capture staged target before dialog dismissal invokes cancelDelete().
                guard let captured = viewModel.takePendingDeleteForConfirmation() else { return }
                Task {
                    let deleted = await viewModel.confirmDelete(captured: captured)
                    if deleted, viewModel.selectedArtifact == nil {
                        onBack?()
                    }
                }
            }
            Button("Cancel", role: .cancel) {
                viewModel.cancelDelete()
            }
        } message: {
            if let target = viewModel.pendingDeleteArtifact {
                Text("Delete \"\(target.title)\" (v\(target.latestVersion)) and its \(target.versionCount) version(s)?")
            }
        }
        .sheet(isPresented: $isRenameSheetPresented) {
            renameSheet
                .environment(\.goatPalette, palette)
        }
    }

    // MARK: - Header & Version History Menu

    private func viewerHeader(for artifact: GoatArtifactRecord) -> some View {
        HStack(spacing: 10) {
            if let onBack {
                Button(action: onBack) {
                    Image(systemName: "chevron.left")
                        .font(.system(size: GoatTokens.Layout.headerIconSize, weight: .semibold))
                        .foregroundStyle(palette.icon.color)
                        .goatMinTouchTarget()
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Back to artifacts")
            }

            VStack(alignment: .leading, spacing: 2) {
                Text(artifact.title)
                    .font(GoatTokens.Typography.rowTitle)
                    .fontWeight(.semibold)
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(1)

                Text("\(artifact.kind.displayLabel) · v\(artifact.version) of \(artifact.versionCount) · \(artifact.machineName)")
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .lineLimit(1)
                    .goatTabularDigits()
            }

            Spacer(minLength: 8)

            versionHistoryMenu(for: artifact)
        }
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .frame(minHeight: GoatTokens.Layout.workspaceHeaderHeight)
        .padding(.vertical, 6)
        .background(palette.screen.color)
    }

    private func versionHistoryMenu(for artifact: GoatArtifactRecord) -> some View {
        Menu {
            let versions = artifact.sortedVersions
            if versions.isEmpty {
                Button {
                } label: {
                    Label("v\(artifact.version) (Current)", systemImage: "checkmark")
                }
            } else {
                Section("Versions") {
                    ForEach(versions) { entry in
                        Button {
                            Task { await viewModel.selectVersion(entry.version) }
                        } label: {
                            let isCurrent = entry.version == artifact.version
                            let pinSuffix = entry.isPinned ? " · Pinned" : ""
                            let label = "v\(entry.version) · \(entry.changeSummary)\(pinSuffix)"
                            if isCurrent {
                                Label(label, systemImage: "checkmark")
                            } else {
                                Text(label)
                            }
                        }
                    }
                }

                if let active = artifact.activeVersionRecord {
                    Section("Version v\(active.version)") {
                        Button {
                            Task { await viewModel.togglePin(forVersion: active.version) }
                        } label: {
                            Label(
                                active.isPinned ? "Unpin v\(active.version)" : "Pin v\(active.version)",
                                systemImage: active.isPinned ? "pin.slash" : "pin"
                            )
                        }
                        .disabled(!viewModel.canMutateSelectedArtifact)

                        if !artifact.isViewingLatest {
                            Button {
                                Task { await viewModel.restoreSelectedVersion() }
                            } label: {
                                Label("Restore v\(active.version) as Latest", systemImage: "arrow.uturn.backward")
                            }
                            .disabled(!viewModel.canMutateSelectedArtifact)
                        }
                    }
                }
            }

            Section("Artifact") {
                Button {
                    Task { await viewModel.toggleStarredSelectedArtifact() }
                } label: {
                    Label(
                        artifact.isStarred ? "Unstar" : "Star",
                        systemImage: artifact.isStarred ? "star.slash" : "star"
                    )
                }
                .disabled(!viewModel.canMutateSelectedArtifact)
            }
        } label: {
            HStack(spacing: 4) {
                if artifact.activeVersionRecord?.isPinned == true {
                    Image(systemName: "pin.fill")
                        .font(.system(size: 11, weight: .medium))
                        .foregroundStyle(palette.iconMuted.color)
                }
                Text("v\(artifact.version)")
                    .font(GoatTokens.Typography.pill)
                    .foregroundStyle(palette.foreground.color)
                    .goatTabularDigits()
                Image(systemName: "chevron.down")
                    .font(.system(size: 10, weight: .semibold))
                    .foregroundStyle(palette.iconMuted.color)
            }
            .padding(.horizontal, 10)
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            .background(palette.groupedCard.color)
            .clipShape(Capsule())
            .overlay(
                Capsule()
                    .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
            )
            .contentShape(Capsule())
        }
        .menuStyle(.button)
        .buttonStyle(.plain)
        .menuIndicator(.hidden)
        .accessibilityLabel("Version history, viewing version \(artifact.version)")
    }

    // MARK: - Segmented Preview / Source Bar (PHIL-05, >=44pt per individual segment)

    private var segmentedDisplayBar: some View {
        HStack(spacing: 4) {
            ForEach(GoatArtifactViewerTab.allCases) { tab in
                let isSelected = viewModel.viewerTab == tab
                Button {
                    viewModel.viewerTab = tab
                } label: {
                    Text(tab.title)
                        .font(GoatTokens.Typography.pill)
                        .fontWeight(isSelected ? .semibold : .medium)
                        .foregroundStyle(
                            isSelected ? palette.primaryForeground.color : palette.foregroundMuted.color
                        )
                        .frame(maxWidth: .infinity)
                        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                        .background(isSelected ? palette.primary.color : Color.clear)
                        .clipShape(RoundedRectangle(cornerRadius: 9, style: .continuous))
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("\(tab.title) view")
                .accessibilityAddTraits(isSelected ? .isSelected : [])
            }
        }
        .padding(3)
        .background(palette.recessedTray.color)
        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
    }

    // MARK: - Banners & Older Version Notice

    private func detailRefreshFailureBanner(
        message: String,
        artifact: GoatArtifactRecord
    ) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .top, spacing: 8) {
                Image(systemName: "wifi.slash")
                    .font(.system(size: 14, weight: .semibold))
                    .foregroundStyle(palette.warning.color)
                VStack(alignment: .leading, spacing: 2) {
                    Text("Showing cached copy")
                        .font(GoatTokens.Typography.pill)
                        .fontWeight(.semibold)
                        .foregroundStyle(palette.foreground.color)
                    Text(message)
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
            }
            GoatSecondaryButton("Retry live fetch", isDisabled: viewModel.isLoadingArtifactDetail) {
                Task { await viewModel.selectVersion(artifact.version) }
            }
        }
        .padding(GoatTokens.Layout.cardPadding)
        .frame(maxWidth: .infinity, alignment: .leading)
        .goatCardStyle(palette)
    }

    private func conflictRecoveryBanner(_ conflict: GoatArtifactConflict) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(alignment: .top, spacing: 8) {
                Image(systemName: "exclamationmark.triangle")
                    .font(.system(size: 15, weight: .semibold))
                    .foregroundStyle(palette.warning.color)
                VStack(alignment: .leading, spacing: 2) {
                    Text("Version conflict (v\(conflict.expectedVersion) → v\(conflict.actualVersion))")
                        .font(GoatTokens.Typography.pill)
                        .fontWeight(.semibold)
                        .foregroundStyle(palette.foreground.color)
                        .goatTabularDigits()
                    Text(conflict.message)
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
            }
            HStack(spacing: 8) {
                let primaryTitle = conflict.operation == .delete
                    ? "Review v\(conflict.actualVersion) to delete"
                    : "Retry with v\(conflict.actualVersion)"
                GoatPrimaryButton(primaryTitle, isDisabled: viewModel.isMutating) {
                    Task { await viewModel.retryConflictWithLatestVersion() }
                }
                GoatSecondaryButton("Reload latest", isDisabled: viewModel.isMutating) {
                    Task { await viewModel.reloadAfterConflict() }
                }
            }
        }
        .padding(GoatTokens.Layout.cardPadding)
        .frame(maxWidth: .infinity, alignment: .leading)
        .goatCardStyle(palette)
    }

    private func actionErrorBanner(_ message: String) -> some View {
        HStack(spacing: 8) {
            Image(systemName: "exclamationmark.triangle")
                .font(.system(size: 14, weight: .semibold))
                .foregroundStyle(palette.danger.color)
            Text(message)
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foreground.color)
            Spacer(minLength: 4)
            Button {
                viewModel.dismissActionError()
            } label: {
                Image(systemName: "xmark")
                    .font(.system(size: 12, weight: .semibold))
                    .foregroundStyle(palette.iconMuted.color)
                    .goatMinTouchTarget()
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Dismiss error")
        }
        .padding(.leading, 12)
        .padding(.trailing, 4)
        .padding(.vertical, 4)
        .goatCardStyle(palette)
    }

    private func statusBanner(_ message: String) -> some View {
        HStack(spacing: 8) {
            Image(systemName: "checkmark")
                .font(.system(size: 13, weight: .semibold))
                .foregroundStyle(palette.icon.color)
            Text(message)
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foreground.color)
            Spacer(minLength: 4)
            Button {
                viewModel.dismissStatusBanner()
            } label: {
                Image(systemName: "xmark")
                    .font(.system(size: 12, weight: .semibold))
                    .foregroundStyle(palette.iconMuted.color)
                    .goatMinTouchTarget()
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Dismiss status")
        }
        .padding(.leading, 12)
        .padding(.trailing, 4)
        .padding(.vertical, 4)
        .background(palette.groupedCard.color)
        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
    }

    private func olderVersionNotice(for artifact: GoatArtifactRecord) -> some View {
        HStack(spacing: 10) {
            VStack(alignment: .leading, spacing: 2) {
                Text("Viewing v\(artifact.version)")
                    .font(GoatTokens.Typography.pill)
                    .foregroundStyle(palette.foreground.color)
                    .goatTabularDigits()
                Text("Latest version is v\(artifact.latestVersion).")
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .goatTabularDigits()
            }
            Spacer(minLength: 8)
            GoatSecondaryButton("Restore", isDisabled: !viewModel.canMutateSelectedArtifact) {
                Task { await viewModel.restoreSelectedVersion() }
            }
        }
        .padding(GoatTokens.Layout.cardPadding)
        .background(palette.groupedCard.color)
        .clipShape(RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
    }

    // MARK: - Main Content Canvas (PHIL-01 Single Raised Surface)

    @ViewBuilder
    private func viewerCanvas(for artifact: GoatArtifactRecord) -> some View {
        if let error = viewModel.viewerErrorMessage, artifact.resolvedContent.isEmpty {
            GoatErrorStateView(
                title: "Could not open version",
                message: error,
                retryTitle: "Retry",
                onRetry: {
                    Task { await viewModel.selectVersion(artifact.version) }
                }
            )
            .goatCardStyle(palette, radius: GoatTokens.Radius.pairingCard)
        } else if viewModel.isLoadingArtifactDetail, artifact.resolvedContent.isEmpty {
            HStack(spacing: 10) {
                ProgressView().tint(palette.primary.color)
                Text("Opening artifact…")
                    .font(GoatTokens.Typography.body)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
            .padding(24)
            .frame(maxWidth: .infinity, alignment: .leading)
            .goatCardStyle(palette, radius: GoatTokens.Radius.pairingCard)
        } else {
            Group {
                switch viewModel.viewerTab {
                case .preview:
                    previewBuilder(artifact)
                case .source:
                    ArtifactSourceCodeView(artifact: artifact)
                }
            }
            .padding(16)
            .frame(maxWidth: .infinity, alignment: .leading)
            .goatCardStyle(palette, radius: GoatTokens.Radius.pairingCard)
        }
    }

    // MARK: - Bottom Action Toolbar (PHIL-05 Single Grammar, >=44pt Targets)

    private func actionToolbar(for artifact: GoatArtifactRecord) -> some View {
        HStack(spacing: 6) {
            toolbarButton(
                title: didCopyContent ? "Copied" : "Copy",
                systemImage: didCopyContent ? "checkmark" : "doc.on.doc",
                isDestructive: false
            ) {
                copyToClipboard(artifact.resolvedContent)
                didCopyContent = true
            }

            ShareLink(
                item: GoatArtifactExportFile(artifact: artifact),
                preview: SharePreview(artifact.sanitizedExportFilename)
            ) {
                VStack(spacing: 4) {
                    Image(systemName: "square.and.arrow.up")
                        .font(.system(size: 16, weight: .medium))
                        .frame(height: 20)
                    Text("Share")
                        .font(GoatTokens.Typography.badge)
                }
                .foregroundStyle(palette.foreground.color)
                .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Share or save artifact file")

            toolbarButton(
                title: "Rename",
                systemImage: "pencil",
                isDestructive: false,
                isDisabled: !viewModel.canMutateSelectedArtifact
            ) {
                renameDraft = artifact.title
                renameValidationError = nil
                isRenameSheetPresented = true
            }

            toolbarButton(
                title: "Delete",
                systemImage: "trash",
                isDestructive: true,
                isDisabled: !viewModel.canMutateSelectedArtifact
            ) {
                viewModel.requestDelete(artifact)
            }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
        .background(palette.screen.color)
    }

    private func toolbarButton(
        title: String,
        systemImage: String,
        isDestructive: Bool,
        isDisabled: Bool = false,
        action: @escaping () -> Void
    ) -> some View {
        Button(action: action) {
            VStack(spacing: 4) {
                Image(systemName: systemImage)
                    .font(.system(size: 16, weight: .medium))
                    .frame(height: 20)
                Text(title)
                    .font(GoatTokens.Typography.badge)
            }
            .foregroundStyle(isDestructive ? palette.danger.color : palette.foreground.color)
            .opacity(isDisabled ? 0.45 : 1.0)
            .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(isDisabled)
        .accessibilityLabel(title)
    }

    // MARK: - Rename Sheet (UX-STATE-01: preserves input and displays error on failure)

    private var renameSheet: some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack {
                Text("Rename Artifact")
                    .font(GoatTokens.Typography.headerTitle)
                    .foregroundStyle(palette.foreground.color)
                Spacer()
                Button {
                    isRenameSheetPresented = false
                } label: {
                    Image(systemName: "xmark")
                        .font(.system(size: 14, weight: .semibold))
                        .foregroundStyle(palette.iconMuted.color)
                        .goatMinTouchTarget()
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Close rename dialog")
            }

            TextField("Artifact title", text: $renameDraft)
                .font(GoatTokens.Typography.body)
                .foregroundStyle(palette.foreground.color)
                .textFieldStyle(.plain)
                .padding(12)
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                .background(palette.card.color)
                .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                .overlay(
                    RoundedRectangle(cornerRadius: 12, style: .continuous)
                        .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                )
                .onChange(of: renameDraft) { _, _ in
                    renameValidationError = nil
                }

            if let renameValidationError {
                Text(renameValidationError)
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.danger.color)
            }

            HStack(spacing: 10) {
                GoatSecondaryButton("Cancel", isFullWidth: true) {
                    isRenameSheetPresented = false
                }
                GoatPrimaryButton("Save", isFullWidth: true, isDisabled: viewModel.isMutating) {
                    guard let valid = GoatArtifactTitleValidation.validatedTitle(from: renameDraft) else {
                        renameValidationError = GoatArtifactTitleValidation.validationErrorMessage
                        return
                    }
                    Task {
                        let ok = await viewModel.renameSelectedArtifact(to: valid)
                        if ok {
                            isRenameSheetPresented = false
                        } else {
                            // Keep the sheet open with user draft intact and surface the exact error.
                            renameValidationError = viewModel.actionErrorMessage ?? "Could not rename artifact."
                        }
                    }
                }
            }

            Spacer(minLength: 0)
        }
        .padding(GoatTokens.Layout.screenHorizontalPadding)
        .background(palette.screen.color)
        .presentationDetents([.height(260)])
    }

    private func copyToClipboard(_ value: String) {
        #if canImport(UIKit)
        UIPasteboard.general.string = value
        #elseif canImport(AppKit)
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(value, forType: .string)
        #endif
    }
}

public extension ArtifactViewerView where PreviewContent == DefaultArtifactPreviewView {
    init(
        viewModel: ArtifactsViewModel,
        onBack: (() -> Void)? = nil
    ) {
        self.init(viewModel: viewModel, onBack: onBack) { record in
            DefaultArtifactPreviewView(artifact: record)
        }
    }
}

public extension ArtifactViewerView where PreviewContent == AnyView {
    /// Type-erased convenience initializer for dynamic renderer injection (`Wave 10E-iOS`).
    init(
        viewModel: ArtifactsViewModel,
        onBack: (() -> Void)? = nil,
        anyPreviewBuilder: @escaping (GoatArtifactRecord) -> AnyView
    ) {
        self.init(viewModel: viewModel, onBack: onBack, previewBuilder: anyPreviewBuilder)
    }
}

/// Built-in native preview fallback when no specialized `Wave 10E-iOS` renderer closure is injected.
public struct DefaultArtifactPreviewView: View {
    @Environment(\.goatPalette) private var palette
    public let artifact: GoatArtifactRecord

    public init(artifact: GoatArtifactRecord) {
        self.artifact = artifact
    }

    public var body: some View {
        switch artifact.kind {
        case .markdown:
            ThreadMarkdownRendererView(markdown: artifact.resolvedContent)
        case .code:
            ArtifactSourceCodeView(artifact: artifact)
        case .html, .svg, .chartJson, .mermaid:
            VStack(alignment: .leading, spacing: 12) {
                HStack(spacing: 8) {
                    Image(systemName: artifact.kind.sfSymbol)
                        .font(.system(size: 14, weight: .medium))
                        .foregroundStyle(palette.iconMuted.color)
                    Text("\(artifact.kind.displayLabel) Preview")
                        .font(GoatTokens.Typography.pill)
                        .foregroundStyle(palette.foregroundMuted.color)
                }

                ArtifactSourceCodeView(artifact: artifact)
            }
        }
    }
}

/// Monospaced, line-numbered source inspector synced with RN `ArtifactSourceText`.
public struct ArtifactSourceCodeView: View {
    @Environment(\.goatPalette) private var palette
    public let artifact: GoatArtifactRecord

    public init(artifact: GoatArtifactRecord) {
        self.artifact = artifact
    }

    public var body: some View {
        let lines = artifact.resolvedContent.components(separatedBy: "\n")
        let lineNumbers = (1...max(1, lines.count)).map(String.init).joined(separator: "\n")
        let language = artifact.kind.sourceLanguage(forTitle: artifact.title)

        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 8) {
                Text(language)
                    .font(GoatTokens.Typography.badge)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .padding(.horizontal, 10)
                    .padding(.vertical, 4)
                    .background(palette.groupedCard.color)
                    .clipShape(Capsule())

                Text("\(lines.count) lines")
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .goatTabularDigits()
            }

            ScrollView(.horizontal, showsIndicators: false) {
                HStack(alignment: .top, spacing: 12) {
                    Text(lineNumbers)
                        .font(GoatTokens.Typography.mono)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .multilineTextAlignment(.trailing)
                        .goatTabularDigits()
                        .accessibilityHidden(true)

                    Text(artifact.resolvedContent)
                        .font(GoatTokens.Typography.mono)
                        .foregroundStyle(palette.foreground.color)
                        .textSelection(.enabled)
                        .fixedSize(horizontal: true, vertical: false)
                }
                .padding(.vertical, 4)
            }
        }
    }
}
