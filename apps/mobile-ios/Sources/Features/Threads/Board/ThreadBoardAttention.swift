import Foundation

/// Facts about a post that only the rest of the board can tell: the number it replies to, and whether its author still
/// waits for an answer (RN boardPresentation.ts mobileAttention).
enum ThreadBoardAttention {
    static func linked(_ posts: [ThreadBoardPost], members: [ThreadBoardMember]) -> [ThreadBoardPost] {
        let seqByID = Dictionary(posts.map { ($0.id, $0.seq) }, uniquingKeysWith: { _, latest in latest })
        var isPresent: [String: Bool] = [:]
        for member in members {
            let isActive = member.isActive && member.status != .departed
            isPresent[member.id] = isActive || isPresent[member.id] == true
        }
        var lastDone: [String: Int] = [:]
        for post in posts where post.kind == .done { lastDone[post.authorID] = max(lastDone[post.authorID] ?? 0, post.seq) }

        var next = posts
        var liveRoots = Set<String>()
        for index in next.indices {
            let post = next[index]
            if let parent = post.replyToEventID.flatMap({ seqByID[$0] }) { next[index].replyToSeq = parent }
            // Without a member row only the post itself knows.
            let hasLeft = isPresent[post.authorID].map { !$0 }
            let isDone = lastDone[post.authorID].map { $0 > post.seq } ?? false
            next[index].isAuthorDepartedOrDone = isDone || (hasLeft ?? post.isAuthorDepartedOrDone)
            if post.needsAttention, post.isEmergency || !next[index].isAuthorDepartedOrDone {
                liveRoots.insert(post.rootEventID ?? post.id)
            }
        }
        for index in next.indices {
            next[index].isConversationLive = liveRoots.contains(next[index].rootEventID ?? next[index].id)
        }
        return next
    }

    /// Whether adding this post can change what is known about other posts.
    static func affectsOthers(_ post: ThreadBoardPost) -> Bool {
        post.kind == .done || post.isUrgent || post.kind == .question || post.kind == .urgent
    }
}
