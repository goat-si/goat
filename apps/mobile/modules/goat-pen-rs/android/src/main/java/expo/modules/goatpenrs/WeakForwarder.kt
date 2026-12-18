package expo.modules.goatpenrs

import java.lang.ref.WeakReference

internal class WeakForwarder<T : Any>(target: T) {
  private val target = WeakReference(target)
  fun invoke(block: (T) -> Unit): Boolean {
    val value = target.get() ?: return false
    block(value)
    return true
  }
}
