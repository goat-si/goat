import Observation
import QuickLook
import SwiftUI

/// Quick Look and the share sheet for a file that was downloaded to this phone. Both work on a copy with the file's own
/// name, because the download is named by the cache and must not change.
@Observable @MainActor
final class FileDocumentActions {
    let source: FileMediaActionsSource
    private let platform: FileMediaActionsPlatform
    private let locate: @MainActor () async throws -> URL
    private(set) var isPreparing = false
    var alert: UserVisibleAlert?
    /// The file Quick Look shows. Closing Quick Look sets it to nil, and then its copy is removed.
    var previewURL: URL? {
        didSet { if previewURL == nil { staged?.remove(); staged = nil } }
    }
    @ObservationIgnored private var staged: StagedPDF?
    @ObservationIgnored private var task: Task<Void, Never>?

    init(source: FileMediaActionsSource, platform: FileMediaActionsPlatform, locate: @escaping @MainActor () async throws -> URL) {
        self.source = source
        self.platform = platform
        self.locate = locate
    }

    func startQuickLook() { start { await $0.quickLook() } }
    func startShare() { start { await $0.share() } }

    /// Stops a download when its screen goes away. Quick Look and the share sheet stand in front of the screen, so an open
    /// one is left alone.
    func cancelPending() {
        guard previewURL == nil else { return }
        task?.cancel()
    }

    private func start(_ action: @escaping (FileDocumentActions) async -> Void) {
        guard !isPreparing else { return }
        task = Task { await action(self) }
    }

    func quickLook() async {
        await prepare { copy in
            self.staged = copy
            self.previewURL = copy.file
        }
    }

    func share() async {
        await prepare { copy in
            defer { copy.remove() }
            try await self.platform.shareFile(copy.file, self.source)
        }
    }

    private func prepare(_ use: (StagedPDF) async throws -> Void) async {
        guard !isPreparing else { return }
        isPreparing = true
        defer { isPreparing = false }
        do {
            let copy = try await StagedPDF.prepare(url: try await locate(), name: source.name, fixture: false)
            guard !Task.isCancelled else { return copy.remove() }
            try await use(copy)
        } catch is CancellationError {
            return
        } catch {
            guard !Task.isCancelled else { return }
            alert = UserVisibleAlert(
                title: FilesL10n.text("Could not open file", ko: "파일을 열 수 없음"), message: error.localizedDescription
            )
        }
    }
}

/// A file GOAT cannot draw: its name, why there is no text, and the two ways to use it.
struct FileDocumentView: View {
    @Environment(\.goatPalette) private var palette
    let path: String
    let document: FileDocumentActions
    let locale: Locale

    var body: some View {
        VStack(spacing: 8) {
            GoatFileEntryGlyph(path: path, kind: .file, size: 40, renderingMode: .brand)
                .padding(.bottom, 8)
            Text(document.source.name)
                .font(GoatTokens.Typography.sectionTitle)
                .foregroundStyle(palette.foreground.color)
                .lineLimit(2)
                .truncationMode(.middle)
            Text(FilesL10n.text("This file can't be shown as text.", ko: "텍스트로 표시할 수 없는 파일이에요.", locale))
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foregroundMuted.color)
            VStack(spacing: 10) {
                GoatPrimaryButton(
                    FilesL10n.text("Quick Look", ko: "훑어보기", locale), systemImage: "eye", isFullWidth: true,
                    isDisabled: document.isPreparing, action: document.startQuickLook
                )
                GoatSecondaryButton(
                    FilesL10n.text("Save or share", ko: "저장 또는 공유", locale), systemImage: "square.and.arrow.up", isFullWidth: true,
                    isDisabled: document.isPreparing, action: document.startShare
                )
            }
            .frame(maxWidth: 280)
            .padding(.top, 16)
        }
        .multilineTextAlignment(.center)
        .padding(.horizontal, 32)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}

extension View {
    func fileDocumentPresenter(_ document: FileDocumentActions) -> some View {
        modifier(FileDocumentPresenter(document: document))
    }
}

private struct FileDocumentPresenter: ViewModifier {
    @Bindable var document: FileDocumentActions

    func body(content: Content) -> some View {
        content
            .quickLookPreview($document.previewURL)
            .attachmentAlert($document.alert)
            .onDisappear { document.cancelPending() }
    }
}
