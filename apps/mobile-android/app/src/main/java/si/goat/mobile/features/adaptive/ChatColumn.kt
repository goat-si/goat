package si.goat.mobile.features.adaptive

import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.wrapContentWidth
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp

/**
 * The chat column (RN ThreadDetailScreen.tsx:811 contentMaxWidth = CHAT_CONTENT_MAX_WIDTH, lib/layout.ts:34): the
 * thread feed, its cards and the composer stay 760dp wide at most and centered in a wider pane; narrower panes
 * use their full width. The thread screen applies it to its feed and composer, not to its header.
 */
fun Modifier.goatChatColumn(): Modifier =
    fillMaxWidth().wrapContentWidth(Alignment.CenterHorizontally).widthIn(max = CHAT_COLUMN_MAX_WIDTH.dp).fillMaxWidth()
