package si.goat.mobile.core

/** Deterministic request fixtures for the explicit preview demo. */
internal fun previewInboxQueue(): InboxQueueSnapshot {
    val first = "host-mac-lan"
    val second = "host-cc03-ts"
    val office = "Mac Studio (Office)"
    val builder = "cc-03 (Linux Builder)"
    return InboxQueueSnapshot(items = listOf(
        InboxQueueItem("approval", InboxQueueKind.APPROVAL, first, office, "Release checks", "Run release checks",
            detail = "Run the release verification command.",
            approvalOptions = listOf(InboxApprovalOption("accept", "Allow once"),
                InboxApprovalOption("accept_session", "Allow for this session"),
                InboxApprovalOption("decline", "Decline"))),
        InboxQueueItem("question", InboxQueueKind.QUESTION, first, office, "Release checks", "Choose release settings",
            questions = listOf(InboxQuestion("channel", "Which channel?", listOf("Preview", "Stable")),
                InboxQuestion("notes", "Include release notes?", listOf("Yes", "No")))),
        InboxQueueItem("decision", InboxQueueKind.DECISION, second, builder, "Build pipeline", "Choose a build target"),
        InboxQueueItem("handoff", InboxQueueKind.HANDOFF, second, builder, "Build pipeline", "Review the build"),
        InboxQueueItem("secret", InboxQueueKind.SECRET, second, builder, "Deployment", "Sign-in code"),
    ))
}
