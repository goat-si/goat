package ai.trygoat.bridge

import android.app.Application

class BridgeApplication : Application() {
    val runtime: BridgeRuntime by lazy { BridgeRuntime(this) }
}

