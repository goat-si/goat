package ai.trygoat.bridge.access

import android.text.InputType

object PasswordFields {
    private const val MASK = InputType.TYPE_MASK_CLASS or InputType.TYPE_MASK_VARIATION
    private val PASSWORD_TYPES = setOf(
        InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_PASSWORD,
        InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_WEB_PASSWORD,
        InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD,
        InputType.TYPE_CLASS_NUMBER or InputType.TYPE_NUMBER_VARIATION_PASSWORD,
    )

    fun isPasswordType(inputType: Int): Boolean = (inputType and MASK) in PASSWORD_TYPES

    fun isPassword(node: UiNode): Boolean = node.isPassword || isPasswordType(node.inputType)
}

