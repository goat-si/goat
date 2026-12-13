// Adapted from apps/desktop/src/tray/trayResidency.test.ts @ 916b5ccc1b2.
import { it } from 'node:test';
import assert from 'node:assert/strict';
import { closeOutcome, statusNotifierHostAvailable, type CloseContext, type WatcherBus } from './trayResidency.ts';
it('only hides or probes when the icon can restore the window', () => {
  const context: CloseContext = {platform:'win32', iconShown:true, quitting:false, sessionEnding:false};
  assert.equal(closeOutcome(context), 'hide');
  assert.equal(closeOutcome({...context, platform:'linux'}), 'probe');
  assert.equal(closeOutcome({...context, platform:'darwin'}), 'close');
  assert.equal(closeOutcome({...context, quitting:true}), 'close');
  assert.equal(closeOutcome({...context, sessionEnding:true}), 'close');
  assert.equal(closeOutcome({...context, iconShown:false}), 'close');
});
it('checks the panel and disconnects, including timeout and late connection', async () => {
  let disconnected = 0;
  const bus: WatcherBus = {onError: () => {}, hostRegistered: async () => true, disconnect: () => { disconnected++; }};
  assert.equal(await statusNotifierHostAvailable(async () => bus), true);
  assert.equal(disconnected, 1);
  let connect!: (bus: WatcherBus) => void;
  assert.equal(await statusNotifierHostAvailable(() => new Promise(resolve => {connect = resolve;}), 5), false);
  connect(bus);
  await Promise.resolve();
  assert.equal(disconnected, 2);
});

it('hides Windows and allows a later quit; Linux closes when no host is available', async () => {
  const { attachCloseToTray } = await import('./trayResidency.ts');
  let listener: (event: {preventDefault(): void}) => void = () => {};
  let hidden = 0, closed = 0, quitting = false;
  const window = {on: (_event: 'close', fn: typeof listener) => {listener = fn;}, isDestroyed: () => false,
    hide: () => {hidden++;}, close: () => {let prevented = false; listener({preventDefault: () => {prevented = true;}}); if (!prevented) closed++;}};
  attachCloseToTray(window, {context: () => ({platform:'win32', iconShown:true, quitting, sessionEnding:false}), hostAvailable: async () => true});
  window.close();
  assert.equal(hidden, 1);
  quitting = true;
  window.close();
  assert.equal(closed, 1);
  attachCloseToTray(window, {context: () => ({platform:'linux', iconShown:true, quitting:false, sessionEnding:false}), hostAvailable: async () => false});
  window.close();
  await Promise.resolve();
  assert.equal(closed, 2);
});

it('treats bus errors, rejected probes and non-boolean answers as unavailable', async () => {
  let disconnects = 0;
  const bus = (value: unknown): WatcherBus => ({onError: () => {}, hostRegistered: async () => value, disconnect: () => {disconnects++;}});
  assert.equal(await statusNotifierHostAvailable(async () => bus('true')), false);
  assert.equal(await statusNotifierHostAvailable(async () => {throw new Error('no bus');}), false);
  assert.equal(await statusNotifierHostAvailable(async () => ({...bus(false), hostRegistered: async () => {throw new Error('no service');}})), false);
  assert.equal(disconnects, 2);
});

it('honors menuBarResidencyEnabled across darwin, win32, and linux', () => {
  const base: CloseContext = { platform: 'darwin', iconShown: true, quitting: false, sessionEnding: false };
  assert.equal(closeOutcome({ ...base, menuBarResidencyEnabled: true }), 'hide');
  assert.equal(closeOutcome({ ...base, menuBarResidencyEnabled: false }), 'close');
  assert.equal(closeOutcome({ ...base, menuBarResidencyEnabled: true, quitting: true }), 'close');
  assert.equal(closeOutcome({ ...base, menuBarResidencyEnabled: true, iconShown: false }), 'close');
  assert.equal(closeOutcome({ ...base, menuBarResidencyEnabled: true, sessionEnding: true }), 'close');

  assert.equal(closeOutcome({ ...base, platform: 'win32', menuBarResidencyEnabled: false }), 'close');
  assert.equal(closeOutcome({ ...base, platform: 'linux', menuBarResidencyEnabled: false }), 'close');
  assert.equal(closeOutcome({ ...base, platform: 'win32', menuBarResidencyEnabled: true }), 'hide');
  assert.equal(closeOutcome({ ...base, platform: 'linux', menuBarResidencyEnabled: true }), 'probe');
});

it('hides darwin to menu bar when enabled and emits the first-close notice exactly once', async () => {
  const { attachCloseToTray } = await import('./trayResidency.ts');
  const { DESKTOP_TEXT_EN } = await import('../i18n/desktopText.ts');
  const FIRST_CLOSE_NOTICE_TEXT = DESKTOP_TEXT_EN.residencyNotice;

  let listener: (event: { preventDefault(): void }) => void = () => {};
  let hidden = 0;
  let closed = 0;
  let hideCallbacks = 0;
  let menuBarResidencyEnabled = true;
  let noticeState = { residencyEnabled: true, firstCloseNoticeShown: false };
  const notices: string[] = [];

  const window = {
    on: (_event: 'close', fn: typeof listener) => {
      listener = fn;
    },
    isDestroyed: () => false,
    hide: () => {
      hidden++;
    },
    close: () => {
      let prevented = false;
      listener({
        preventDefault: () => {
          prevented = true;
        },
      });
      if (!prevented) closed++;
    },
  };

  attachCloseToTray(window, {
    context: () => ({
      platform: 'darwin',
      iconShown: true,
      quitting: false,
      sessionEnding: false,
      menuBarResidencyEnabled,
    }),
    hostAvailable: async () => true,
    onHideToMenuBar: () => {
      hideCallbacks++;
    },
    residencyNotice: {
      getState: () => noticeState,
      setState: (next) => {
        noticeState = next;
      },
      onFirstCloseNotice: ({ noticeText }) => {
        notices.push(noticeText);
      },
    },
  });

  // First close hides and emits the one-time notice.
  window.close();
  assert.equal(hidden, 1);
  assert.equal(closed, 0);
  assert.equal(hideCallbacks, 1);
  assert.deepEqual(notices, [FIRST_CLOSE_NOTICE_TEXT]);
  assert.equal(noticeState.firstCloseNoticeShown, true);

  // Second close still hides, without repeating the one-time notice.
  window.close();
  assert.equal(hidden, 2);
  assert.equal(closed, 0);
  assert.equal(hideCallbacks, 2);
  assert.deepEqual(notices, [FIRST_CLOSE_NOTICE_TEXT]);

  // Disabling residency closes normally without hiding or emitting another notice.
  menuBarResidencyEnabled = false;
  window.close();
  assert.equal(hidden, 2);
  assert.equal(closed, 1);
  assert.equal(hideCallbacks, 2);
  assert.deepEqual(notices, [FIRST_CLOSE_NOTICE_TEXT]);
});

it('closes win32 and linux normally without hiding or probing when menuBarResidencyEnabled is false', async () => {
  const { attachCloseToTray } = await import('./trayResidency.ts');

  for (const platform of ['win32', 'linux'] as const) {
    let listener: (event: { preventDefault(): void }) => void = () => {};
    let hidden = 0;
    let closed = 0;
    let probed = 0;
    const window = {
      on: (_event: 'close', fn: typeof listener) => {
        listener = fn;
      },
      isDestroyed: () => false,
      hide: () => {
        hidden++;
      },
      close: () => {
        let prevented = false;
        listener({
          preventDefault: () => {
            prevented = true;
          },
        });
        if (!prevented) closed++;
      },
    };

    attachCloseToTray(window, {
      context: () => ({
        platform,
        iconShown: true,
        quitting: false,
        sessionEnding: false,
        menuBarResidencyEnabled: false,
      }),
      hostAvailable: async () => {
        probed++;
        return true;
      },
    });

    window.close();
    await Promise.resolve();
    assert.equal(hidden, 0);
    assert.equal(closed, 1);
    assert.equal(probed, 0);
  }
});

it('closes the window instead of trapping probing=true when the Linux StatusNotifier probe rejects or throws', async () => {
  const { attachCloseToTray } = await import('./trayResidency.ts');
  for (const hostAvailable of [
    () => Promise.reject(new Error('dbus unavailable')),
    () => { throw new Error('sync dbus failure'); },
  ]) {
    let listener: (event: { preventDefault(): void }) => void = () => {};
    let closed = 0;
    const window = {
      on: (_event: 'close', fn: typeof listener) => { listener = fn; },
      isDestroyed: () => false,
      hide: () => { throw new Error('must not hide when probe fails'); },
      close: () => {
        let prevented = false;
        listener({ preventDefault: () => { prevented = true; } });
        if (!prevented) closed += 1;
      },
    };
    attachCloseToTray(window, {
      context: () => ({ platform: 'linux', iconShown: true, quitting: false, sessionEnding: false }),
      hostAvailable,
    });
    window.close();
    await Promise.resolve();
    assert.equal(closed, 1);
  }
});
