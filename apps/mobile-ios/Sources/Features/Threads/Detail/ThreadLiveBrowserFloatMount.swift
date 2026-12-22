import SwiftUI

struct ThreadLiveBrowserFloatMount {
    static func shouldMount(
        hasService: Bool, canOpen: Bool, isLoaded: Bool, isDraft: Bool, isOffline: Bool, threadID: String
    ) -> Bool { false }

    static func hasBrowserWork(_ feed: ThreadFeedSource?) -> Bool { false }
}
