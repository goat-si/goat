import SwiftUI

/// EN/KO copy of the live feed rows: running tools, media cards and the tasks banner.
enum ThreadLiveFeedL10n {
    private static func pick(_ english: GoatL10nSourceText, _ korean: String) -> String {
        GoatL10n.sourceText(english, ko: korean)
    }

    static var viewLive: String { pick("View live", "실시간 보기") }
    static var running: String { pick("Running", "실행 중") }
    static var copied: String { pick("Copied", "복사됨") }
    static var copy: String { pick("Copy", "복사") }
    static var opensLiveView: String { pick("Opens the live screen. Long press to copy.", "실시간 화면을 엽니다. 길게 누르면 복사합니다.") }
    static var showsOutput: String { pick("Double tap to show or hide the output. Long press to copy.", "두 번 탭하면 출력을 표시하거나 숨깁니다. 길게 누르면 복사합니다.") }
    static var longPressToCopy: String { pick("Long press to copy.", "길게 누르면 복사합니다.") }

    static var generationFailed: String { pick("Generation failed", "생성 실패") }
    static var generationInterrupted: String { pick("Generation interrupted", "생성이 중단됨") }
    static var generatingVideo: String { pick("Generating video…", "동영상 생성 중…") }
    static var generatingImage: String { pick("Generating image…", "이미지 생성 중…") }
    static var editingImage: String { pick("Editing image…", "이미지 편집 중…") }
    static var generatedVideo: String { pick("Generated video", "생성된 동영상") }
    static var generatedImage: String { pick("Generated image", "생성된 이미지") }
    static var editedImage: String { pick("Edited image", "편집된 이미지") }
    static var reuse: String { pick("Reuse", "재사용") }
    static var edit: String { pick("Edit", "편집") }
    static var video: String { pick("Video", "동영상") }
    static var audio: String { pick("Audio", "오디오") }
    static var alpha: String { pick("Alpha", "투명 배경") }
    static var openPreview: String { pick("Opens the full preview", "전체 미리보기를 엽니다") }
    static var playsVideo: String { pick("Plays the video", "동영상을 재생합니다") }
    static var loadingVideo: String { pick("Loading video", "동영상 불러오는 중") }
    static var videoFailed: String { pick("Could not play the video. Tap to try again.", "동영상을 재생할 수 없습니다. 탭하여 다시 시도하세요.") }
    static var forkFromHere: String { pick("Fork from here", "여기에서 포크") }
    static var forkInPlace: String { pick("Fork in this workspace", "이 작업 공간에서 포크") }
    static var forkInWorktree: String { pick("Fork in a new worktree", "새 워크트리에서 포크") }
    static var cancel: String { pick("Cancel", "취소") }
    static var previewUnavailable: String { pick("Preview unavailable", "미리보기를 사용할 수 없음") }
    static func references(_ count: Int) -> String { count == 1 ? pick("1 ref", "참조 1개") : pick("\(count) refs", "참조 \(count)개") }
    static func keyframes(_ count: Int) -> String { count == 1 ? pick("1 keyframe", "키프레임 1개") : pick("\(count) keyframes", "키프레임 \(count)개") }

    static func taskCount(_ completed: Int, _ total: Int) -> String {
        total == 1 ? pick("\(completed)/\(total) task", "작업 \(completed)/\(total)")
            : pick("\(completed)/\(total) tasks", "작업 \(completed)/\(total)")
    }
    static func taskStatus(_ status: ThreadFeedTaskStatus) -> String {
        switch status {
        case .pending: pick("Not started", "시작 전")
        case .running: pick("In progress", "진행 중")
        case .completed: pick("Completed", "완료")
        }
    }
    static var togglesTasks: String { pick("Shows or hides the task list", "작업 목록을 표시하거나 숨깁니다") }
}

/// Terminal output as plain text for a small preview.
enum ThreadLiveCommandOutput {
    /// Removes escape sequences, and keeps what a line shows after its last carriage return (a progress bar redraws itself).
    static func plainText(_ raw: String) -> String {
        var scalars = String.UnicodeScalarView()
        var lineStart = scalars.startIndex
        var iterator = raw.unicodeScalars.makeIterator()
        var pending = iterator.next()
        while let scalar = pending {
            pending = iterator.next()
            switch scalar {
            case "\u{1B}":
                switch pending {
                case "[":
                    // CSI: ends at the first byte in @ to ~.
                    repeat { pending = iterator.next() } while pending.map { !("@"..."~").contains($0) } ?? false
                    pending = iterator.next()
                case "]":
                    // OSC: ends at BEL or ESC \.
                    repeat { pending = iterator.next() } while pending.map { $0 != "\u{07}" && $0 != "\u{1B}" } ?? false
                    if pending == "\u{1B}" { pending = iterator.next() }
                    pending = iterator.next()
                default:
                    pending = iterator.next()
                }
            case "\r":
                if pending != "\n", pending != nil { scalars.removeSubrange(lineStart...) }
            case "\n":
                scalars.append(scalar)
                lineStart = scalars.endIndex
            case "\t":
                scalars.append(scalar)
            default:
                if scalar.properties.generalCategory != .control { scalars.append(scalar) }
            }
        }
        return String(scalars)
    }

    /// The last lines that hold text.
    static func tail(_ raw: String, maxLines: Int) -> String {
        plainText(raw).split(separator: "\n", omittingEmptySubsequences: true)
            .filter { !$0.allSatisfy(\.isWhitespace) }
            .suffix(maxLines)
            .joined(separator: "\n")
    }
}

/// A tool that is still running (RN `ThreadWorkLogRow` with `toolLifecycleStatus: inProgress`). A command shows its newest output and
/// opens to the whole kept tail; a running browser or desktop step opens the live screen instead.
struct ThreadRunningToolRowView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.goatHaptics) private var haptics
    @Environment(\.goatActiveThreadRef) private var threadRef
    @Environment(GoatNavigator.self) private var navigator: GoatNavigator?
    let row: ThreadWorkActivityRow
    let isExpanded: Bool
    let isCopied: Bool
    let onToggle: () -> Void
    let onCopied: () -> Void
    @State private var streamed: String?

    static let previewLineCount = 3

    private struct OutputKey: Hashable {
        let thread: GoatThreadRef
        let itemID: String
    }

    /// Rows this view draws. A row whose input must still be fetched keeps the ordinary row, which has the fetch controls.
    static func handles(_ activity: ThreadFeedActivity) -> Bool {
        guard activity.lifecycle == .inProgress else { return false }
        if activity.screenCell?.status == .running { return true }
        return !activity.needsLazyDetailFetch
            && [.commandExecution, .dynamicTool, .fileSearch, .webSearch].contains(activity.kind)
    }

    private var activity: ThreadFeedActivity { row.activity }
    private var isCommand: Bool { activity.kind == .commandExecution }
    private var output: String { isCommand ? (streamed ?? activity.detail ?? "") : "" }
    private var label: String { activity.screenCell?.inlinePrimary ?? row.standInLabel ?? activity.displayLabel }
    private var liveAction: (() -> Void)? {
        LiveSurfaceActions.liveStepAction(for: activity, thread: threadRef, navigator: navigator)
    }
    private var callText: String? { activity.screenCell == nil ? activity.callText?.feedTrimmedNonEmpty : nil }

    var body: some View {
        let openLive = liveAction
        let preview = isExpanded ? "" : ThreadLiveCommandOutput.tail(output, maxLines: Self.previewLineCount)
        let canExpand = openLive == nil && (callText != nil || !output.isEmpty)
        VStack(alignment: .leading, spacing: 2) {
            header(openLive: openLive, canExpand: canExpand)
            if canExpand, isExpanded {
                expandedDetail
            } else if !preview.isEmpty {
                outputText(preview)
                    .lineLimit(Self.previewLineCount)
                    .modifier(ThreadLiveOutputWell())
                    .accessibilityHidden(true)
            }
        }
        .task(id: threadRef.map { OutputKey(thread: $0, itemID: activity.id) }) {
            streamed = nil
            guard isCommand, let threadRef else { return }
            for await text in LiveToolOutputRouter.shared.updates(
                environmentID: threadRef.environmentId, threadID: threadRef.threadId, itemID: activity.id
            ) { streamed = text }
        }
    }

    private func header(openLive: (() -> Void)?, canExpand: Bool) -> some View {
        let ink = ThreadRNFeedStyle.footerIconSubtle(for: palette).color
        return HStack(spacing: ThreadWorkLogMetrics.iconGap) {
            WorkLogSurfaceIconView(iconHash: activity.screenCell?.iconHash, glyph: activity.surfaceGlyph, color: ink)
            Group {
                if row.isLive, !isExpanded {
                    ThreadShimmerLabel(label, glyph: nil)
                } else {
                    Text(label)
                        .font(ThreadWorkLogMetrics.labelFont)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .lineLimit(1)
                        .truncationMode(.tail)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            HStack(spacing: 4) {
                if isCopied {
                    Text(ThreadLiveFeedL10n.copied)
                        .goatFont(.badge, emphasized: true)
                        .foregroundStyle(palette.statusOnline.color)
                } else if openLive != nil {
                    Text(ThreadLiveFeedL10n.viewLive)
                        .goatFont(.badge, emphasized: true)
                        .foregroundStyle(palette.foreground.color)
                }
                Group {
                    if openLive != nil {
                        Image(systemName: "chevron.right").font(.system(size: 10, weight: .semibold)).foregroundStyle(ink)
                    } else if canExpand {
                        ThreadDisclosureChevronView(isExpanded: isExpanded, direction: .down, size: 11, color: ink)
                    } else {
                        Color.clear
                    }
                }
                .frame(width: 16, height: 16)
            }
            .fixedSize()
        }
        .frame(minHeight: openLive == nil ? ThreadWorkLogMetrics.rowMinHeight : ThreadWorkLogMetrics.expandableRowMinHeight)
        .modifier(ThreadWorkLogPressable(onTap: { tap(openLive: openLive, canExpand: canExpand) }, onLongPress: copy))
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(label)
        .accessibilityValue(ThreadLiveFeedL10n.running)
        .accessibilityHint(
            openLive != nil ? ThreadLiveFeedL10n.opensLiveView
                : (canExpand ? ThreadLiveFeedL10n.showsOutput : ThreadLiveFeedL10n.longPressToCopy)
        )
        .accessibilityAddTraits(openLive != nil || canExpand ? .isButton : [])
        .accessibilityAction { tap(openLive: openLive, canExpand: canExpand) }
        .accessibilityAction(named: ThreadLiveFeedL10n.copy) { copy() }
    }

    private var expandedDetail: some View {
        VStack(alignment: .leading, spacing: 6) {
            if let callText {
                Text(callText)
                    .font(ThreadWorkLogMetrics.detailFont)
                    .foregroundStyle(palette.foreground.color)
                    .textSelection(.enabled)
            }
            if !output.isEmpty {
                ScrollView(.vertical) {
                    outputText(ThreadLiveCommandOutput.plainText(output)).textSelection(.enabled)
                }
                // Follows new output while the reader is at the end.
                .defaultScrollAnchor(.bottom)
                .frame(maxHeight: ThreadWorkLogMetrics.detailMaxHeight)
                .fixedSize(horizontal: false, vertical: true)
            }
        }
        .modifier(ThreadLiveOutputWell())
        .transition(.opacity)
    }

    private func outputText(_ text: String) -> some View {
        Text(text)
            .font(ThreadWorkLogMetrics.detailFont)
            .foregroundStyle(palette.foregroundMuted.color)
            .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func tap(openLive: (() -> Void)?, canExpand: Bool) {
        guard openLive != nil || canExpand else { return }
        haptics?.selectionTick()
        if let openLive {
            openLive()
        } else {
            onToggle()
        }
    }

    private func copy() {
        let shown = [callText ?? label, ThreadLiveCommandOutput.plainText(output)].filter { !$0.isEmpty }
        ThreadFeedClipboard.copy(shown.joined(separator: "\n"))
        haptics?.selectionTick()
        onCopied()
    }
}

/// The recessed well that holds live output under its row.
private struct ThreadLiveOutputWell: ViewModifier {
    @Environment(\.goatPalette) private var palette

    func body(content: Content) -> some View {
        content
            .padding(.horizontal, 10)
            .padding(.vertical, 8)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(RoundedRectangle(cornerRadius: 8, style: .continuous).fill(palette.groupedCard.color))
            .padding(.leading, ThreadWorkLogMetrics.detailIndent)
            .padding(.bottom, 4)
    }
}
