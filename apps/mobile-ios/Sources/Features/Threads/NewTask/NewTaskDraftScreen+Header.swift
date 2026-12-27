import SwiftUI

/// Pure presentation helpers for `NewTaskDraftScreen`, mirroring RN `new-task-context-presentation.ts`,
/// `NewTaskDraftScreen.tsx`, `DraftEnvironmentControl.tsx`, `DraftCompactContextControls.tsx`, and
/// `ComposerAttachmentStrip.tsx`.
public enum NewTaskDraftPresentation: Sendable {
    public enum ContextPlacement: Sendable, Equatable {
        case hero
        case compact
    }

    /// RN `draftContextPlacement` threshold (`new-task-context-presentation.ts:8-10`).
    public static let compactViewportHeightThreshold: CGFloat = 380

    public static func contextPlacement(viewportHeight: CGFloat) -> ContextPlacement {
        viewportHeight < compactViewportHeightThreshold ? .compact : .hero
    }

    public struct HeroContent: Sendable, Equatable {
        public let isScratch: Bool
        public let headline: String
        public let projectPrefix: String?
        public let projectButtonLabel: String
        public let projectSuffix: String?
        /// The words under the project line, in languages that name the project first.
        public let closingLine: String?
        public let projectAccessibilityLabel: String
        public let projectAccessibilityHint: String
        public let fullSummary: String
        public let compactProjectAccessibilityLabel: String
    }

    /// Optical tracking for the 24pt new-task hero headline: preserves subtle `-0.4` tight tracking
    /// for Latin copy while enforcing `0` tracking on Korean locales or Hangul text (`DESIGN.md` §8.1).
    public static func heroTracking(
        for text: String,
        locale: Locale = GoatL10n.activeLocale
    ) -> CGFloat {
        GoatTypography.tracking(-0.4, text: text, locale: locale)
    }

    public static func hero(isScratch: Bool, projectTitle: String?, locale: Locale? = nil) -> HeroContent {
        let noProject = GoatL10n.sourceText("No project", locale: locale)
        let pickerHint = GoatL10n.sourceText("Opens the project picker", locale: locale)
        if isScratch {
            let question = GoatL10n.sourceText("What should we work on?", locale: locale)
            return HeroContent(
                isScratch: true,
                headline: question,
                projectPrefix: nil,
                projectButtonLabel: noProject,
                projectSuffix: nil,
                closingLine: nil,
                projectAccessibilityLabel: noProject,
                projectAccessibilityHint: pickerHint,
                fullSummary: question,
                compactProjectAccessibilityLabel: GoatL10n.sourceText("Project: \(noProject)", locale: locale)
            )
        }
        let resolvedTitle = (projectTitle?.trimmingCharacters(in: .whitespacesAndNewlines)).flatMap {
            $0.isEmpty ? nil : $0
        } ?? noProject
        // One sentence per language. The slot marks where the project button goes, and a line break starts a new line.
        let slot = "\u{FFFC}"
        let sentence = GoatL10n.sourceText("What should we build\nin \(slot)?", locale: locale)
        let parts = sentence.components(separatedBy: slot)
        let before = parts[0].components(separatedBy: "\n")
        let after = parts.dropFirst().joined().components(separatedBy: "\n")
        let prefix = (before.last ?? "").trimmingCharacters(in: .whitespaces)
        let suffix = after.first ?? ""
        let closing = after.dropFirst().joined(separator: "\n")
        return HeroContent(
            isScratch: false,
            headline: before.dropLast().joined(separator: "\n"),
            projectPrefix: prefix.isEmpty ? nil : prefix,
            projectButtonLabel: resolvedTitle,
            projectSuffix: suffix.isEmpty ? nil : suffix,
            closingLine: closing.isEmpty ? nil : closing,
            projectAccessibilityLabel: resolvedTitle,
            projectAccessibilityHint: pickerHint,
            fullSummary: sentence.replacingOccurrences(of: "\n", with: " ").replacingOccurrences(of: slot, with: resolvedTitle),
            compactProjectAccessibilityLabel: GoatL10n.sourceText("Project: \(resolvedTitle)", locale: locale)
        )
    }

    public struct EnvironmentControlContent: Sendable, Equatable {
        public let machineLabel: String
        public let displayLabel: String
        public let symbolName: String
        public let isConnected: Bool
        public let accessibilityLabel: String
    }

    public static func environmentControl(
        label: String?,
        kind: NewTaskEnvironmentOption.Kind,
        isConnected: Bool,
        locale: Locale? = nil
    ) -> EnvironmentControlContent {
        let machine = (label?.trimmingCharacters(in: .whitespacesAndNewlines)).flatMap {
            $0.isEmpty ? nil : $0
        } ?? GoatL10n.sourceText("Environment")
        return EnvironmentControlContent(
            machineLabel: machine,
            displayLabel: GoatL10n.sourceText("on \(machine)", locale: locale),
            symbolName: NewTaskEnvironmentPickerModel.symbolName(for: kind),
            isConnected: isConnected,
            accessibilityLabel: isConnected
                ? GoatL10n.sourceText("Choose environment, \(machine), connected")
                : GoatL10n.sourceText("Choose environment, \(machine), offline")
        )
    }

    /// RN `resolveNewTaskWorkspaceLabel` (`new-task-context-presentation.ts:22-30`).
    public static func workspaceLabel(mode: NewTaskWorkspaceMode, worktreePath: String?) -> String {
        switch mode {
        case .worktree:
            return GoatL10n.sourceText("New worktree")
        case .local:
            if let worktreePath, !worktreePath.isEmpty {
                return GoatL10n.sourceText("Worktree")
            }
            return GoatL10n.sourceText("Local")
        }
    }

    /// RN `NewTaskDraftScreen.tsx:1126-1128`.
    public static func workspaceToggleAccessibilityHint(mode: NewTaskWorkspaceMode) -> String {
        switch mode {
        case .local: return GoatL10n.sourceText("Switches to a new worktree")
        case .worktree: return GoatL10n.sourceText("Switches to Local")
        }
    }

    /// RN `NewTaskWorkspaceIcon.tsx:9-18`: plain folder only for Local without an existing worktree path.
    public static func showsWorktreeBadge(mode: NewTaskWorkspaceMode, worktreePath: String?) -> Bool {
        !(mode == .local && (worktreePath?.isEmpty ?? true))
    }

    /// RN `NewTaskDraftScreen.tsx:740-763` + `resolveNewTaskBranchLabel` (`new-task-context-presentation.ts:79-99`).
    public static func branchLabel(
        branchName: String?,
        mode: NewTaskWorkspaceMode,
        startFromOrigin: Bool,
        isLoadingBranches: Bool
    ) -> String {
        if isLoadingBranches {
            return GoatL10n.sourceText("Loading branches...")
        }
        guard let branchName, !branchName.isEmpty else {
            return GoatL10n.sourceText("Choose branch")
        }
        switch mode {
        case .local:
            return branchName
        case .worktree:
            return startFromOrigin ? GoatL10n.sourceText("From \(branchName) (remote)") : GoatL10n.sourceText("From \(branchName)")
        }
    }

    /// RN `NewTaskDraftScreen.tsx:1146-1152`.
    public static func branchAccessibilityLabel(
        branchName: String?,
        mode: NewTaskWorkspaceMode,
        startFromOrigin: Bool,
        isLoadingBranches: Bool
    ) -> String {
        let label = branchLabel(
            branchName: branchName,
            mode: mode,
            startFromOrigin: startFromOrigin,
            isLoadingBranches: isLoadingBranches
        )
        if isLoadingBranches {
            return label
        }
        switch mode {
        case .worktree: return GoatL10n.sourceText("Base branch: \(label)")
        case .local: return GoatL10n.sourceText("Branch: \(label)")
        }
    }

    /// RN `newTaskModelUnavailableMessage` (`new-task-context-presentation.ts:187-191`).
    /// `isSaved` false drops "Your draft is saved on this device." while the draft file cannot be written.
    public static func noModelMessage(isConnected: Bool, hasCatalog: Bool, machineLabel: String, isSaved: Bool = true) -> String {
        if isConnected && hasCatalog {
            return isSaved
                ? GoatL10n.sourceText("Your draft is saved on this device. \(machineLabel) has no model available. Install or sign in to a provider there to choose one.")
                : GoatL10n.sourceText("\(machineLabel) has no model available. Install or sign in to a provider there to choose one.")
        }
        return isSaved
            ? GoatL10n.sourceText("Your draft is saved on this device. Connect to an environment to choose its first model.")
            : GoatL10n.sourceText("Connect to an environment to choose its first model.")
    }

    /// RN `ProjectCloneBanner.tsx:27,52`.
    public static func cloneBannerTitle(projectTitle: String?, cloneState: NewTaskProjectOption.CloneState) -> String {
        let name = (projectTitle?.trimmingCharacters(in: .whitespacesAndNewlines)).flatMap {
            $0.isEmpty ? nil : $0
        }
        switch cloneState {
        case .failed:
            return name.map { GoatL10n.sourceText("Failed to clone \($0)") } ?? GoatL10n.sourceText("Failed to clone project")
        case .cloning, .none:
            return name.map { GoatL10n.sourceText("Cloning \($0)") } ?? GoatL10n.sourceText("Cloning project")
        }
    }

    /// RN `ThreadComposer.tsx:1087` + PR #6872 `#6591`: `"Queue"` when local delivery is deferred, `"Send"` otherwise.
    public static func sendButtonAccessibilityLabel(
        sendBlockReason: String?,
        isDeliveryDeferred: Bool = false
    ) -> String {
        sendBlockReason ?? (isDeliveryDeferred ? GoatL10n.sourceText("Queue") : GoatL10n.sourceText("Send"))
    }

    /// Draft `+` menu items: Photo Library, Take Photo, Choose Files (no Media Studio or Persistence).
    public static func draftAttachmentMenuItems() -> [ComposerAttachmentMenuModel.Item] {
        ComposerAttachmentMenuModel.items(
            ComposerAttachmentMenuModel.Context(
                fileAttachments: true,
                isDraft: true,
                hasMediaStudio: false,
                offersPersistence: false,
                persistenceEnabled: false
            )
        )
    }

    public struct AttachmentChipPresentation: Sendable, Equatable {
        public let statusText: String?
        public let isUploading: Bool
        public let isFailed: Bool
        public let openAccessibilityLabel: String
        public let retryAccessibilityLabel: String?
        public let retryAccessibilityHint: String?
        public let removeAccessibilityLabel: String
    }

    public static func attachmentChip(_ attachment: NewTaskDraftAttachment) -> AttachmentChipPresentation {
        let openLabel = GoatL10n.sourceText("Open \(attachment.item.fileName)")
        let removeLabel = GoatL10n.sourceText("Remove \(attachment.item.fileName)")
        switch attachment.uploadState {
        case .idle, .uploaded:
            return AttachmentChipPresentation(
                statusText: nil,
                isUploading: false,
                isFailed: false,
                openAccessibilityLabel: openLabel,
                retryAccessibilityLabel: nil,
                retryAccessibilityHint: nil,
                removeAccessibilityLabel: removeLabel
            )
        case .uploading(let progress):
            let clamped = min(max(progress, 0), 1)
            let percent = Int(floor(clamped * 100))
            return AttachmentChipPresentation(
                statusText: "\(percent)%",
                isUploading: true,
                isFailed: false,
                openAccessibilityLabel: openLabel,
                retryAccessibilityLabel: nil,
                retryAccessibilityHint: nil,
                removeAccessibilityLabel: removeLabel
            )
        case .failed(let reason):
            return AttachmentChipPresentation(
                statusText: GoatL10n.sourceText("Retry"),
                isUploading: false,
                isFailed: true,
                openAccessibilityLabel: openLabel,
                retryAccessibilityLabel: GoatL10n.sourceText("Retry upload"),
                retryAccessibilityHint: reason,
                removeAccessibilityLabel: removeLabel
            )
        }
    }
}

// MARK: - Header / Context Views

struct NewTaskDraftHeroView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let hero: NewTaskDraftPresentation.HeroContent
    let environment: NewTaskDraftPresentation.EnvironmentControlContent
    let isLocked: Bool
    let onChooseProject: () -> Void
    let onChooseEnvironment: () -> Void

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    private var heroFont: Font {
        .system(size: 24, weight: GoatL10n.fontWeight(for: .medium, locale: effectiveLocale))
    }

    private func heroLine(_ text: String) -> some View {
        Text(text)
            .font(heroFont)
            .tracking(NewTaskDraftPresentation.heroTracking(for: text, locale: effectiveLocale))
            .lineSpacing(GoatTypography.hangulLineSpacing(for: text, locale: effectiveLocale))
            .foregroundStyle(palette.foreground.color)
            .multilineTextAlignment(.center)
    }

    var body: some View {
        if hero.isScratch {
            VStack(spacing: 8) {
                heroLine(hero.headline)

                HStack(spacing: 4) {
                    NewTaskDraftInlineControl(
                        label: hero.projectButtonLabel,
                        accessibilityLabel: hero.projectAccessibilityLabel,
                        accessibilityHint: hero.projectAccessibilityHint,
                        symbolName: "folder",
                        showChevron: true,
                        isDisabled: isLocked,
                        action: onChooseProject
                    )
                    NewTaskDraftEnvironmentControl(
                        content: environment,
                        isDisabled: isLocked,
                        action: onChooseEnvironment
                    )
                }
            }
            .padding(.horizontal, 24)
        } else {
            VStack(spacing: 24) {
                VStack(spacing: 6) {
                    if !hero.headline.isEmpty { heroLine(hero.headline) }

                    HStack(alignment: .firstTextBaseline, spacing: 0) {
                        if let prefix = hero.projectPrefix {
                            let prefixText = "\(prefix) "
                            Text(prefixText)
                                .font(heroFont)
                                .tracking(NewTaskDraftPresentation.heroTracking(for: prefixText, locale: effectiveLocale))
                                .foregroundStyle(palette.foreground.color)
                        }
                        NewTaskMaxWidthLayout(maxWidth: 250) {
                            Button(action: onChooseProject) {
                                Text(hero.projectButtonLabel)
                                    .font(heroFont)
                                    .tracking(NewTaskDraftPresentation.heroTracking(for: hero.projectButtonLabel, locale: effectiveLocale))
                                    .foregroundStyle(palette.foreground.color)
                                    .lineLimit(1)
                                    .truncationMode(.tail)
                                    .padding(.bottom, 2)
                                    .overlay(alignment: .bottom) {
                                        Rectangle()
                                            .fill(palette.foregroundMuted.color)
                                            .frame(height: 1)
                                    }
                                    .frame(minHeight: GoatTokens.Layout.minTouchTarget, alignment: .center)
                                    .contentShape(Rectangle())
                            }
                            .buttonStyle(GoatPlainChromeButtonStyle())
                            .disabled(isLocked)
                            .opacity(isLocked ? 0.45 : 1)
                            .accessibilityLabel(hero.projectAccessibilityLabel)
                            .accessibilityHint(hero.projectAccessibilityHint)
                        }

                        if let suffix = hero.projectSuffix {
                            Text(suffix)
                                .font(heroFont)
                                .tracking(NewTaskDraftPresentation.heroTracking(for: suffix, locale: effectiveLocale))
                                .foregroundStyle(palette.foreground.color)
                        }
                    }

                    if let closing = hero.closingLine { heroLine(closing) }
                }

                NewTaskDraftEnvironmentControl(
                    content: environment,
                    isDisabled: isLocked,
                    action: onChooseEnvironment
                )
            }
            .padding(.horizontal, 24)
        }
    }
}

/// Shrink-wraps its child while capping maximum width (CSS `max-width`), so short inline project names
/// sit naturally between `"in "` and `"?"` while long names truncate cleanly at 250pt.
struct NewTaskMaxWidthLayout: Layout {
    let maxWidth: CGFloat

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        guard let subview = subviews.first else { return .zero }
        let cappedWidth = proposal.width.map { min($0, maxWidth) } ?? maxWidth
        let size = subview.sizeThatFits(ProposedViewSize(width: cappedWidth, height: proposal.height))
        return CGSize(width: min(size.width, cappedWidth), height: size.height)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        guard let subview = subviews.first else { return }
        subview.place(
            at: CGPoint(x: bounds.minX, y: bounds.midY),
            anchor: .leading,
            proposal: ProposedViewSize(width: bounds.width, height: bounds.height)
        )
    }
}

struct NewTaskDraftEnvironmentControl: View {
    @Environment(\.goatPalette) private var palette
    let content: NewTaskDraftPresentation.EnvironmentControlContent
    let isDisabled: Bool
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            HStack(spacing: 6) {
                Image(systemName: content.symbolName)
                    .font(.system(size: 13, weight: .medium))
                    .foregroundStyle(palette.iconMuted.color)
                    .accessibilityHidden(true)

                Text(content.displayLabel)
                    .font(.system(size: 14, weight: .regular))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .lineLimit(1)

                Image(systemName: "chevron.right")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(palette.iconMuted.color)
                    .accessibilityHidden(true)

                if !content.isConnected {
                    Circle()
                        .fill(palette.danger.color)
                        .frame(width: 6, height: 6)
                        .accessibilityHidden(true)
                }
            }
            .padding(.horizontal, 12)
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            .contentShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
        }
        .buttonStyle(GoatPlainChromeButtonStyle())
        .disabled(isDisabled)
        .opacity(isDisabled ? 0.45 : 1)
        .accessibilityLabel(content.accessibilityLabel)
    }
}

struct NewTaskDraftCompactContextRow: View {
    let hero: NewTaskDraftPresentation.HeroContent
    let environment: NewTaskDraftPresentation.EnvironmentControlContent
    let isLocked: Bool
    let onChooseProject: () -> Void
    let onChooseEnvironment: () -> Void

    var body: some View {
        HStack(spacing: 4) {
            NewTaskDraftInlineControl(
                label: hero.projectButtonLabel,
                accessibilityLabel: hero.compactProjectAccessibilityLabel,
                accessibilityHint: hero.projectAccessibilityHint,
                symbolName: "folder",
                showChevron: true,
                isDisabled: isLocked,
                action: onChooseProject
            )
            NewTaskDraftEnvironmentControl(
                content: environment,
                isDisabled: isLocked,
                action: onChooseEnvironment
            )
            Spacer(minLength: 0)
        }
        .padding(.horizontal, 8)
    }
}

struct NewTaskDraftWorkspaceRow: View {
    let workspaceMode: NewTaskWorkspaceMode
    let worktreePath: String?
    let branchName: String?
    let startFromOrigin: Bool
    let isLoadingBranches: Bool
    let isGitRepository: Bool
    let isLocked: Bool
    let onToggleMode: () -> Void
    let onChooseBranch: () -> Void

    var body: some View {
        let disabled = isLocked || !isGitRepository
        let modeLabel = NewTaskDraftPresentation.workspaceLabel(mode: workspaceMode, worktreePath: worktreePath)
        let showsBadge = NewTaskDraftPresentation.showsWorktreeBadge(mode: workspaceMode, worktreePath: worktreePath)
        let currentBranchLabel = NewTaskDraftPresentation.branchLabel(
            branchName: branchName,
            mode: workspaceMode,
            startFromOrigin: startFromOrigin,
            isLoadingBranches: isLoadingBranches
        )
        let currentBranchA11y = NewTaskDraftPresentation.branchAccessibilityLabel(
            branchName: branchName,
            mode: workspaceMode,
            startFromOrigin: startFromOrigin,
            isLoadingBranches: isLoadingBranches
        )

        HStack(spacing: 4) {
            NewTaskDraftInlineControl(
                label: modeLabel,
                accessibilityLabel: modeLabel,
                accessibilityHint: NewTaskDraftPresentation.workspaceToggleAccessibilityHint(mode: workspaceMode),
                showChevron: false,
                isDisabled: disabled,
                action: onToggleMode
            ) {
                NewTaskWorkspaceIconView(showsWorktreeBadge: showsBadge)
            }

            NewTaskDraftInlineControl(
                label: currentBranchLabel,
                accessibilityLabel: currentBranchA11y,
                accessibilityHint: nil,
                symbolName: "arrow.triangle.branch",
                showChevron: true,
                isDisabled: disabled,
                action: onChooseBranch
            )

            Spacer(minLength: 0)
        }
        .padding(.horizontal, 8)
    }
}

struct NewTaskWorkspaceIconView: View {
    @Environment(\.goatPalette) private var palette
    let showsWorktreeBadge: Bool

    var body: some View {
        ZStack(alignment: .bottomTrailing) {
            Image(systemName: "folder")
                .font(.system(size: 14, weight: .medium))
                .foregroundStyle(palette.iconMuted.color)
            if showsWorktreeBadge {
                Image(systemName: "arrow.triangle.branch")
                    .font(.system(size: 8, weight: .bold))
                    .foregroundStyle(palette.iconMuted.color)
                    .offset(x: 3, y: 2)
            }
        }
        .frame(width: 18, height: 18)
        .accessibilityHidden(true)
    }
}

struct NewTaskDraftInlineControl<Icon: View>: View {
    @Environment(\.goatPalette) private var palette
    let label: String
    let accessibilityLabel: String
    let accessibilityHint: String?
    let showChevron: Bool
    let isDisabled: Bool
    let action: () -> Void
    @ViewBuilder let icon: () -> Icon

    var body: some View {
        Button(action: action) {
            HStack(spacing: 6) {
                icon()
                Text(label)
                    .font(.system(size: 14, weight: .medium))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .lineLimit(1)
                if showChevron {
                    Image(systemName: "chevron.right")
                        .font(.system(size: 10, weight: .semibold))
                        .foregroundStyle(palette.iconMuted.color)
                        .accessibilityHidden(true)
                }
            }
            .padding(.horizontal, 8)
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            .contentShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
        }
        .buttonStyle(GoatPlainChromeButtonStyle())
        .disabled(isDisabled)
        .opacity(isDisabled ? 0.45 : 1)
        .accessibilityLabel(accessibilityLabel)
        .accessibilityHint(accessibilityHint ?? "")
    }
}

extension NewTaskDraftInlineControl where Icon == NewTaskDraftSymbolIcon {
    init(
        label: String,
        accessibilityLabel: String,
        accessibilityHint: String?,
        symbolName: String,
        showChevron: Bool,
        isDisabled: Bool,
        action: @escaping () -> Void
    ) {
        self.init(
            label: label,
            accessibilityLabel: accessibilityLabel,
            accessibilityHint: accessibilityHint,
            showChevron: showChevron,
            isDisabled: isDisabled,
            action: action
        ) {
            NewTaskDraftSymbolIcon(symbolName: symbolName)
        }
    }
}

struct NewTaskDraftSymbolIcon: View {
    @Environment(\.goatPalette) private var palette
    let symbolName: String

    var body: some View {
        Image(systemName: symbolName)
            .font(.system(size: 14, weight: .medium))
            .foregroundStyle(palette.iconMuted.color)
            .accessibilityHidden(true)
    }
}
