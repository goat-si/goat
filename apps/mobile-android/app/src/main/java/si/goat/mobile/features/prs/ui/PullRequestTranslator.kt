package si.goat.mobile.features.prs.ui

import androidx.compose.runtime.Composable
import si.goat.mobile.designsystem.l10n.CopyTranslator
import si.goat.mobile.designsystem.l10n.appCopy

/** Pull request copy uses the same sentence catalog as the rest of the app. */
typealias PullRequestTranslator = CopyTranslator

@Composable
internal fun pullRequestTranslator(): PullRequestTranslator = appCopy()
