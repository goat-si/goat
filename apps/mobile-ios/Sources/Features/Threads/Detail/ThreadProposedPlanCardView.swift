import SwiftUI

/// Collapse rule matching Android `ThreadProposedPlanCard.kt:247-253` (>900 chars or >20 lines).
enum ThreadProposedPlanCollapse {
    static let maxCollapsedChars = 900
    static let maxCollapsedLines = 20

    static func shouldCollapse(_ markdown: String) -> Bool {
        if markdown.count > maxCollapsedChars { return true }
        var lines = 1
        for scalar in markdown.unicodeScalars where scalar == "\n" {
            lines += 1
            if lines > maxCollapsedLines { return true }
        }
        return false
    }

    static func preview(_ markdown: String) -> String {
        let lines = markdown.components(separatedBy: .newlines)
        let clipped = lines.prefix(maxCollapsedLines).joined(separator: "\n")
        if clipped.count <= maxCollapsedChars { return clipped }
        let idx = clipped.index(clipped.startIndex, offsetBy: maxCollapsedChars)
        return String(clipped[..<idx]) + "…"
    }
}

/// RN-parity `ProposedPlanCard` (`ProposedPlanCard.tsx` + S2-14 Approve/Proceed & Revise/Reject actions).
struct ThreadProposedPlanCardView: View {
    @Environment(\.locale) private var environmentLocale
    private var locale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: environmentLocale) }
    @Environment(\.goatPalette) private var palette
    @Environment(\.goatOpenFeedFile) private var openFeedFile
    @Environment(\.goatHaptics) private var haptics

    let plan: ThreadProposedPlanCard
    let isActionable: Bool
    let canSaveToWorkspace: Bool
    let isBusy: Bool
    let onApprove: () -> Void
    let onRevise: (String) async -> Bool
    let onSaveToWorkspace: (String) -> Void

    @State private var didCopy = false
    @State private var isRevising = false
    @State private var isPlanExpanded = false
    @State private var revisionFeedback = ""
    @State private var isSavePromptPresented = false
    @State private var savePath = "plan.md"

    private var strippedMarkdown: String {
        ThreadProposedPlanText.stripDisplayedMarkdown(plan.markdown)
    }

    private func sendRevision() {
        let feedback = revisionFeedback.trimmingCharacters(in: .whitespacesAndNewlines)
        Task {
            if await onRevise(feedback) {
                revisionFeedback = ""
                isRevising = false
            }
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(alignment: .center, spacing: 8) {
                Text(plan.title)
                    .font(.system(size: 16, weight: .bold))
                    .foregroundStyle(palette.foreground.color)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .accessibilityAddTraits(.isHeader)

                if plan.status != .pending {
                    Text(plan.status == .approved ? GoatL10n.sourceText("Approved", locale: locale) : GoatL10n.sourceText("Revised", locale: locale))
                        .font(.caption.weight(.medium))
                        .foregroundStyle(palette.foregroundMuted.color)
                        .padding(.horizontal, 8)
                        .padding(.vertical, 3)
                        .background(Capsule().fill(palette.screen.color))
                }

                Button {
                    ThreadFeedClipboard.copy(InlineMarkScanner.strip(ThreadProposedPlanText.trimTrailingWhitespaceAndNewlines(plan.markdown)) + "\n")
                    haptics?.selectionTick()
                    didCopy = true
                } label: {
                    Image(systemName: didCopy ? "checkmark" : "doc.on.doc")
                        .font(.system(size: 13, weight: .medium))
                        .foregroundStyle(ThreadRNFeedStyle.footerIconSubtle(for: palette).color)
                        .frame(width: 32, height: 32)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(GoatL10n.sourceText("Copy plan", locale: locale))
                .task(id: didCopy) {
                    guard didCopy else { return }
                    try? await Task.sleep(for: .seconds(2))
                    if !Task.isCancelled { didCopy = false }
                }
            }

            if !strippedMarkdown.isEmpty {
                let collapsible = ThreadProposedPlanCollapse.shouldCollapse(strippedMarkdown)
                let displayedMarkdown = (collapsible && !isPlanExpanded)
                    ? ThreadProposedPlanCollapse.preview(strippedMarkdown)
                    : strippedMarkdown
                ThreadMarkdownRendererView(
                    blocks: MarkdownBlockParser.parseCached(displayedMarkdown),
                    isMutedProse: false
                )
                .environment(\.genUiHost, GenUiHostActions(openFile: openFeedFile))
                if collapsible {
                    Button {
                        isPlanExpanded.toggle()
                    } label: {
                        Text(isPlanExpanded
                            ? GoatL10n.sourceText("Show less", locale: locale)
                            : GoatL10n.sourceText("Show full plan", locale: locale))
                            .font(.footnote.weight(.medium))
                            .foregroundStyle(palette.foregroundMuted.color)
                            .padding(.vertical, 4)
                    }
                    .buttonStyle(.plain)
                }
            }

            if isRevising && isActionable {
                VStack(alignment: .leading, spacing: 8) {
                    TextField(GoatL10n.sourceText("Describe changes to the plan…", locale: locale), text: $revisionFeedback, axis: .vertical)
                        .textFieldStyle(.plain)
                        .lineLimit(2...5)
                        .font(.system(size: 15))
                        .foregroundStyle(palette.foreground.color)
                        .padding(.horizontal, 12)
                        .padding(.vertical, 10)
                        .background(RoundedRectangle(cornerRadius: 12, style: .continuous).fill(palette.screen.color))
                        .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth))
                        .disabled(isBusy)

                    ThreadWrappingButtons {
                        let trimmed = revisionFeedback.trimmingCharacters(in: .whitespacesAndNewlines)
                        pillButton(GoatL10n.sourceText("Send revision", locale: locale), primary: true, disabled: isBusy || trimmed.isEmpty, action: sendRevision)
                        pillButton(GoatL10n.sourceText("Cancel", locale: locale), primary: false, disabled: isBusy) {
                            isRevising = false
                        }
                    }
                }
                .modifier(SecretTextWarning(
                    scope: SecretAnswerText.scope(plan.planID, in: "plan"), text: { revisionFeedback },
                    onHide: { revisionFeedback = SecretAnswerText.withoutKeys(revisionFeedback) }, onSend: sendRevision
                ))
            } else {
                ThreadWrappingButtons {
                    if isActionable {
                        pillButton(GoatL10n.sourceText("Approve & Proceed", locale: locale), primary: true, disabled: isBusy) {
                            haptics?.selectionTick()
                            onApprove()
                        }
                        pillButton(GoatL10n.sourceText("Revise", locale: locale), primary: false, disabled: isBusy) {
                            isRevising = true
                        }
                    }
                    if canSaveToWorkspace {
                        pillButton(GoatL10n.sourceText("Save to workspace", locale: locale), primary: false, disabled: isBusy) {
                            isSavePromptPresented = true
                        }
                    }
                }
            }
        }
        .padding(16)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(RoundedRectangle(cornerRadius: 20, style: .continuous).fill(ThreadRNFeedStyle.cardAlt(for: palette).color))
        .overlay(RoundedRectangle(cornerRadius: 20, style: .continuous).strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth))
        .alert(GoatL10n.sourceText("Save plan to workspace", locale: locale), isPresented: $isSavePromptPresented) {
            TextField("plan.md", text: $savePath)
            Button(GoatL10n.sourceText("Save", locale: locale)) {
                onSaveToWorkspace(savePath)
            }
            Button(GoatL10n.sourceText("Cancel", locale: locale), role: .cancel) {}
        } message: {
            Text(GoatL10n.sourceText("Enter a path relative to the thread's workspace. A file already at that path is replaced.", locale: locale))
        }
    }

    private func pillButton(_ title: String, primary: Bool, disabled: Bool, action: @escaping () -> Void) -> some View {
        let colors = primary
            ? ThreadMessageCardView.primaryActionColors(palette: palette, isDisabled: disabled)
            : ThreadMessageCardView.secondaryActionColors(palette: palette, isDisabled: disabled)
        return Button(action: action) {
            Text(title)
                .font(.system(size: 14, weight: primary ? .semibold : .medium))
                .foregroundStyle(colors.foreground.color)
                .lineLimit(1)
                .padding(.horizontal, 14)
                .frame(minHeight: 40)
                .background(Capsule().fill(colors.background.color))
        }
        .buttonStyle(.plain)
        .disabled(disabled)
    }
}
