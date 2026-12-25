import SwiftUI

/// What the thread shows for a Git action from the header (RN `GitActionProgressOverlay.tsx:15-95` with
/// `Toast.tsx:48-110` in single-line mode).
public struct ThreadGitProgressPresentation: Equatable, Sendable {
    public enum Tone: Equatable, Sendable { case running, success, failure }

    public var tone: Tone
    /// The toast's `message` (the label alone); RN announces it on iOS (`Toast.tsx:61-63`).
    public var label: String
    /// The single line: "label: description" (`Toast.tsx:55-58`).
    public var line: String
    /// "Open PR" / "Open MR" when the finished action created or updated one (`GitActionProgressOverlay.tsx:54-57`).
    public var openLabel: String?
    public var prUrl: String?
    /// Only a failure shows the close button; success dismisses itself after 5 s (`:80-81`).
    public var showsDismiss: Bool
    /// Accessibility escape dismisses only a finished result (`:69-72`).
    public var escapeDismisses: Bool

    @MainActor public static func resolve(_ progress: ThreadGitActionProgress, now: Date = Date()) -> Self? {
        switch progress {
        case .idle:
            return nil
        case .running(let label, let startedAt, let lastOutputLine):
            let description = lastOutputLine ?? ThreadGitActionFeedbackStore.formatElapsedDescription(startedAt: startedAt, now: now)
            return Self(tone: .running, label: label, description: description, prUrl: nil)
        case .success(let title, let description, let prUrl):
            return Self(tone: .success, label: title, description: description, prUrl: prUrl)
        case .failure(let message):
            return Self(tone: .failure, label: message.title, description: message.description.map { GitL10n.displayedMessage($0, locale: GoatL10n.activeLocale) }, prUrl: nil)
        }
    }

    init(tone: Tone, label: String, description: String?, prUrl: String?) {
        let trimmed = label.trimmingCharacters(in: .whitespacesAndNewlines)
        let message = trimmed.isEmpty ? GoatL10n.sourceText("Source control") : GitL10n.displayedNotice(trimmed, locale: GoatL10n.activeLocale)
        self.tone = tone
        self.label = message
        if let description, !description.isEmpty { line = "\(message): \(description)" } else { line = message }
        self.prUrl = prUrl
        openLabel = prUrl.map { GoatL10n.sourceText("Open \(Self.terminology(forChangeRequestURL: $0).shortLabel)") }
        showsDismiss = tone == .failure
        escapeDismisses = tone != .running
    }

    /// RN `sourceControlClients.findByChangeRequestUrl(url) ?? get(undefined)`: GitLab says MR, everything else PR.
    static func terminology(forChangeRequestURL url: String) -> ChangeRequestTerminology {
        let lowered = url.lowercased()
        return lowered.contains("gitlab") || lowered.contains("/-/merge_requests/") ? .mergeRequest : .pullRequest
    }

    /// RN plays a notification haptic only when a running action finishes (`GitActionProgressOverlay.tsx:31-41`).
    public static func haptic(from old: ThreadGitActionProgress, to new: ThreadGitActionProgress) -> GoatHapticEvent? {
        guard case .running = old else { return nil }
        switch new {
        case .success: return .confirmAction
        case .failure: return .errorNotice
        case .idle, .running: return nil
        }
    }

    /// Open PR from the toast. When the in-app route refuses the URL the toast says so, as the header's View PR
    /// does with its alert (`ThreadChromeDestinations.swift:178-180`), so the button never does nothing.
    @MainActor
    static func open(_ url: String, with opener: (String) -> Bool, store: ThreadGitActionFeedbackStore, thread: GoatThreadRef) {
        guard !opener(url) else { return }
        let terms = terminology(forChangeRequestURL: url)
        store.recordFailure(title: GoatL10n.sourceText("Unable to open \(terms.shortLabel)"), description: nil, for: thread)
    }

    /// RN `openPullRequest ? openPullRequest(url) : tryOpenExternalUrl(url)` (`GitActionProgressOverlay.tsx:43-50`),
    /// and RN's openPullRequest itself opens the URL when native routing cannot (`useOpenPullRequest.ts:23-36`): Open PR
    /// opens the URL outside the app without an in-app opener or when the in-app route refuses it (P15C-11).
    static func opener(inApp: ((String) -> Bool)?, external: @escaping (URL) -> Void) -> (String) -> Bool {
        return { url in
            if inApp?(url) == true { return true }
            guard let target = URL(string: url) else { return false }
            external(target)
            return true
        }
    }
}

/// The Git action toast, 8 pt under the thread header and 12 pt in from each side (RN `inset-x-3`, `top: headerHeight + 8`).
struct ThreadGitProgressOverlay: View {
    let thread: GoatThreadRef
    let store: ThreadGitActionFeedbackStore
    /// Opens the created pull request in the app (`ThreadGitChromeActions.openChangeRequest`); nil hides Open PR.
    let openChangeRequest: ((String) -> Bool)?
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.openURL) private var openURL

    var body: some View {
        let progress = store.progress(for: thread)
        ZStack {
            if case .running = progress {
                // The elapsed "Running for Ns" line advances while the action runs.
                TimelineView(.periodic(from: .now, by: 1)) { context in toast(progress, now: context.date) }
            } else {
                toast(progress, now: Date())
            }
        }
        .allowsHitTesting(progress != .idle)
        .animation(reduceMotion ? nil : .easeOut(duration: 0.2), value: progress == .idle)
        // RN announces the toast when it mounts as well as when its message changes (`Toast.tsx:60-62`).
        .onAppear {
            if let label = ThreadGitProgressPresentation.resolve(progress)?.label {
                AccessibilityNotification.Announcement(label).post()
            }
        }
        .onChange(of: progress) { old, new in
            if let event = ThreadGitProgressPresentation.haptic(from: old, to: new) { GoatHaptics.shared.trigger(event) }
            if let label = ThreadGitProgressPresentation.resolve(new)?.label,
               ThreadGitProgressPresentation.resolve(old)?.label != label {
                AccessibilityNotification.Announcement(label).post()
            }
        }
    }

    @ViewBuilder
    private func toast(_ progress: ThreadGitActionProgress, now: Date) -> some View {
        if let presentation = ThreadGitProgressPresentation.resolve(progress, now: now) {
            ThreadGitProgressToast(
                presentation: presentation,
                openChangeRequest: { url in
                    let opener = ThreadGitProgressPresentation.opener(inApp: openChangeRequest, external: { openURL($0) })
                    ThreadGitProgressPresentation.open(url, with: opener, store: store, thread: thread)
                    return true
                },
                onDismiss: { store.dismiss(for: thread) }
            )
            .transition(.opacity)
        }
    }
}

private struct ThreadGitProgressToast: View {
    let presentation: ThreadGitProgressPresentation
    let openChangeRequest: ((String) -> Bool)?
    let onDismiss: () -> Void
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.colorScheme) private var colorScheme

    private static let radius: CGFloat = 31

    var body: some View {
        HStack(spacing: 12) {
            if presentation.tone == .running {
                // The line already says the action is running; the spinner is not a separate VoiceOver stop.
                ProgressView().controlSize(.regular).accessibilityHidden(true)
            } else {
                Image(systemName: presentation.tone == .failure ? "exclamationmark.triangle" : "checkmark.circle")
                    .font(.system(size: 20))
                    .foregroundStyle(presentation.tone == .failure ? palette.danger.color : palette.icon.color)
                    .accessibilityHidden(true)
            }
            Text(presentation.line)
                .font(.footnote.weight(.semibold))
                .foregroundStyle(palette.foreground.color)
                .lineLimit(1)
                .frame(maxWidth: .infinity, alignment: .leading)
            if let openLabel = presentation.openLabel, let url = presentation.prUrl, let open = openChangeRequest {
                GoatSecondaryButton(openLabel) { _ = open(url) }
                    .fixedSize()
            }
            if presentation.showsDismiss {
                // RN IconButton is a 48 pt target (`IconButton.tsx:25`); the glyph keeps its size.
                Button(action: onDismiss) {
                    Image(systemName: "xmark")
                        .font(.system(size: 15, weight: .semibold))
                        .foregroundStyle(palette.foreground.color)
                        .frame(width: 48, height: 48)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(GoatL10n.sourceText("Dismiss message", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
            }
        }
        .padding(12)
        .modifier(ThreadGitToastSurface(radius: Self.radius))
        .shadow(color: .black.opacity(colorScheme == .dark ? 0.22 : 0.08), radius: 8)
        .accessibilityElement(children: .contain)
        .modifier(EscapeDismiss(enabled: presentation.escapeDismisses, onDismiss: onDismiss))
    }
}

/// RN `GlassSurface`: Liquid Glass on iOS 26, the system material below.
private struct ThreadGitToastSurface: ViewModifier {
    let radius: CGFloat

    func body(content: Content) -> some View {
        #if os(iOS)
        if #available(iOS 26.0, *) {
            content.glassEffect(.regular, in: RoundedRectangle(cornerRadius: radius, style: .continuous))
        } else {
            content.background(.regularMaterial, in: RoundedRectangle(cornerRadius: radius, style: .continuous))
        }
        #else
        content.background(.regularMaterial, in: RoundedRectangle(cornerRadius: radius, style: .continuous))
        #endif
    }
}

private struct EscapeDismiss: ViewModifier {
    let enabled: Bool
    let onDismiss: () -> Void

    func body(content: Content) -> some View {
        if enabled {
            content.accessibilityAction(.escape, onDismiss)
        } else {
            content
        }
    }
}
