package si.goat.mobile.pen

import java.lang.ref.WeakReference

class WeakForwarder<T : Any>(target: T) {
  private val target = WeakReference(target)
  fun invoke(block: (T) -> Unit): Boolean {
    val value = target.get() ?: return false
    block(value)
    return true
  }
}
