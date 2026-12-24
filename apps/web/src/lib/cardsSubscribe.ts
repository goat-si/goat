// The subscription for a reader of the cards only. HostClient.subscribe wakes on every change, streamed text included (once
// per animation frame for as long as any thread runs), and a reader that looks a card up by walking the map would walk it
// on each of those frames. subscribeCards wakes on what such a reader sees: cards, bots, catch-up and connection changes.

type Subscribe = (listener: () => void) => () => void;

/** A client that has no subscribeCards (a test double) keeps its plain subscribe. */
export function cardsSubscribeOf(client: { readonly subscribe: Subscribe; readonly subscribeCards?: Subscribe }): Subscribe {
  return client.subscribeCards ?? client.subscribe;
}
