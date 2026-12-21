package si.goat.mobile.designsystem.components

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import si.goat.mobile.designsystem.theme.GoatTheme

/** RN features/goat-bot/MobileBotColorField.tsx:32-70. */
@Composable
fun GoatProfileColorSwatch(label: String, color: Color?, checked: Boolean, enabled: Boolean, onClick: () -> Unit) {
    val theme = GoatTheme.colors
    Box(Modifier.size(44.dp).clickable(enabled = enabled, role = Role.RadioButton, onClick = onClick)
        .semantics { contentDescription = label; selected = checked }.padding(6.dp).clip(CircleShape)
        .background(color ?: theme.groupedCard).border(if (checked) 2.dp else 1.dp, theme.foreground, CircleShape),
        contentAlignment = Alignment.Center) {
        if (checked) Text("✓", color = if (color == null) theme.foreground else Color.White)
    }
}
