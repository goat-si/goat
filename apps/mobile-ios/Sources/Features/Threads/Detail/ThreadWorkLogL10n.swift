import Foundation

/// Words of the work log: folds, group summaries and row labels. Commands, paths, queries and an agent's own titles stay as
/// they are.
enum ThreadWorkLogL10n {
    // MARK: - Folds

    static func worked(for duration: String?, _ locale: Locale? = nil) -> String {
        guard let duration else { return GoatL10n.sourceText("Worked", locale: locale) }
        return GoatL10n.sourceText("Worked for \(duration)", locale: locale)
    }

    static func stopped(after duration: String?, _ locale: Locale? = nil) -> String {
        guard let duration else { return GoatL10n.sourceText("You stopped this response", locale: locale) }
        return GoatL10n.sourceText("You stopped after \(duration)", locale: locale)
    }

    static func continued(for duration: String?, _ locale: Locale? = nil) -> String {
        guard let duration else { return GoatL10n.sourceText("Continued", locale: locale) }
        return GoatL10n.sourceText("Continued for \(duration)", locale: locale)
    }

    static func earlierWork(_ locale: Locale? = nil) -> String { GoatL10n.sourceText("Earlier work", locale: locale) }

    static func hours(_ count: Int, _ locale: Locale?) -> String { GoatL10n.sourceText("\(count)h", locale: locale) }
    static func minutes(_ count: Int, _ locale: Locale?) -> String { GoatL10n.sourceText("\(count)m", locale: locale) }
    static func seconds(_ count: String, _ locale: Locale?) -> String { GoatL10n.sourceText("\(count)s", locale: locale) }
    static func milliseconds(_ count: Int, _ locale: Locale? = nil) -> String { GoatL10n.sourceText("\(count)ms", locale: locale) }

    // MARK: - Thoughts

    static func thought(inProgress: Bool = false, _ locale: Locale? = nil) -> String {
        inProgress ? GoatL10n.sourceText("Thinking", locale: locale) : GoatL10n.sourceText("Thought", locale: locale)
    }

    static func thoughts(_ count: Int, _ locale: Locale? = nil) -> String {
        count == 1 ? thought(locale) : GoatL10n.sourceText("Thought (×\(count))", locale: locale)
    }

    private static func thought(_ locale: Locale?) -> String { thought(inProgress: false, locale) }

    /// The live row's label, which stays English in the rows: the feed tells its states apart by it. Zen shows the agent's own
    /// line there, which stays as it is.
    static func liveRow(_ label: String, _ locale: Locale? = nil) -> String {
        if label == "Thinking" { return thought(inProgress: true, locale) }
        if label == "Waiting on a subagent" { return GoatL10n.sourceText("Waiting on a subagent", locale: locale) }
        let words = label.split(separator: " ")
        guard words.count == 4, label.hasPrefix("Waiting on "), words[3] == "subagents", let count = Int(words[2]) else { return label }
        return GoatL10n.sourceText("Waiting on \(count) subagents", locale: locale)
    }

    /// Why a row has no output or diff. The feed keeps these in English and they are translated where they are drawn.
    static func detailState(_ message: String, _ locale: Locale? = nil) -> String {
        for (start, translated) in [
            ("Couldn't load output: ", { GoatL10n.sourceText("Couldn't load output: \($0)", locale: locale) }),
            ("Couldn't load diff: ", { GoatL10n.sourceText("Couldn't load diff: \($0)", locale: locale) }),
        ] as [(String, (String) -> String)] where message.hasPrefix(start) {
            return translated(String(message.dropFirst(start.count)))
        }
        return detailStates.contains(message) ? GoatL10n.sourceText(GoatL10nSourceText(stringLiteral: message), locale: locale) : message
    }

    private static let detailStates: Set<String> = [
        "Cancelled.", "Output is no longer available.", "Couldn't load output.", "Couldn't load diff.",
        "The diff appears when this turn finishes.", "No net change to this file by the end of the turn.",
    ]

    // MARK: - Group summaries

    /// What a group did, by action. Counts of one have a text of their own.
    static func summary(_ action: ThreadFeedToolAction, count: Int, _ locale: Locale? = nil) -> String {
        switch action {
        case .read:
            count == 1 ? GoatL10n.sourceText("Read 1 file", locale: locale) : GoatL10n.sourceText("Read \(count) files", locale: locale)
        case .list:
            count == 1
                ? GoatL10n.sourceText("Listed files 1 time", locale: locale)
                : GoatL10n.sourceText("Listed files \(count) times", locale: locale)
        case .edit:
            count == 1
                ? GoatL10n.sourceText("Changed 1 file", locale: locale)
                : GoatL10n.sourceText("Changed \(count) files", locale: locale)
        case .command:
            count == 1
                ? GoatL10n.sourceText("Ran 1 command", locale: locale)
                : GoatL10n.sourceText("Ran \(count) commands", locale: locale)
        case .threadCreate:
            count == 1
                ? GoatL10n.sourceText("Created 1 thread", locale: locale)
                : GoatL10n.sourceText("Created \(count) threads", locale: locale)
        case .device:
            count == 1
                ? GoatL10n.sourceText("Used device controls 1 time", locale: locale)
                : GoatL10n.sourceText("Used device controls \(count) times", locale: locale)
        case .browser:
            count == 1
                ? GoatL10n.sourceText("Used browser 1 time", locale: locale)
                : GoatL10n.sourceText("Used browser \(count) times", locale: locale)
        case .search:
            count == 1
                ? GoatL10n.sourceText("Searched the web 1 time", locale: locale)
                : GoatL10n.sourceText("Searched the web \(count) times", locale: locale)
        case .codeSearch:
            count == 1
                ? GoatL10n.sourceText("Searched code 1 time", locale: locale)
                : GoatL10n.sourceText("Searched code \(count) times", locale: locale)
        case .other:
            count == 1 ? GoatL10n.sourceText("Used 1 tool", locale: locale) : GoatL10n.sourceText("Used \(count) tools", locale: locale)
        case .update:
            count == 1
                ? GoatL10n.sourceText("Received 1 update", locale: locale)
                : GoatL10n.sourceText("Received \(count) updates", locale: locale)
        }
    }

    static func otherActions(_ count: Int, _ locale: Locale? = nil) -> String {
        count == 1
            ? GoatL10n.sourceText("Performed 1 other action", locale: locale)
            : GoatL10n.sourceText("Performed \(count) other actions", locale: locale)
    }

    /// "Explored 2 files, 1 search": one part per action, already in order.
    static func explored(_ parts: [(action: ThreadFeedToolAction, count: Int)], _ locale: Locale? = nil) -> String {
        let phrases = parts.map { part -> String in
            switch part.action {
            case .read:
                part.count == 1 ? GoatL10n.sourceText("1 file", locale: locale) : GoatL10n.sourceText("\(part.count) files", locale: locale)
            case .list:
                part.count == 1 ? GoatL10n.sourceText("1 list", locale: locale) : GoatL10n.sourceText("\(part.count) lists", locale: locale)
            default:
                part.count == 1
                    ? GoatL10n.sourceText("1 search", locale: locale)
                    : GoatL10n.sourceText("\(part.count) searches", locale: locale)
            }
        }
        return GoatL10n.sourceText("Explored \(phrases.joined(separator: listSeparator(locale)))", locale: locale)
    }

    /// One line of phrases, "Ran 2 commands and changed 1 file". A German phrase may start with a noun, which keeps its capital.
    static func joined(_ phrases: [String], _ locale: Locale? = nil) -> String {
        let language = language(locale)
        let sentence = phrases.enumerated().map { offset, phrase in
            offset == 0 || language == .de ? phrase : phrase.prefix(1).lowercased() + phrase.dropFirst()
        }
        guard language == .en else { return sentence.joined(separator: listSeparator(locale)) }
        guard sentence.count >= 3 else { return sentence.joined(separator: " and ") }
        return sentence.dropLast().joined(separator: ", ") + ", and " + (sentence.last ?? "")
    }

    private static func language(_ locale: Locale?) -> GoatSupportedLocale {
        GoatSupportedLocale.resolve(from: locale ?? GoatL10n.activeLocale)
    }

    private static func listSeparator(_ locale: Locale?) -> String {
        switch language(locale) {
        case .ja: "、"
        case .zh: "，"
        default: ", "
        }
    }

    // MARK: - Rows

    /// A command after what became of it. Nil names no command.
    static func command(_ command: String?, _ lifecycle: ThreadFeedLifecycle, _ locale: Locale? = nil) -> String {
        guard let command else {
            return switch lifecycle {
            case .inProgress: GoatL10n.sourceText("Running command", locale: locale)
            case .failed: GoatL10n.sourceText("Failed command", locale: locale)
            case .declined: GoatL10n.sourceText("Declined command", locale: locale)
            case .stopped: GoatL10n.sourceText("Stopped command", locale: locale)
            default: GoatL10n.sourceText("Ran command", locale: locale)
            }
        }
        return switch lifecycle {
        case .inProgress: GoatL10n.sourceText("Running \(command)", locale: locale)
        case .failed: GoatL10n.sourceText("Failed \(command)", locale: locale)
        case .declined: GoatL10n.sourceText("Declined \(command)", locale: locale)
        case .stopped: GoatL10n.sourceText("Stopped \(command)", locale: locale)
        default: GoatL10n.sourceText("Ran \(command)", locale: locale)
        }
    }

    static func changed(_ file: String?, _ locale: Locale? = nil) -> String {
        guard let file else { return GoatL10n.sourceText("Changed file", locale: locale) }
        return GoatL10n.sourceText("Changed \(file)", locale: locale)
    }

    /// The first file and how many follow it.
    static func read(_ path: String, more: Int, _ locale: Locale? = nil) -> String {
        if language(locale) == .en {
            let suffix = more > 0 ? " +\(more) more" : ""
            return (path.isEmpty ? "Read file" : "Read \(path)") + suffix
        }
        guard !path.isEmpty else { return GoatL10n.sourceText("Read file", locale: locale) }
        let files = more > 0 ? GoatL10n.sourceText("\(path) +\(more) more", locale: locale) : path
        return GoatL10n.sourceText("Read \(files)", locale: locale)
    }

    static func searched(query: String?, glob: String?, target: String?, _ locale: Locale? = nil) -> String? {
        if let query, let target { return GoatL10n.sourceText("Searched \(query) in \(target)", locale: locale) }
        if let glob, let target { return GoatL10n.sourceText("Searched files \(glob) in \(target)", locale: locale) }
        if let glob { return GoatL10n.sourceText("Searched files \(glob)", locale: locale) }
        if let query { return GoatL10n.sourceText("Searched \(query)", locale: locale) }
        if let target { return GoatL10n.sourceText("Searched in \(target)", locale: locale) }
        return nil
    }

    /// Titles a computer gives its steps that are the app's own words. Any other title is somebody's text and stays.
    private static let stepTitles: Set<String> = [
        "Searched the web", "Web search", "Searched files", "Changed files", "Read file", "Tool call", "Earlier work", "Thinking",
        "Thought", "Approval requested", "Input requested", "Run interrupted", "Context handed off", "Thread forked",
        "Thread created", "Proposed plan",
    ]

    static func stepTitle(_ title: String, _ locale: Locale? = nil) -> String {
        stepTitles.contains(title)
            ? GoatL10n.sourceText(GoatL10nSourceText(stringLiteral: title), locale: locale)
            : GoatToolLabels.localized(title, locale)
    }
}
