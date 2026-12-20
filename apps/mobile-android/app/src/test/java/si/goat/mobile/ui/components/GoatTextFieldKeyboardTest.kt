package si.goat.mobile.ui.components

import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import org.junit.Assert.assertEquals
import org.junit.Assert.assertSame
import org.junit.Test
import si.goat.mobile.designsystem.components.goatTextFieldKeyboardOptions

class GoatTextFieldKeyboardTest {

    @Test
    fun aSecureFieldAsksForAPasswordKeyboardWithoutAutocorrectAndKeepsTheCallersImeAction() {
        val options = goatTextFieldKeyboardOptions(KeyboardOptions(imeAction = ImeAction.Done), secure = true)
        assertEquals(KeyboardType.Password, options.keyboardType)
        assertEquals(false, options.autoCorrectEnabled)
        assertEquals(ImeAction.Done, options.imeAction)
    }

    @Test
    fun aPlainFieldKeepsTheCallersKeyboard() {
        val base = KeyboardOptions(keyboardType = KeyboardType.Uri)
        assertSame(base, goatTextFieldKeyboardOptions(base, secure = false))
    }
}
