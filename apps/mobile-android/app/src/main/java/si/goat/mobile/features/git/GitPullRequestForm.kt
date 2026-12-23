package si.goat.mobile.features.git

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.selection.toggleable
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import java.util.concurrent.ConcurrentHashMap
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.navigation.GoatThreadRef

/**
 * What a person typed for a new pull request, by thread. The sheet closes before the computer answers and is made anew when
 * the screen turns, so the text waits here until the pull request exists.
 */
internal object GitPullRequestDrafts {
    private val drafts = ConcurrentHashMap<GoatThreadRef, Pair<String?, GitPullRequestDraft>>()

    fun of(ref: GoatThreadRef): GitPullRequestDraft = drafts[ref]?.second ?: GitPullRequestDraft()

    fun put(ref: GoatThreadRef, branch: String?, draft: GitPullRequestDraft) {
        drafts[ref] = branch to draft
    }

    /** Drops text that was written for another branch than [branch]. */
    fun keepFor(ref: GoatThreadRef, branch: String?) {
        drafts.computeIfPresent(ref) { _, kept -> kept.takeIf { it.first == null || it.first == branch } }
    }

    fun clear(ref: GoatThreadRef) {
        drafts.remove(ref)
    }
}

/** Title, description, base branch and draft state of a new pull request. The computer writes the text that is left empty. */
@Composable
internal fun GitPullRequestForm(
    draft: GitPullRequestDraft,
    /** The branch the pull request goes into when none is named; null while it is not known. */
    defaultBase: String?,
    enabled: Boolean,
    onChange: (GitPullRequestDraft) -> Unit,
) {
    val colors = GoatTheme.colors
    val title = stringResource(R.string.b25_git_pr_title)
    val body = stringResource(R.string.b25_git_pr_description)
    val base = stringResource(R.string.b25_git_pr_base)
    val optional = stringResource(R.string.b25_git_pr_generated)
    GitSheetCard {
        Field(title) {
            GitSheetTextField(
                value = draft.title,
                onValueChange = { onChange(draft.copy(title = it.take(GitPullRequestDraft.MAX_TITLE))) },
                placeholder = optional,
                accessibilityLabel = title,
                enabled = enabled,
            )
        }
        Field(body) {
            GitSheetTextField(
                value = draft.body,
                onValueChange = { onChange(draft.copy(body = it.take(GitPullRequestDraft.MAX_BODY))) },
                placeholder = optional,
                accessibilityLabel = body,
                singleLine = false,
                minLines = 4,
                enabled = enabled,
            )
        }
        Field(base) {
            GitSheetTextField(
                value = draft.baseBranch,
                onValueChange = { onChange(draft.copy(baseBranch = it.take(GitPullRequestDraft.MAX_BRANCH))) },
                placeholder = defaultBase ?: stringResource(R.string.b25_git_pr_base_default),
                accessibilityLabel = base,
                enabled = enabled,
            )
        }
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = GoatTokens.MinTouchTarget)
                .toggleable(value = draft.isDraft, enabled = enabled, role = Role.Switch) { onChange(draft.copy(isDraft = it)) },
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Text(
                text = stringResource(R.string.b25_git_pr_draft),
                style = MaterialTheme.typography.bodyLarge,
                color = colors.foreground,
                modifier = Modifier.weight(1f),
            )
            Switch(checked = draft.isDraft, onCheckedChange = null, enabled = enabled)
        }
    }
}

@Composable
private fun Field(label: String, content: @Composable () -> Unit) {
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Text(label, style = MaterialTheme.typography.labelMedium, color = GoatTheme.colors.foregroundMuted)
        content()
    }
}
