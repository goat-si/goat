package si.goat.mobile.features.liveview.remotebrowser

import si.goat.mobile.R
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Icon
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

/** The keys an on-screen keyboard has no place for, in one row under the text field. */
@Composable
internal fun RemoteBrowserKeyRow(onKey: (RemoteBrowserKey) -> Unit, modifier: Modifier = Modifier) {
    val colors = GoatTheme.colors
    Row(
        modifier = modifier.fillMaxWidth().horizontalScroll(rememberScrollState()),
        horizontalArrangement = Arrangement.spacedBy(6.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        for (key in RemoteBrowserKey.entries) {
            val label = stringResource(key.label)
            Surface(
                onClick = { onKey(key) },
                shape = RoundedCornerShape(10.dp),
                color = colors.groupedCard,
                border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                modifier = Modifier.size(GoatTokens.MinTouchTarget).semantics { contentDescription = label },
            ) {
                Box(contentAlignment = Alignment.Center) {
                    if (key.icon != null) {
                        Icon(key.icon, contentDescription = null, tint = colors.foreground, modifier = Modifier.size(18.dp))
                    } else {
                        Text(stringResource(R.string.b25_a4_key_esc), maxLines = 1, fontSize = 13.sp, lineHeight = 18.sp, fontWeight = FontWeight.Medium, color = colors.foreground)
                    }
                }
            }
        }
    }
}
