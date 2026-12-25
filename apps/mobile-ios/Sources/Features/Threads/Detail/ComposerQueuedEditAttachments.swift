import Foundation
import Observation
import SwiftUI

/// The files of the queued message being edited. `edit_queued` replaces only the text, so the host (or the phone's
/// outbox) keeps them and sends them with the new text; they are shown read-only.
@MainActor
@Observable
final class ComposerQueuedEditAttachmentsModel {
    enum State: Equatable { case idle, loading, loaded([ComposerAttachmentItem]), failed(String) }

    private(set) var state = State.idle
    @ObservationIgnored private var generation: UInt64 = 0

    func load(_ viewModel: ThreadDetailViewModel) async {
        generation &+= 1
        let current = generation
        guard let entry = viewModel.editingQueuedEntry else {
            state = .idle
            return
        }
        if !entry.attachments.isEmpty || entry.id.hasPrefix("outbox-") {
            state = .loaded(entry.attachments)
            return
        }
        guard let lookup = viewModel.client as? any ComposerThreadLookupProviding else {
            state = .failed("This connection cannot list them.")
            return
        }
        state = .loading
        do {
            let found = try await lookup.queuedInputAttachments(
                threadID: ThreadDetailViewModel.scopedThreadIDForSessionAction(
                    threadID: viewModel.threadID, machineID: viewModel.machineID
                ),
                inputID: entry.id
            )
            guard current == generation else { return }
            if let found {
                state = .loaded(found)
            } else if viewModel.hostQueuedInputs.contains(where: { $0.inputID == entry.id }) {
                state = .failed("The message is no longer queued.")
            } else {
                state = .loaded([])
            }
        } catch {
            guard current == generation, !Task.isCancelled else { return }
            state = .failed(error.localizedDescription)
        }
    }
}

extension ThreadDetailViewModel {
    /// The files the composer shows as part of what Send would send. While a queued message is edited the draft's own
    /// files are not part of it; they stay staged and come back with the draft.
    var composerAttachments: [ComposerAttachmentItem] {
        editingQueuedEntry == nil ? stagedAttachments : []
    }

    /// Pasted images, refused with a reason while a queued message is edited: it can take no new files.
    @discardableResult
    func stageComposerPastedImages(_ payloads: [ComposerPastedImagePayload]) -> Int {
        guard editingQueuedEntry == nil else {
            sendErrorMessage = GoatL10n.isKoreanLocale(GoatL10n.activeLocale)
                ? "대기 중인 메시지에는 파일을 새로 붙일 수 없습니다. 메시지를 삭제하고 다시 보내세요."
                : "A queued message cannot take new files. Remove it and send again."
            return 0
        }
        return stagePastedImages(payloads)
    }
}

/// Above the capsule during a queued edit.
struct ComposerQueuedEditAttachmentsView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let viewModel: ThreadDetailViewModel
    @State private var model = ComposerQueuedEditAttachmentsModel()
    @State private var attempt = 0

    var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        VStack(alignment: .leading, spacing: 6) {
            switch model.state {
            case .idle, .loading:
                HStack(spacing: 8) {
                    ProgressView().controlSize(.small)
                    note(GoatL10n.sourceText("Loading this message's files…", locale: effectiveLocale))
                }
            case .loaded(let items):
                if !items.isEmpty {
                    note(GoatL10n.sourceText("Sent with this message", locale: effectiveLocale))
                    ScrollView(.horizontal, showsIndicators: false) {
                        HStack(spacing: 8) { ForEach(items) { chip($0) } }
                    }
                }
            case .failed(let message):
                let detail: String = switch message {
                case "This connection cannot list them.": GoatL10n.sourceText("This connection cannot list them.", locale: effectiveLocale)
                case "The message is no longer queued.": GoatL10n.sourceText("The message is no longer queued.", locale: effectiveLocale)
                default: message
                }
                note(GoatL10n.sourceText("Couldn't load this message's files. Saving changes only the text; the files stay with it.", locale: effectiveLocale) + " " + detail)
                Button {
                    attempt += 1
                } label: {
                    Text(GoatL10n.sourceText("Retry", locale: effectiveLocale))
                        .font(GoatTokens.Typography.caption.weight(.medium))
                        .foregroundStyle(palette.foreground.color)
                        .frame(minWidth: GoatTokens.Layout.minTouchTarget, minHeight: GoatTokens.Layout.minTouchTarget)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
            }
            let kept = viewModel.stagedAttachments.count
            if kept > 0 {
                note(kept == 1
                    ? GoatL10n.sourceText("1 draft attachment kept for your next message.", locale: effectiveLocale)
                    : GoatL10n.sourceText("\(kept) draft attachments kept for your next message.", locale: effectiveLocale))
            }
        }
        .padding(.horizontal, 10)
        .frame(maxWidth: .infinity, alignment: .leading)
        .task(id: "\(viewModel.editingQueuedEntry?.id ?? "")|\(attempt)") { await model.load(viewModel) }
    }

    private func note(_ text: String) -> some View {
        Text(text)
            .font(GoatTokens.Typography.caption)
            .foregroundStyle(palette.foregroundMuted.color)
    }

    private func chip(_ item: ComposerAttachmentItem) -> some View {
        HStack(spacing: 6) {
            Image(systemName: item.mimeType.hasPrefix("image/") ? "photo" : "doc")
                .font(.system(size: 12, weight: .medium))
                .foregroundStyle(palette.foregroundMuted.color)
                .accessibilityHidden(true)
            Text(item.fileName)
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foreground.color)
                .lineLimit(1)
                .truncationMode(.middle)
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 6)
        .frame(maxWidth: 200)
        .background(palette.recessedTray.color, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
    }
}
