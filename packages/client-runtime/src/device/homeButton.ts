// @effect-diagnostics globalDate:off - The device transport runs outside Effect.
// Generic over the caller's button union (stream.ts's DeviceHardwareButton; the web's stream adds controlCenter), so it
// forwards every button it does not turn into the app switcher unchanged.
export function doubleTapHome<Button extends string>(
  send: (button: Button | "appSwitcher") => void,
): (button: Button) => void {
  let lastHomePress = -Infinity;
  return (button: Button) => {
    const now = Date.now();
    const doubleHome = button === "home" && now - lastHomePress < 400;
    lastHomePress = button === "home" && !doubleHome ? now : -Infinity;
    send(doubleHome ? "appSwitcher" : button);
  };
}
