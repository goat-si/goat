package si.goat.mobile.core.models

import si.goat.mobile.features.devtools.CoreValueResult

/**
 * A project as the command palette lists it (RN useProjects / EnvironmentProject: environmentId, id, title,
 * workspaceRoot, pinnedAt, archivedAt; features/keyboard/CommandPalette.tsx:520-545).
 */
data class PaletteProject(
    val environmentId: String,
    val id: String,
    val title: String,
    val workspaceRoot: String,
    val pinned: Boolean = false,
    val archived: Boolean = false,
    val card: ProjectCard? = null,
)

/** The words of a project's own card, before the app shortened them. */
data class ProjectCard(
    val title: String,
    val hasCustomTitle: Boolean,
    val repository: si.goat.mobile.core.ffi.RustSectionRepository?,
    val createdMs: Long?,
    val updatedMs: Long?,
)

/**
 * One message that matched a thread search (RN EnvironmentThreadSearchMatch from useThreadSearch,
 * state/queries.ts; the palette keeps the user and assistant sources, CommandPalette.tsx:326-333).
 */
data class ThreadMessageSearchMatch(
    val environmentId: String,
    val threadId: String,
    val messageId: String,
    /** "user", "assistant" or "title" (the host's match source). */
    val source: String,
    val snippet: String,
    val quality: Double? = null,
    val hits: Int? = null,
    /** ISO-8601 creation time of the message, when the host sends it. */
    val messageCreatedAt: String? = null,
    /** The turn of an answer. A later turn can use the id of a message again. */
    val runId: String? = null,
)

/** The not-attached failure the palette host calls return until the live client (M3-INT) implements them. */
internal val PALETTE_HOST_NOT_ATTACHED = CoreValueResult.Failure(
    message = "The command palette host calls are not attached to a live GOAT host yet.",
    isUnavailable = true,
)
