package expo.modules.goatpenrs.core

import si.goat.mobile.pen.GoatPenChannelResolver

fun resolvePenChannel(packageName: String, explicitChannel: String? = null): PenChannel =
  if (GoatPenChannelResolver.isDevChannel(packageName, explicitChannel)) PenChannel.DEV else PenChannel.RELEASE
