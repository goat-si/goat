import SwiftUI

/// Where the links in a request's words lead.
struct InboxMarkdownLinks {
    var openThread: @MainActor (String) -> Void
    /// Nil draws a link to a file without a tap.
    var openFile: (@MainActor @Sendable (String, Int?) -> Void)?

    init(openThread: @escaping @MainActor (String) -> Void, openFile: (@MainActor @Sendable (String, Int?) -> Void)? = nil) {
        self.openThread = openThread
        self.openFile = openFile
    }

    /// Links in what the thread asked. A linked thread may live on another computer, and a file is in the asking thread's folder.
    @MainActor
    init(routes: InboxRoutes, threadID: String, machineID: String) {
        openThread = { linked in
            if let openLinked = routes.openLinkedThread { openLinked(linked, machineID, threadID) } else { routes.openThread(linked, machineID) }
        }
        openFile = threadID.isEmpty ? nil : routes.openFile?(GoatThreadRef(environmentId: machineID, threadId: threadID))
    }
}

/// A question's or decision's words as Markdown, with links that open: a thread, a file of the asking thread, or the web.
/// The details of an approval stay plain text, because the person has to read the exact command.
struct InboxMarkdownText: View {
    let markdown: String
    var isMuted = false
    let links: InboxMarkdownLinks

    var body: some View {
        ThreadMarkdownRendererView(markdown: markdown, isMutedProse: isMuted, insideBorderedSurface: true, onOpenThreadReference: links.openThread)
            .environment(\.goatOpenFeedFile, links.openFile)
            .frame(maxWidth: .infinity, alignment: .leading)
    }
}
