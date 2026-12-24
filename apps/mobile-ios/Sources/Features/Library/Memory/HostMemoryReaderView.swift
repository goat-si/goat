import SwiftUI

/// RN memory reader (`HostMemoryBrowser.tsx:401-509`): pinned "Memory" back header, then one card with
/// the title and path, the size, and the page as headings, bullets, text and code with fact badges.
struct HostMemoryReaderView: View {
    @Environment(\.goatPalette) private var palette
    @Bindable var model: HostMemoryBrowserModel

    private var path: String {
        switch model.reader {
        case .idle: return ""
        case .loading(let path, _), .error(let path, _, _): return path
        case .ready(let document, _): return document.path
        }
    }

    private var readView: HostMemoryReadView? {
        if case .ready(let document, _) = model.reader { return HostMemoryReader.readView(of: document.content) }
        return nil
    }

    private var title: String? {
        switch model.reader {
        case .idle: return nil
        case .loading(_, let title), .error(_, let title, _): return title
        case .ready(_, let title): return title ?? readView?.title
        }
    }

    var body: some View {
        VStack(spacing: 0) {
            LibraryPinnedBackHeader(
                label: GoatL10n.sourceText("Memory"),
                accessibilityLabel: GoatL10n.sourceText("Back to memory list"),
                action: { model.closeReader() }
            ) {
                if title == nil {
                    Text(path)
                        .font(.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .lineLimit(1)
                        .truncationMode(.head)
                }
            }
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    if let title {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(title)
                                .font(.headline)
                                .foregroundStyle(palette.foreground.color)
                            Text(path)
                                .font(.caption)
                                .foregroundStyle(palette.foregroundMuted.color)
                                .lineLimit(1)
                                .truncationMode(.middle)
                        }
                    }
                    readerBody
                }
                .padding(16)
                .frame(maxWidth: .infinity, alignment: .leading)
                .librarySurface(palette, radius: 20)
                .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
                .padding(.top, 12)
                .padding(.bottom, 16)
            }
            .scrollIndicators(.hidden)
        }
    }

    @ViewBuilder
    private var readerBody: some View {
        switch model.reader {
        case .idle:
            EmptyView()
        case .loading:
            HStack(spacing: 8) {
                ProgressView().controlSize(.small)
                Text(GoatL10n.sourceText("Opening file..."))
                    .font(.subheadline)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
            .padding(.vertical, 24)
        case .error(let path, let title, let message):
            VStack(alignment: .leading, spacing: 12) {
                Text(message)
                    .font(.subheadline)
                    .foregroundStyle(palette.foregroundMuted.color)
                LibraryCapsuleButton(GoatL10n.sourceText("Retry"), accessibilityLabel: GoatL10n.sourceText("Retry opening memory file"), isPrimary: true) {
                    Task { await model.openFile(path: path, title: title) }
                }
            }
            .padding(.vertical, 8)
        case .ready(let document, _):
            VStack(alignment: .leading, spacing: 8) {
                Text(HostMemoryListing.formatBytes(document.bytes))
                    .font(.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                if let readView, !readView.lines.isEmpty {
                    VStack(alignment: .leading, spacing: 4) {
                        ForEach(readView.lines) { line in lineView(line) }
                    }
                    .textSelection(.enabled)
                } else {
                    Text(GoatL10n.sourceText("This memory file is empty."))
                        .font(.subheadline)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
            }
        }
    }

    @ViewBuilder
    private func lineView(_ line: HostMemoryReadLine) -> some View {
        switch line.kind {
        case .heading:
            Text(line.text)
                .font(.subheadline.weight(.semibold))
                .foregroundStyle(palette.foreground.color)
                .padding(.top, 6)
        case .code:
            Text(line.text)
                .font(.caption.monospaced())
                .foregroundStyle(palette.foreground.color)
        case .bullet, .text:
            VStack(alignment: .leading, spacing: 4) {
                Text(line.text)
                    .font(.subheadline)
                    .foregroundStyle(palette.foreground.color)
                    .fixedSize(horizontal: false, vertical: true)
                if let meta = line.meta { factBadges(meta) }
            }
        }
    }

    /// RN `FactBadges` (`HostMemoryBrowser.tsx:66-98`): observed date, "Replaced {date}", source.
    private func factBadges(_ meta: HostMemoryFactMeta) -> some View {
        let badges: [(text: String, label: String)] = [
            meta.observed.map { ($0, GoatL10n.sourceText("Observed \($0)")) },
            meta.superseded.map { (GoatL10n.sourceText("Replaced \($0)"), GoatL10n.sourceText("Replaced \($0)")) },
            meta.source.map { ($0, GoatL10n.sourceText("Source: \($0)")) },
        ].compactMap { $0 }
        return HStack(spacing: 6) {
            ForEach(Array(badges.enumerated()), id: \.offset) { _, badge in
                Text(badge.text)
                    .font(.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .monospacedDigit()
                    .lineLimit(1)
                    .padding(.horizontal, 8)
                    .padding(.vertical, 2)
                    .background(palette.groupedCard.color)
                    .clipShape(Capsule())
                    .overlay(Capsule().strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth))
                    .accessibilityLabel(badge.label)
            }
        }
        .padding(.leading, 14)
    }
}
