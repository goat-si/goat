import Foundation

/// Words of the live view. What a phone shows is in all nine languages (RemoteBrowserL10n.Key).
public enum RemoteBrowserL10n {
    private static func pick(_ en: GoatL10nSourceText, ko: String, locale: Locale) -> String {
        GoatL10n.sourceText(en, ko: ko, locale: locale)
    }

    public static func defaultMachineLabel(locale: Locale = GoatL10n.activeLocale) -> String {
        string(.thisMachine, locale: locale)
    }

    public static func stopDisclosure(
        machineName: String?,
        locale: Locale = GoatL10n.activeLocale
    ) -> String {
        let trimmed = machineName?.trimmingCharacters(in: .whitespacesAndNewlines)
        let machine = (trimmed?.isEmpty == false) ? trimmed! : defaultMachineLabel(locale: locale)
        return pick(
            "Stop pauses all agent control of browsers, screens and devices on \(machine) right away. The conversation keeps going. Tap Resume when ready.",
            ko: "\(machine)의 브라우저, 화면 및 모바일 기기에 대한 모든 에이전트 제어를 즉시 중지해요. 대화는 계속되며 준비되면 재개를 눌러 다시 시작할 수 있어요.",
            locale: locale
        )
    }

    public static func stopDisclosure(
        machine: String,
        locale: Locale = GoatL10n.activeLocale
    ) -> String {
        stopDisclosure(machineName: machine, locale: locale)
    }

    public static func browserStoppedNotice(
        canResume: Bool,
        locale: Locale = GoatL10n.activeLocale
    ) -> String {
        if canResume {
            return pick(
                "Browser control stopped. The conversation keeps going. Tap Resume when ready.",
                ko: "브라우저 제어가 중지되었어요. 대화는 계속되며 준비되면 재개를 눌러 다시 시작할 수 있어요.",
                locale: locale
            )
        }
        return string(.browserStopped, locale: locale)
    }

    public static func resumeButtonTitle(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Resume", ko: "재개", locale: locale)
    }

    public static func resumingTitle(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Resuming…", ko: "재개하는 중…", locale: locale)
    }

    public static func resumeActionLabel(
        surface: RemoteBrowserSurface,
        locale: Locale = GoatL10n.activeLocale
    ) -> String {
        switch surface {
        case .browser:
            return pick("Resume browser control", ko: "브라우저 제어 재개", locale: locale)
        case .desktop:
            return pick("Resume computer use", ko: "컴퓨터 제어 재개", locale: locale)
        }
    }

    public static func resumedFeedback(
        surface: RemoteBrowserSurface,
        locale: Locale = GoatL10n.activeLocale
    ) -> String {
        switch surface {
        case .browser:
            return pick("Browser control resumed.", ko: "브라우저 제어를 재개했어요.", locale: locale)
        case .desktop:
            return pick("Computer use resumed.", ko: "컴퓨터 제어를 재개했어요.", locale: locale)
        }
    }

    public static func resumeFailed(
        surface: RemoteBrowserSurface,
        error: any Error,
        locale: Locale = GoatL10n.activeLocale
    ) -> String {
        if let serviceError = error as? RemoteBrowserServiceError {
            if case let .refused(reason, message) = serviceError {
                let lowerReason = reason.lowercased()
                if lowerReason == "permission_denied" || lowerReason == "not_authorized" || lowerReason == "local_ui_only" {
                    return pick(
                        "This host rejected remote resume (\(message)). Resume from GOAT on desktop.",
                        ko: "호스트가 원격 재개를 허용하지 않았어요(\(message)). 데스크톱 GOAT에서 재개하세요.",
                        locale: locale
                    )
                }
                let trimmed = message.trimmingCharacters(in: .whitespacesAndNewlines)
                if !trimmed.isEmpty { return trimmed }
            }
            let trimmed = serviceError.message.trimmingCharacters(in: .whitespacesAndNewlines)
            if !trimmed.isEmpty { return trimmed }
        }
        switch surface {
        case .browser:
            return pick("Could not resume browser control.", ko: "브라우저 제어를 재개할 수 없었어요.", locale: locale)
        case .desktop:
            return pick("Could not resume computer use.", ko: "컴퓨터 제어를 재개할 수 없었어요.", locale: locale)
        }
    }

    public static func closeTabTitle(locale: Locale = GoatL10n.activeLocale) -> String { string(.closeTab, locale: locale) }
    public static func closingTabTitle(locale: Locale = GoatL10n.activeLocale) -> String { string(.closingTab, locale: locale) }

    public static func closeTabFailed(
        error: any Error,
        locale: Locale = GoatL10n.activeLocale
    ) -> String {
        if let serviceError = error as? RemoteBrowserServiceError {
            let trimmed = serviceError.message.trimmingCharacters(in: .whitespacesAndNewlines)
            if !trimmed.isEmpty { return trimmed }
        }
        return string(.closeTabFailed, locale: locale)
    }

    /// The thread float's close mark: it hides the preview on this phone only.
    public static func hidePreview(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Hide browser preview", ko: "브라우저 미리보기 숨기기", locale: locale)
    }

    /// VoiceOver value of the float's "+N" badge.
    public static func floatMoreTabs(_ count: Int, locale: Locale = GoatL10n.activeLocale) -> String {
        count == 1
            ? pick("1 more agent tab", ko: "에이전트 탭 1개 더 있음", locale: locale)
            : pick("\(count) more agent tabs", ko: "에이전트 탭 \(count)개 더 있음", locale: locale)
    }

    /// The confirmation before a tab closes on the computer.
    public static func closeTabConfirmTitle(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Close this tab on the computer?", ko: "컴퓨터에서 이 탭을 닫을까요?", locale: locale)
    }

    public static func closeTabConfirmMessage(
        machineName: String?,
        locale: Locale = GoatL10n.activeLocale
    ) -> String {
        let trimmed = machineName?.trimmingCharacters(in: .whitespacesAndNewlines)
        let machine = (trimmed?.isEmpty == false) ? trimmed! : defaultMachineLabel(locale: locale)
        return pick(
            "The agent's tab closes in the browser on \(machine). Its page cannot be brought back from here.",
            ko: "\(machine)의 브라우저에서 에이전트 탭이 닫혀요. 여기서는 그 페이지를 다시 열 수 없어요.",
            locale: locale
        )
    }

    public static func collapseViewLabel(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Hide view", ko: "접기", locale: locale)
    }

    public static func personalPcTabExplainer(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("PC browser tab — close on computer", ko: "내 컴퓨터 탭은 PC에서 닫기", locale: locale)
    }

    public static func agentTabBadge(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Agent tab", ko: "에이전트 탭", locale: locale)
    }

    public static func unknownTabBadge(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Browser tab", ko: "브라우저 탭", locale: locale)
    }

    public static func closeNamedTabLabel(_ title: String, locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Close \(title)", ko: "\(title) 닫기", locale: locale)
    }

    public static func closeAllAgentTabsLabel(_ count: Int, locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Close all agent tabs (\(count))", ko: "에이전트 탭 모두 닫기 (\(count))", locale: locale)
    }

    public static func closeAllAgentTabsConfirmTitle(_ count: Int, locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Close \(count) agent tabs on the computer?", ko: "컴퓨터에서 에이전트 탭 \(count)개를 모두 닫을까요?", locale: locale)
    }

    public static func closeAllAgentTabsConfirmMessage(
        machineName: String?,
        locale: Locale = GoatL10n.activeLocale
    ) -> String {
        let trimmed = machineName?.trimmingCharacters(in: .whitespacesAndNewlines)
        let machine = (trimmed?.isEmpty == false) ? trimmed! : defaultMachineLabel(locale: locale)
        return pick(
            "All agent browser tabs on \(machine) will close. Personal computer tabs stay open.",
            ko: "\(machine)의 에이전트 브라우저 탭이 모두 닫혀요. 내 컴퓨터 탭은 그대로 유지돼요.",
            locale: locale
        )
    }

    public static func copiedURLNotice(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Copied URL", ko: "주소를 복사했어요", locale: locale)
    }

    public static func copyPageURLAccessibility(host: String, locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Copy page address \(host)", ko: "\(host) 주소 복사", locale: locale)
    }

    public static func openInBrowserLabel(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Open in browser", ko: "브라우저에서 열기", locale: locale)
    }

    public static func resetZoomLabel(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Reset zoom to 100%", ko: "확대 100%로 되돌리기", locale: locale)
    }

    public static func controllingActivePill(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Controlling", ko: "제어 중", locale: locale)
    }

    public static func releaseShortLabel(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Release", ko: "놓기", locale: locale)
    }

    public static func showPreviewLabel(locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Show preview", ko: "미리보기 다시 보기", locale: locale)
    }

    public static func browserOpenStatus(_ count: Int, locale: Locale = GoatL10n.activeLocale) -> String {
        pick("Browser open (\(count))", ko: "브라우저 열림 (\(count))", locale: locale)
    }
}
