package si.goat.mobile.features.demo

import androidx.annotation.StringRes
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.outlined.Devices
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatHeaderCircleButton
import si.goat.mobile.designsystem.components.GoatLibraryCard
import si.goat.mobile.designsystem.components.GoatLibraryRow
import si.goat.mobile.designsystem.components.GoatListSectionHeader
import si.goat.mobile.designsystem.components.GoatPrimaryButton
import si.goat.mobile.designsystem.components.GoatProviderGlyph
import si.goat.mobile.designsystem.components.GoatSwitchRow
import si.goat.mobile.designsystem.components.GoatTextField
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatType
import si.goat.mobile.features.threads.ProviderApprovalDecision
import si.goat.mobile.features.threads.detail.MarkdownMessageBody
import si.goat.mobile.features.threads.detail.ThreadPendingApprovalCard
import si.goat.mobile.features.threads.resolveApprovalPresentation

@Composable
internal fun DemoPageView(page: DemoPage, state: DemoModeState, session: DemoModeSession) = when (page) {
    is DemoPage.Bot -> DemoConversation(
        title = demoBotName(page.bot), subtitle = stringResource(page.bot.aboutRes), id = page.bot.name, samples = page.bot.messages, state = state, session = session,
        leading = { DemoFace(page.bot, small = true) },
    )
    is DemoPage.Thread -> DemoConversation(
        title = stringResource(page.thread.titleRes), subtitle = page.thread.project, id = page.thread.name, samples = page.thread.messages, state = state, session = session,
    ) {
        if (page.thread == DemoThread.SIGN_IN) item {
            when (state.runsTests) {
                null -> DemoApproval(session)
                true -> DemoNote(R.string.demo_tests_passed)
                false -> DemoNote(R.string.demo_tests_declined)
            }
        }
    }
    is DemoPage.Document -> Column(Modifier.fillMaxSize()) {
        DemoPageHeader(stringResource(page.document.titleRes), stringResource(page.document.kindRes), session::back)
        DemoList(PaddingValues(), Modifier.navigationBarsPadding()) { item { DemoMarkdown(stringResource(page.document.textRes)) } }
    }
    DemoPage.Settings -> DemoSettings(state, session)
}

@Composable
private fun DemoPageHeader(title: String, subtitle: String?, onBack: () -> Unit, leading: (@Composable () -> Unit)? = null) {
    val colors = GoatTheme.colors
    Row(
        Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 4.dp),
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        GoatHeaderCircleButton(Icons.AutoMirrored.Rounded.ArrowBack, stringResource(R.string.action_back), onBack)
        leading?.invoke()
        Column(Modifier.weight(1f)) {
            Text(
                title, Modifier.semantics { heading() }, style = GoatType.RowTitle, color = colors.foreground,
                maxLines = 2, overflow = TextOverflow.Ellipsis,
            )
            if (subtitle != null) Text(subtitle, style = GoatType.Caption, color = colors.foregroundMuted, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
    }
}

@Composable
private fun DemoConversation(
    title: String,
    subtitle: String,
    id: String,
    samples: List<DemoMessage>,
    state: DemoModeState,
    session: DemoModeSession,
    leading: (@Composable () -> Unit)? = null,
    afterSamples: LazyListScope.() -> Unit = {},
) {
    var draft by remember(id) { mutableStateOf("") }
    Column(Modifier.fillMaxSize().imePadding()) {
        DemoPageHeader(title, subtitle, session::back, leading)
        DemoList(PaddingValues(), Modifier.weight(1f)) {
            items(samples) { DemoMessageRow(it) }
            afterSamples()
            items(state.typed[id].orEmpty()) { DemoMessageRow(it) }
        }
        Row(
            Modifier.fillMaxWidth().navigationBarsPadding().padding(horizontal = 16.dp, vertical = 8.dp),
            verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            GoatTextField(draft, { draft = it }, stringResource(R.string.demo_message), Modifier.weight(1f), singleLine = false, maxLines = 4)
            GoatPrimaryButton(stringResource(R.string.action_send), enabled = draft.isNotBlank(), onClick = {
                session.say(id, draft)
                draft = ""
            })
        }
    }
}

@Composable
private fun DemoMessageRow(message: DemoMessage) {
    val text = message.textRes?.let { stringResource(it) } ?: message.typed
    if (!message.isFromPerson) return DemoMarkdown(text)
    Box(Modifier.fillMaxWidth(), contentAlignment = Alignment.CenterEnd) {
        Text(
            text, Modifier.widthIn(max = 420.dp).padding(start = 40.dp).background(GoatTheme.colors.groupedCard, RoundedCornerShape(18.dp))
                .padding(horizontal = 14.dp, vertical = 10.dp),
            style = GoatType.Body, color = GoatTheme.colors.foreground,
        )
    }
}

@Composable
private fun DemoMarkdown(text: String) {
    val clipboard = LocalClipboardManager.current
    MarkdownMessageBody(markdown = text, onCopyCode = { clipboard.setText(AnnotatedString(it)) })
}

@Composable
private fun DemoNote(@StringRes text: Int) = Text(stringResource(text), style = GoatType.Body, color = GoatTheme.colors.foregroundMuted)

/** The app's own approval card. The answer changes the demo and nothing else. */
@Composable
internal fun DemoApproval(session: DemoModeSession) = ThreadPendingApprovalCard(
    approval = DemoSamples.runTests,
    presentation = resolveApprovalPresentation(DemoSamples.runTests),
    canOperateThread = true,
    responding = false,
    closed = false,
    onRespond = { session.answerTests(it == ProviderApprovalDecision.ACCEPT || it == ProviderApprovalDecision.ACCEPT_FOR_SESSION) },
)

@Composable
private fun DemoSettings(state: DemoModeState, session: DemoModeSession) = Column(Modifier.fillMaxSize()) {
    DemoPageHeader(stringResource(R.string.settings_title), null, session::back)
    DemoList(PaddingValues(), Modifier.navigationBarsPadding()) {
        item { GoatListSectionHeader(stringResource(R.string.settings_suite_computers)) }
        item {
            GoatLibraryRow(stringResource(R.string.demo_computer), stringResource(R.string.common_online)) {
                Icon(Icons.Outlined.Devices, contentDescription = null, tint = GoatTheme.colors.foregroundMuted, modifier = Modifier.size(20.dp))
            }
        }
        item { GoatListSectionHeader(stringResource(R.string.settings_suite_providers)) }
        items(DemoSamples.providers) { provider ->
            GoatLibraryRow(provider, stringResource(R.string.b23_prov_signed_in)) { GoatProviderGlyph(provider = provider, modelId = "", size = 20.dp) }
        }
        item { GoatListSectionHeader(stringResource(R.string.notifications_title)) }
        item {
            GoatLibraryCard {
                GoatSwitchRow(stringResource(R.string.demo_setting_alerts), state.tellsWhenNeeded, session::setTellsWhenNeeded)
            }
        }
        item { Text(stringResource(R.string.demo_settings_note), style = GoatType.Caption, color = GoatTheme.colors.foregroundMuted) }
        item { GoatPrimaryButton(stringResource(R.string.demo_pair), session::exit, Modifier.padding(top = 8.dp), fullWidth = true) }
    }
}
