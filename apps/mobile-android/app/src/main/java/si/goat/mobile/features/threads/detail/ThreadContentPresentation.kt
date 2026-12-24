package si.goat.mobile.features.threads.detail

import si.goat.mobile.features.threads.ThreadDetailSnapshot

enum class ThreadSyncStatus { EMPTY, CACHED, SYNCHRONIZING, READY }

/**
 * What the body of a thread shows. The connection is a value of its own ([link]) beside it: it changes labels and notices, and
 * never what is on screen.
 */
sealed interface ThreadContentPresentation {
    val link: ThreadLinkPresentation

    /** Messages. [requestsConfirmed] is false while they are saved ones: a request among them may be answered already. */
    data class Ready(
        override val link: ThreadLinkPresentation = ThreadLinkPresentation(),
        val requestsConfirmed: Boolean = true,
    ) : ThreadContentPresentation

    data class Loading(override val link: ThreadLinkPresentation = ThreadLinkPresentation()) : ThreadContentPresentation

    /** No messages, and none on their way. [detail] is technical and only leaves through Copy details. */
    data class Unavailable(
        val problem: ThreadLoadProblem,
        val detail: String? = null,
        override val link: ThreadLinkPresentation = ThreadLinkPresentation(),
    ) : ThreadContentPresentation
}

/** False while the requests on screen are saved ones. Nobody answers those: the computer may have closed them since. */
internal val ThreadContentPresentation.confirmsRequests: Boolean get() = (this as? ThreadContentPresentation.Ready)?.requestsConfirmed != false

/** True for anything a load, the cache or the person's own unsent message put into the thread. An empty thread counts too. */
internal fun ThreadDetailSnapshot?.hasContent(): Boolean =
    this != null && (hasLoadedHistory || items.isNotEmpty() || outbox.isNotEmpty())

/** Blueprint 4.1. Messages on screen only go away when the computer says the thread is gone. */
internal fun projectThreadContentPresentation(
    hasContent: Boolean,
    loadError: String?,
    signals: ThreadOpenSignals,
    link: ThreadLinkPresentation = ThreadLinkPresentation(signals.label),
    /** The computer began the log anew, and these rows are still those of the old one. */
    isOutdated: Boolean = false,
): ThreadContentPresentation {
    val problem = signals.record?.problem
    return when {
        problem == ThreadLoadProblem.DELETED -> ThreadContentPresentation.Unavailable(problem, signals.record.detail, link)
        hasContent -> ThreadContentPresentation.Ready(link, requestsConfirmed = signals.record?.isUnconfirmed != true && !isOutdated)
        signals.link == ThreadLink.SIGN_IN || problem == ThreadLoadProblem.SIGN_IN ->
            ThreadContentPresentation.Unavailable(ThreadLoadProblem.SIGN_IN, signals.record?.detail, link)
        signals.isDownLong -> ThreadContentPresentation.Unavailable(ThreadLoadProblem.NOTHING_SAVED, link = link)
        signals.load != ThreadLoadAge.NONE || signals.link != ThreadLink.UP -> ThreadContentPresentation.Loading(link)
        // The connection is back, and with it the next try.
        problem == ThreadLoadProblem.CONNECTION_LOST -> ThreadContentPresentation.Loading(link)
        problem != null -> ThreadContentPresentation.Unavailable(problem, signals.record.detail, link)
        loadError != null -> ThreadContentPresentation.Unavailable(ThreadLoadProblem.HOST_ERROR, loadError, link)
        else -> ThreadContentPresentation.Loading(link)
    }
}

fun canRetryThreadContentPresentation(presentation: ThreadContentPresentation) =
    presentation is ThreadContentPresentation.Unavailable &&
        presentation.problem != ThreadLoadProblem.DELETED && presentation.problem != ThreadLoadProblem.SIGN_IN
