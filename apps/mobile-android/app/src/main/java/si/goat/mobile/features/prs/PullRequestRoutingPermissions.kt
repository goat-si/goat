package si.goat.mobile.features.prs

import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.features.pairing.pairing.PullRequestRouting

/** Routing choices an older version of the app kept somewhere else. */
internal interface EarlierPullRequestRouting {
    fun choice(environmentId: String): PullRequestRouting?
    fun forget(environmentId: String)
}

/**
 * What the person let each computer share about pull requests. Settings, the Connections page and every pull request call
 * read and write it here (iOS DevicePullRequestRoutingStore).
 */
internal class PullRequestRoutingPermissions(
    private val read: (environmentId: String) -> PullRequestRouting,
    private val write: suspend (environmentId: String, routing: PullRequestRouting) -> CoreActionResult,
) {
    fun of(environmentId: String): PullRequestRouting = read(environmentId)

    suspend fun set(environmentId: String, routing: PullRequestRouting): CoreActionResult = write(environmentId, routing)

    /** Whether [destinationId] may do for [originId] what that computer cannot do now. Both have to allow it (iOS isRoutingAllowed). */
    fun allows(originId: String, destinationId: String, isWrite: Boolean): Boolean =
        permits(of(originId), isWrite) && permits(of(destinationId), isWrite)

    private fun permits(routing: PullRequestRouting, isWrite: Boolean): Boolean =
        if (isWrite) routing == PullRequestRouting.READ_WRITE else routing != PullRequestRouting.OFF

    companion object {
        /** Before the saved computers are there, nothing is shared and nothing can be saved. */
        val NotAttached = PullRequestRoutingPermissions(
            read = { PullRequestRouting.OFF },
            write = { _, _ -> CoreActionResult.Unavailable("Saved computers are not attached.") },
        )
    }
}
