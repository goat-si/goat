import { test } from 'node:test';
import { strict as assert } from 'node:assert';
import { readFileSync } from 'node:fs';
import vm from 'node:vm';

// Runs the hidden page of an Android Live Voice call against a fake microphone and peer. The script is the one the app ships.
const source = readFileSync(
  new URL('../apps/mobile-android/app/src/main/java/si/goat/mobile/features/voice/live/LiveVoiceWebRtcPage.kt', import.meta.url),
  'utf8',
);
const script = source.split('private const val LIVE_MEDIA_SCRIPT = """')[1]?.split('"""')[0];
assert(script, 'The page script moved');

class Track {
  enabled = true;
  readyState = 'live';
  onended: (() => void) | null = null;
  stop() {
    this.readyState = 'ended';
  }
  /** The phone takes the microphone away. */
  ends() {
    this.readyState = 'ended';
    this.onended?.();
  }
}

type Opening = { give: () => Track; refuse: (name: string) => void };

/** Lets everything the page has started so far finish. */
const settle = () => new Promise<void>((resolve) => setImmediate(resolve));

async function openPage() {
  const events: Record<string, unknown>[] = [];
  const openings: Opening[] = [];
  const sender = { track: null as Track | null, onReplace: () => {}, async replaceTrack(track: Track) { this.track = track; this.onReplace(); } };
  const audio = { muted: false, paused: false, srcObject: null as unknown, async play() { this.paused = false; } };
  const getUserMedia = () =>
    new Promise((resolve, reject) => {
      openings.push({
        give: () => {
          const track = new Track();
          resolve({ getAudioTracks: () => [track], getTracks: () => [track] });
          return track;
        },
        refuse: (name) => reject(Object.assign(new Error(name), { name })),
      });
    });
  class Peer {
    connectionState = 'connected';
    createDataChannel() { return { close() {}, readyState: 'open', send() {} }; }
    addTrack(track: Track) { sender.track = track; return sender; }
    async createOffer() { return { sdp: 'v=0' }; }
    async setLocalDescription() {}
    async setRemoteDescription() {}
    close() {}
  }
  class Context {
    state = 'running';
    createMediaStreamSource() { return { connect() {} }; }
    createAnalyser() { return { getFloatTimeDomainData() {} }; }
    async resume() { this.state = 'running'; }
    async close() {}
  }
  const window = {
    GoatLiveMedia: {
      postMessage(raw: string) {
        const event = JSON.parse(raw);
        if (!('rms' in event)) events.push(event);
      },
    },
    addEventListener() {},
  };
  const page = vm.createContext({
    window, navigator: { mediaDevices: { getUserMedia } }, RTCPeerConnection: Peer, AudioContext: Context,
    document: { querySelector: () => audio, addEventListener() {}, visibilityState: 'visible' },
    setInterval: () => 1, clearInterval() {},
  });
  vm.runInContext(script!.replace('__READS_PROVIDER__', 'false').replace('__PROVIDER_EVENTS__', '[]'), page);
  const first = openings[0]!.give();
  await settle();
  const command = (value: object) => vm.runInContext('goatLiveCommand(' + JSON.stringify(JSON.stringify(value)) + ')', page);
  command({ answer: 'v=0', mute: false, speaker: true, cut: false });
  await settle();
  events.length = 0;
  return { events, openings, sender, audio, first, command };
}

test('unmute takes a new microphone when the old one ended', async () => {
  const { events, openings, sender, first, command } = await openPage();
  command({ mute: true });
  first.ends();
  await settle();
  assert.deepEqual([openings.length, events], [1, []], 'a muted call goes on and opens nothing');
  command({ mute: false });
  const next = openings[1]!.give();
  await settle();
  assert.equal(sender.track, next);
  assert.equal(next.enabled, true);
  assert.deepEqual(events, []);
});

test('unmute keeps a microphone that works', async () => {
  const { openings, audio, command } = await openPage();
  command({ mute: true });
  audio.srcObject = {};
  audio.paused = true;
  command({ mute: false });
  await settle();
  assert.equal(openings.length, 1);
  assert.equal(audio.paused, false, 'the replies play again');
});

test('an open call takes a new microphone once, then says that it has none', async () => {
  const { events, openings, first, command } = await openPage();
  first.ends();
  const second = openings[1]!.give();
  await settle();
  second.ends();
  await settle();
  assert.equal(openings.length, 2);
  assert.deepEqual(events, [{ microphone: false }]);
  command({ mute: true });
  command({ mute: false });
  assert.equal(openings.length, 3, 'unmute tries again');
});

test('a microphone that ends before it is in use is not taken for a working one', async () => {
  const { events, openings, sender, first, command } = await openPage();
  command({ mute: true });
  first.ends();
  command({ mute: false });
  sender.onReplace = () => sender.track!.ends();
  openings[1]!.give();
  await settle();
  openings[2]!.give();
  await settle();
  assert.equal(openings.length, 3);
  assert.deepEqual(events, [{ microphone: false }]);
});

test('a busy microphone leaves the call muted', async () => {
  const { events, openings, first, command } = await openPage();
  command({ mute: true });
  first.ends();
  command({ mute: false });
  openings[1]!.refuse('NotReadableError');
  await settle();
  assert.deepEqual(events, [{ microphone: false }]);
});

test('a microphone the peer does not take is not taken for a working one', async () => {
  const { events, openings, sender, first, command } = await openPage();
  command({ mute: true });
  first.ends();
  command({ mute: false });
  sender.onReplace = () => { throw new Error('refused'); };
  const unused = openings[1]!.give();
  await settle();
  assert.equal(unused.readyState, 'ended');
  assert.deepEqual(events, [{ microphone: false }]);
  sender.onReplace = () => {};
  command({ mute: true });
  command({ mute: false });
  const next = openings[2]!.give();
  await settle();
  assert.equal(sender.track, next);
  assert.equal(next.enabled, true);
});

test('a mute while the microphone opens holds', async () => {
  const { openings, first, command } = await openPage();
  command({ mute: true });
  first.ends();
  command({ mute: false });
  command({ mute: true });
  const next = openings[1]!.give();
  await settle();
  assert.equal(next.enabled, false);
  command({ mute: false });
  assert.equal(next.enabled, true);
  assert.equal(openings.length, 2);
});

test('a call that ended leaves no microphone open', async () => {
  const { events, openings, first, command } = await openPage();
  first.ends();
  command({ stop: true });
  const late = openings[1]!.give();
  await settle();
  assert.equal(late.readyState, 'ended');
  assert.deepEqual(events, []);
});
