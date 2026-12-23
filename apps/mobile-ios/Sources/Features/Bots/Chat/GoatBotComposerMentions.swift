import Foundation

/// The draft keeps a picked thread or capability as a link, which is what the bot needs. The message box shows it as a
/// mention with its name, as the thread composer does.
extension GoatBotFullViewModel: ComposerMentionDrafting {
    var storedDraft: String {
        get { composerText }
        set { composerText = newValue }
    }

    /// What the message box shows and edits. Trigger ranges are offsets in this text.
    var shownComposerText: String {
        get { composerMentions.shown(for: composerText).text }
        set { composerText = composerMentions.draft(forShown: newValue, replacing: composerText) }
    }
}
