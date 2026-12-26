import SwiftUI

/// The long-press menu of a thread or file link in the feed (RN `useThreadFeedMarkdown.tsx:298-380`, `fileChipMenu.ts:28-87`).
/// RN's skill references (View instructions, Copy skill) have no native counterpart yet, and RN's file "Save or share" needs a
/// workspace file download the native client does not offer, so neither appears.
struct ThreadFeedLinkMenu: Equatable, Identifiable {
    enum Action: Equatable {
        case openThread(URL)
        case copyLink(String)
        case copyFullPath(String)
        case copyRelativePath(String)
        /// Opens the link exactly as a tap does (RN sends "open-file" to `onMarkdownLinkPress`,
        /// `useThreadFeedMarkdown.tsx:389-390`): media opens its viewer, a plain file the file screen.
        case open(href: String)

        var title: String { title(locale: GoatL10n.activeLocale) }

        func title(locale: Locale) -> String {
            switch self {
            case .openThread: GoatL10n.sourceText("Open thread", locale: locale)
            case .copyLink: GoatL10n.sourceText("Copy link", locale: locale)
            case .copyFullPath: GoatL10n.sourceText("Copy full path", locale: locale)
            case .copyRelativePath: GoatL10n.sourceText("Copy relative path", locale: locale)
            case .open: GoatL10n.sourceText("Open in file viewer", locale: locale)
            }
        }

        var systemImage: String {
            switch self {
            case .openThread: "text.bubble"
            case .copyLink: "link"
            case .copyFullPath, .copyRelativePath: "doc.on.doc"
            case .open: "doc.text"
            }
        }
    }

    let id: String
    let title: String
    let actions: [Action]

    /// The key a link's menu is found by: the URL form the text view reports (non-ASCII percent-encoded), else the href.
    static func lookupKey(_ href: String) -> String {
        URL(string: href)?.absoluteString ?? href
    }

    /// The menu for one link, or nil when RN offers none (web, mail and other links, and a relative path that climbs above
    /// its start, which RN's `resolveFileLinkPath` refuses, `features/files/filePath.ts:50-79`). The open action is listed
    /// only when a tap on the link opens something.
    static func menu(href: String, label: String, workspaceRoot: String?, canOpenFile: Bool, canLoadMedia: Bool = false) -> ThreadFeedLinkMenu? {
        if let url = URL(string: href), ThreadInlineMarkdownRenderer.extractThreadID(from: url) != nil {
            let title = label.trimmingCharacters(in: .whitespacesAndNewlines)
            return ThreadFeedLinkMenu(id: href, title: title.isEmpty ? GoatL10n.sourceText("Thread") : title, actions: [.openThread(url), .copyLink(href)])
        }
        guard case .file(let path, let line) = ThreadFeedLink.classify(href) else { return nil }
        guard let linkPath = normalizedLinkPath(path) else { return nil }
        let resolved = ThreadWorkspacePath.resolve(linkPath, root: workspaceRoot)
        // RN's file menu needs an absolute or workspace path; an unexpanded home path has neither (`fileChipMenu.ts:28-47`).
        if let fullPath = resolved.fullPath, ThreadWorkspacePath.isHomeRelative(fullPath) { return nil }
        var actions: [Action] = []
        if let fullPath = resolved.fullPath { actions.append(.copyFullPath(fullPath)) }
        if let relativePath = resolved.relativePath { actions.append(.copyRelativePath(relativePath)) }
        if ThreadFeedLinkTarget.resolve(path: path, line: line, canOpenFile: canOpenFile, canLoadMedia: canLoadMedia) != .inert {
            actions.append(.open(href: href))
        }
        guard let title = resolved.fullPath ?? resolved.relativePath else { return nil }
        return ThreadFeedLinkMenu(id: href, title: title, actions: actions)
    }

    /// RN `resolveFileLinkPath`: an absolute or home path as written; a relative one normalized, or nil when it climbs above
    /// its start or names nothing.
    private static func normalizedLinkPath(_ path: String) -> String? {
        if path.hasPrefix("/") { return path }
        if path.hasPrefix("~") { return path.split(separator: "/").contains("..") ? nil : path }
        if path.range(of: #"^(?:[A-Za-z]:[\\/]|\\\\)"#, options: .regularExpression) != nil { return path }
        var segments: [Substring] = []
        for segment in path.replacingOccurrences(of: "\\", with: "/").split(separator: "/") where segment != "." {
            if segment == ".." {
                guard !segments.isEmpty else { return nil }
                segments.removeLast()
            } else {
                segments.append(segment)
            }
        }
        return segments.isEmpty ? nil : segments.joined(separator: "/")
    }

    /// The menus of a paragraph's links, in order, each link once.
    static func menus(in spans: [MarkdownInlineSpan], workspaceRoot: String?, canOpenFile: Bool, canLoadMedia: Bool = false) -> [ThreadFeedLinkMenu] {
        var seen = Set<String>()
        return spans.compactMap { span in
            let link: (label: String, href: String)
            switch span {
            case .link(let label, let href), .boldLink(let label, let href), .threadReference(let label, let href): link = (label, href)
            case .inlineCode(let code):
                guard canOpenFile, let href = ThreadInlineCodePath.href(code) else { return nil }
                link = (code, href)
            default: return nil
            }
            guard seen.insert(link.href).inserted else { return nil }
            return menu(href: link.href, label: link.label, workspaceRoot: workspaceRoot, canOpenFile: canOpenFile, canLoadMedia: canLoadMedia)
        }
    }
}

extension View {
    /// Long-press menus for the links of a paragraph, one section per link, where the paragraph cannot use the selectable
    /// text view (`ThreadSelectableProseText`): a heading's font, a static render, macOS. A paragraph without such links
    /// keeps text selection.
    @ViewBuilder
    func threadFeedLinkMenus(_ menus: [ThreadFeedLinkMenu], perform: @escaping (ThreadFeedLinkMenu.Action) -> Void) -> some View {
        if menus.isEmpty {
            self
        } else {
            contextMenu {
                ForEach(menus) { menu in
                    Section(menu.title) {
                        ForEach(Array(menu.actions.enumerated()), id: \.offset) { _, action in
                            Button(action.title, systemImage: action.systemImage) { perform(action) }
                        }
                    }
                }
            }
        }
    }
}
