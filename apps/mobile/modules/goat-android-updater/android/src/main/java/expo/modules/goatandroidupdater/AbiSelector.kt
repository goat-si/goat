package expo.modules.goatandroidupdater

import android.os.Build

object AbiSelector {
  fun getSupportedAbis(): List<String> = Build.SUPPORTED_ABIS.toList()

  /** Walks the device's supported ABIs in Android preference order and picks the first available match. */
  fun selectBestAbi(supportedAbis: List<String>, availableAbis: Set<String>): String? {
    return supportedAbis.firstOrNull { abi -> abi in availableAbis }
  }
}
