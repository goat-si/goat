import type { WidgetPresenceGateController } from "../connection/background-ergonomics";

/**
 * Publishes a widget's snapshot only while the person has that widget placed (Part 9 P9-3 battery work):
 * no timeline write, snapshot or expiry alarm for a widget nobody sees. The newest skipped snapshot is held
 * and written when the gate reads again (the app coming back to the foreground invalidates it), so a widget
 * placed in the meantime fills in without waiting for the data to change.
 */
export function createGatedWidgetPublisher<S>(
  widgetName: string,
  write: (snapshot: S) => Promise<void>,
  gate: WidgetPresenceGateController,
): (snapshot: S) => Promise<void> {
  let held: S | null = null;
  let generation = 0;
  let listening = false;

  const publish = async (snapshot: S): Promise<void> => {
    const mine = ++generation;
    held = null;
    const placed = await gate.shouldPublish(widgetName);
    // A newer snapshot started meanwhile: it decides.
    if (mine !== generation) return;
    if (!placed) {
      held = snapshot;
      listen();
      return;
    }
    await write(snapshot);
  };

  const listen = () => {
    if (listening) return;
    listening = true;
    gate.onInvalidate((name) => {
      if (name !== undefined && name !== widgetName) return;
      const snapshot = held;
      if (snapshot === null) return;
      void publish(snapshot).catch((error: unknown) => {
        console.warn(`Could not update the ${widgetName} widget`, error);
      });
    });
  };

  return publish;
}
