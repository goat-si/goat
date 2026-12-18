# JNI symbol continuity & reflection lookup (M0-A Section 4): Java_expo_modules_goatterminal_GhosttyBridge_*
-keep class expo.modules.goatterminal.GhosttyBridge { native <methods>; }
-keep class expo.modules.goatterminal.GhosttyTerminalNativeBridge {
  public static expo.modules.goatterminal.GhosttyTerminalNativeBridge INSTANCE;
}
