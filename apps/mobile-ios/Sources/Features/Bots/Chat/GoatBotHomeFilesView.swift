import SwiftUI
#if canImport(UIKit)
import UIKit
#endif

/// Bot Home Files / Library panel matching RN `MobileBotLibrary.tsx`:
/// search input, All / Media / Files segmented filter, Today / This week / Older date grouping,
/// real file sizes & type icons, pagination, and tap-to-preview sheet.
struct GoatBotHomeFilesView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Bindable var viewModel: GoatBotFullViewModel
    @State private var limit = GoatBotFilesFormatting.pageSize

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    private var isKorean: Bool {
        GoatBotHomeL10n.isKorean(effectiveLocale)
    }

    private var botName: String {
        viewModel.bot?.name ?? "GOAT Bot"
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            if viewModel.bot?.isConnected != true {
                Text(isKorean
                    ? "\(botName)이(가) 오프라인이라 파일을 볼 수 없습니다."
                    : "Files are unavailable while \(botName) is offline.")
                    .font(.subheadline)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .padding(.vertical, 8)
            } else if !viewModel.botFilesSupported {
                Text(isKorean
                    ? "파일 기능은 최신 GOAT 서버가 필요합니다."
                    : "Files need a newer GOAT server.")
                    .font(.subheadline)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .padding(.vertical, 8)
            } else {
                switch viewModel.botFilesPhase {
                case .idle, .loading:
                    HStack(spacing: 8) {
                        ProgressView()
                            .controlSize(.small)
                        Text(isKorean ? "파일 불러오는 중…" : "Loading files…")
                            .font(.subheadline)
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                    .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
                case .failed:
                    VStack(alignment: .leading, spacing: 8) {
                        Text(viewModel.botFilesError ?? (isKorean ? "파일을 불러오지 못했습니다." : "Couldn't load files."))
                            .font(.subheadline)
                            .foregroundStyle(palette.danger.color)
                        Button {
                            Task { await viewModel.loadBotFiles(force: true) }
                        } label: {
                            Text(GoatBotChatCopy.localizedTryAgain(locale: effectiveLocale))
                                .font(.subheadline.weight(.medium))
                                .foregroundStyle(palette.foreground.color)
                                .padding(.horizontal, 14)
                                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                                .background(palette.recessedTray.color, in: Capsule())
                        }
                        .buttonStyle(.plain)
                    }
                case .loaded:
                    loadedBody
                }
            }
        }
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .padding(.top, 8)
    }

    @ViewBuilder
    private var loadedBody: some View {
        if viewModel.botFiles.isEmpty {
            VStack(alignment: .leading, spacing: 6) {
                Text(isKorean ? "아직 파일이 없습니다" : "No files yet")
                    .font(.subheadline.weight(.medium))
                    .foregroundStyle(palette.foreground.color)
                Text(isKorean
                    ? "\(botName)이(가) 저장한 파일이 여기에 표시됩니다."
                    : "Files \(botName) saves will appear here.")
                    .font(.subheadline)
                    .foregroundStyle(palette.foregroundMuted.color)
                Text(scopeCopy)
                    .font(.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .padding(.top, 4)
            }
            .padding(GoatTokens.Layout.screenHorizontalPadding)
            .frame(maxWidth: .infinity, alignment: .leading)
            .goatBotHomeCard(palette)
        } else {
            searchBar
            filterRow
            Text(scopeCopy)
                .font(.caption)
                .foregroundStyle(palette.foregroundMuted.color)
            if viewModel.botFilesTruncated {
                Text(isKorean
                    ? "최신 파일 \(viewModel.botFiles.count)개만 표시됩니다."
                    : "Showing the newest \(viewModel.botFiles.count) files only. Older files aren't listed.")
                    .font(.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
            let matching = viewModel.filteredBotFiles
            if matching.isEmpty {
                let query = viewModel.botFilesSearchQuery.trimmingCharacters(in: .whitespacesAndNewlines)
                Text(query.isEmpty
                    ? (isKorean ? "이 유형의 파일이 아직 없습니다." : "No files of this kind yet.")
                    : (isKorean ? "“\(query)”와 일치하는 파일이 없습니다." : "No files match “\(query)”."))
                    .font(.subheadline)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .padding(.vertical, 8)
            } else {
                let grouped = GoatBotFilesFormatting.groupByPeriod(matching, now: viewModel.currentDate, limit: limit)
                VStack(alignment: .leading, spacing: 10) {
                    ForEach(grouped.groups) { group in
                        VStack(alignment: .leading, spacing: 0) {
                            Text(group.period.label(locale: effectiveLocale))
                                .font(.footnote.weight(.medium))
                                .foregroundStyle(palette.foregroundMuted.color)
                                .padding(.horizontal, 4)
                                .padding(.bottom, 6)
                                .accessibilityAddTraits(.isHeader)
                            VStack(spacing: 0) {
                                ForEach(Array(group.files.enumerated()), id: \.element.id) { index, file in
                                    if index > 0 {
                                        Rectangle()
                                            .fill(palette.hairlineColor)
                                            .frame(height: GoatTokens.Layout.hairlineWidth)
                                            .accessibilityHidden(true)
                                    }
                                    fileRow(file)
                                }
                            }
                            .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
                            .padding(.vertical, 4)
                            .goatBotHomeCard(palette)
                        }
                    }
                    if grouped.hiddenCount > 0 {
                        Button {
                            limit += GoatBotFilesFormatting.pageSize
                        } label: {
                            Text(isKorean ? "더 보기 (\(grouped.hiddenCount))" : "Show more (\(grouped.hiddenCount))")
                                .font(.subheadline.weight(.medium))
                                .foregroundStyle(palette.foreground.color)
                                .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget)
                                .background(palette.groupedCard.color, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                                .overlay(
                                    RoundedRectangle(cornerRadius: 12, style: .continuous)
                                        .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth)
                                )
                        }
                        .buttonStyle(.plain)
                    }
                }
            }
        }
    }

    private var scopeCopy: String {
        isKorean
            ? "이 컴퓨터의 모든 봇이 저장한 파일입니다."
            : "Files every bot saved on this computer. They aren't kept apart per bot."
    }

    private var searchBar: some View {
        HStack(spacing: 8) {
            Image(systemName: "magnifyingglass")
                .font(.system(size: 14, weight: .medium))
                .foregroundStyle(palette.iconMuted.color)
                .accessibilityHidden(true)
            TextField(
                isKorean ? "파일 검색" : "Search files",
                text: Binding(
                    get: { viewModel.botFilesSearchQuery },
                    set: {
                        viewModel.botFilesSearchQuery = $0
                        limit = GoatBotFilesFormatting.pageSize
                    }
                )
            )
            .textFieldStyle(.plain)
            .font(.subheadline)
            .foregroundStyle(palette.foreground.color)
            if !viewModel.botFilesSearchQuery.isEmpty {
                Button {
                    viewModel.botFilesSearchQuery = ""
                    limit = GoatBotFilesFormatting.pageSize
                } label: {
                    Image(systemName: "xmark.circle.fill")
                        .font(.system(size: 14))
                        .foregroundStyle(palette.iconMuted.color)
                }
                .buttonStyle(.plain)
                .accessibilityLabel(isKorean ? "검색 지우기" : "Clear search")
            }
        }
        .padding(.horizontal, 12)
        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
        .background(palette.groupedCard.color, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth)
        )
    }

    private var filterRow: some View {
        HStack(spacing: 6) {
            ForEach(GoatBotFilesFilter.allCases, id: \.self) { pill in
                let selected = viewModel.botFilesFilter == pill
                Button {
                    viewModel.botFilesFilter = pill
                    limit = GoatBotFilesFormatting.pageSize
                } label: {
                    HStack(spacing: 5) {
                        Image(systemName: pill.symbolName)
                            .font(.system(size: 12, weight: .medium))
                            .accessibilityHidden(true)
                        Text(pill.label(locale: effectiveLocale))
                            .font(.footnote.weight(selected ? .semibold : .medium))
                    }
                    .foregroundStyle(selected ? palette.primaryForeground.color : palette.foreground.color)
                    .padding(.horizontal, 12)
                    .frame(maxWidth: .infinity, minHeight: 36)
                    .background(selected ? palette.primary.color : palette.groupedCard.color, in: Capsule())
                    .overlay(
                        Capsule().strokeBorder(
                            selected ? Color.clear : palette.border.color,
                            lineWidth: GoatTokens.Layout.hairlineWidth
                        )
                    )
                }
                .buttonStyle(.plain)
            }
        }
    }

    private func fileRow(_ file: GoatBotArtifactFile) -> some View {
        let meta = [file.folderName, file.kind.label(locale: effectiveLocale), file.sizeLabel ?? ""]
            .filter { !$0.isEmpty }
            .joined(separator: " · ")
        let accessibilitySummary = file.sizeLabel.map { "Open \(file.fileName), \($0)" } ?? "Open \(file.fileName)"
        return Button {
            Task { await viewModel.openBotFilePreview(file) }
        } label: {
            HStack(spacing: 10) {
                Image(systemName: file.kind.symbolName)
                    .font(.system(size: 15, weight: .medium))
                    .foregroundStyle(palette.iconMuted.color)
                    .frame(width: 24, height: 24)
                    .accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 2) {
                    Text(file.fileName)
                        .font(.subheadline.weight(.medium))
                        .foregroundStyle(palette.foreground.color)
                        .lineLimit(1)
                        .truncationMode(.middle)
                    Text(meta)
                        .font(.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .lineLimit(1)
                }
                Spacer(minLength: 8)
                Image(systemName: "chevron.right")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(palette.iconMuted.color)
                    .accessibilityHidden(true)
            }
            .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(accessibilitySummary)
    }
}

/// Inline preview sheet for a Bot Home file (real text/code/markdown/image preview + size & type metadata).
struct GoatBotFilePreviewSheet: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let state: GoatBotPresentedFilePreview
    let onClose: () -> Void
    let onRetry: () -> Void
    let onOpenArtifactViewer: (() -> Void)?

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    private var isKorean: Bool {
        GoatBotHomeL10n.isKorean(effectiveLocale)
    }

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    HStack(spacing: 8) {
                        Image(systemName: state.file.kind.symbolName)
                            .font(.system(size: 14, weight: .medium))
                            .foregroundStyle(palette.icon.color)
                        let headerMeta = [state.file.kind.label(locale: effectiveLocale), state.file.sizeLabel ?? ""]
                            .filter { !$0.isEmpty }
                            .joined(separator: " · ")
                        Text(headerMeta)
                            .font(.caption.weight(.medium))
                            .foregroundStyle(palette.foregroundMuted.color)
                        Spacer(minLength: 0)
                        if let onOpenArtifactViewer {
                            Button(action: onOpenArtifactViewer) {
                                Text(isKorean ? "아티팩트 열기" : "Open Artifact")
                                    .font(.caption.weight(.semibold))
                                    .foregroundStyle(palette.foreground.color)
                                    .padding(.horizontal, 12)
                                    .frame(minHeight: 32)
                                    .background(palette.recessedTray.color, in: Capsule())
                                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                                    .contentShape(Rectangle())
                            }
                            .buttonStyle(.plain)
                        }
                    }

                    if state.isLoading {
                        HStack(spacing: 8) {
                            ProgressView()
                                .controlSize(.small)
                            Text(isKorean ? "미리보기 불러오는 중…" : "Loading preview…")
                                .font(.subheadline)
                                .foregroundStyle(palette.foregroundMuted.color)
                        }
                        .padding(.vertical, 20)
                    } else if let error = state.errorMessage {
                        VStack(alignment: .leading, spacing: 8) {
                            Text(error)
                                .font(.subheadline)
                                .foregroundStyle(palette.danger.color)
                            Button(GoatBotChatCopy.localizedTryAgain(locale: effectiveLocale), action: onRetry)
                                .font(.subheadline.weight(.medium))
                                .foregroundStyle(palette.foreground.color)
                                .padding(.horizontal, 14)
                                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                                .background(palette.recessedTray.color, in: Capsule())
                                .buttonStyle(.plain)
                        }
                    } else if let preview = state.preview {
                        previewBody(preview)
                    }
                }
                .padding(GoatTokens.Layout.screenHorizontalPadding)
            }
            .background(palette.screen.color.ignoresSafeArea())
            .navigationTitle(state.file.fileName)
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(isKorean ? "닫기" : "Close", action: onClose)
                        .tint(palette.foreground.color)
                }
            }
        }
        .presentationDetents([.medium, .large])
        .presentationDragIndicator(.visible)
    }

    @ViewBuilder
    private func previewBody(_ preview: GoatBotFilePreview) -> some View {
        switch preview {
        case .text(let text, let truncated):
            VStack(alignment: .leading, spacing: 8) {
                Text(text)
                    .font(.system(.footnote, design: state.file.kind == .code ? .monospaced : .default))
                    .foregroundStyle(palette.foreground.color)
                    .textSelection(.enabled)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(12)
                    .background(palette.groupedCard.color, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                    .overlay(
                        RoundedRectangle(cornerRadius: 12, style: .continuous)
                            .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth)
                    )
                if truncated {
                    Text(isKorean ? "일부 내용만 미리보기로 표시됩니다." : "Preview truncated.")
                        .font(.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
            }
        case .image(let data, _):
            #if canImport(UIKit)
            if let image = UIImage(data: data) {
                Image(uiImage: image)
                    .resizable()
                    .scaledToFit()
                    .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
            } else {
                Text(isKorean ? "이미지를 디코딩할 수 없습니다." : "Could not decode image preview.")
                    .font(.subheadline)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
            #else
            Text(isKorean ? "이미지 미리보기 (\(data.count) bytes)" : "Image preview (\(data.count) bytes)")
                .font(.subheadline)
                .foregroundStyle(palette.foregroundMuted.color)
            #endif
        case .unavailable(let reason):
            Text(reason)
                .font(.subheadline)
                .foregroundStyle(palette.foregroundMuted.color)
        }
    }
}
