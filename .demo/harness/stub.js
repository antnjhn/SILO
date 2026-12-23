/* Harness-only Tauri IPC + gamepad stub. Never shipped: it is copied to
   src/renderer/__harness_stub.js for the visual run and deleted afterwards. */
(function () {
  function canvasUrl(paint, w, h, transparent) {
    const c = document.createElement('canvas');
    c.width = w; c.height = h;
    paint(c.getContext('2d'), w, h);
    return c.toDataURL(transparent ? 'image/png' : 'image/jpeg');
  }

  function wallpaper(a, b, c) {
    return canvasUrl((ctx, w, h) => {
      const g = ctx.createLinearGradient(0, 0, w, h);
      g.addColorStop(0, a); g.addColorStop(0.55, b); g.addColorStop(1, c);
      ctx.fillStyle = g; ctx.fillRect(0, 0, w, h);
      ctx.globalAlpha = 0.25;
      for (let i = 0; i < 60; i += 1) {
        ctx.fillStyle = i % 2 ? '#ffffff' : '#000000';
        ctx.beginPath();
        ctx.arc(Math.random() * w, Math.random() * h, Math.random() * 40 + 8, 0, Math.PI * 2);
        ctx.fill();
      }
    }, 320, 180, false);
  }

  function logo(text) {
    return canvasUrl((ctx, w, h) => {
      ctx.clearRect(0, 0, w, h);
      ctx.fillStyle = '#ffffff';
      ctx.font = '600 34px Segoe UI, sans-serif';
      ctx.textAlign = 'center';
      ctx.textBaseline = 'middle';
      ctx.fillText(text, w / 2, h / 2);
    }, 420, 120, true);
  }

  const wall1 = wallpaper('#3a1208', '#8c2f14', '#f0a24b');
  const wall2 = wallpaper('#04201f', '#0d4c48', '#58c8b8');
  const wall3 = wallpaper('#1a0524', '#4a0f52', '#c25fd6');

  const GAMES = [
    {
      id: 'g-ac', name: 'Assassin’s Creed', exePath: 'C:/Games/AC/AC.exe',
      wallpaper: wall1, logoPath: logo('ASSASSIN’S CREED'),
      savePath: 'C:/Users/harness/Saved Games/AC', launchTarget: 'C:/Games/AC/AC.exe',
      playtimeMinutes: 245, uncertainPlaytimeMinutes: 0, sessionCount: 4,
      lastPlayed: new Date(Date.now() - 86400000).toISOString(), status: 'Playing',
      favorite: false, installed: true,
    },
    {
      id: 'g-cp', name: 'Cyberpunk 2077', exePath: 'C:/Games/CP2077/bin/x64/Cyberpunk2077.exe',
      wallpaper: wall2, logoPath: logo('CYBERPUNK 2077'),
      savePath: 'C:/Users/harness/Saved Games/CD Projekt Red/Cyberpunk 2077', launchTarget: 'C:/Games/CP2077/bin/x64/Cyberpunk2077.exe',
      playtimeMinutes: 1130, uncertainPlaytimeMinutes: 0, sessionCount: 12,
      lastPlayed: new Date().toISOString(), status: 'Playing', favorite: true, installed: true,
    },
    {
      id: 'g-ex', name: 'Expedition 33', exePath: 'C:/Games/EX33/EX33.exe',
      wallpaper: wall3, logoPath: logo('EXPEDITION 33'),
      savePath: 'C:/Users/harness/Saved Games/EX33', launchTarget: 'C:/Games/EX33/EX33.exe',
      playtimeMinutes: 95, uncertainPlaytimeMinutes: 0, sessionCount: 2,
      lastPlayed: new Date(Date.now() - 604800000).toISOString(), status: 'Playing',
      favorite: false, installed: true,
    },
  ];

  const SETTINGS = {
    showGameTitles: false, closeBehaviour: 'askEveryTime', sgdbApiKey: '',
    discoveryEnabled: false, forceMotion: false, dynamicAccent: true,
  };

  const answers = {
    get_games: () => GAMES,
    get_settings: () => SETTINGS,
    set_settings: () => SETTINGS,
    get_discovery_state: () => ({ folders: [], enabled: false, configured: true }),
    discover_games: () => [],
    art_status: () => ({ running: false, done: 0, total: 0 }),
    get_display_info: () => ({ width: 1920, height: 1080, scaleFactor: 1, monitors: [] }),
    list_sessions: () => [],
    get_all_backups: () => [],
    get_game_backups: () => [],
    list_library_snapshots: () => [],
    verify_save_backups: () => ({ ok: true, checked: 0, failures: [] }),
    check_for_update: () => ({ available: false, current: '0.5.5', latest: '0.5.5' }),
    validate_sgdb_key: () => true,
    survey_save_folders: () => ({ folders: [] }),
    update_game: () => GAMES[0],
    confirm_close: () => null,
  };

  const invoke = (cmd) => {
    const answer = answers[cmd];
    if (!answer) return Promise.resolve(null);
    try {
      return Promise.resolve(answer());
    } catch (error) {
      return Promise.reject(error);
    }
  };

  window.__TAURI__ = {
    core: { invoke, convertFileSrc: (p) => p, transformCallback: (cb) => cb },
    event: { listen: () => Promise.resolve(() => {}), emit: () => Promise.resolve() },
    window: { getCurrentWindow: () => ({}) },
    app: { getVersion: () => Promise.resolve('0.5.5') },
  };

  /* ── A single virtual pad so the real poll loop drives the real mapping ── */
  const pad = {
    id: 'harness pad (standard)', index: 0, connected: true, mapping: 'standard',
    axes: [0, 0, 0, 0],
    buttons: Array.from({ length: 17 }, () => ({ pressed: false, value: 0, touched: false })),
    vibrationActuator: null,
  };
  Object.defineProperty(navigator, 'getGamepads', {
    configurable: true,
    value: () => [pad],
  });
  window.__pad = pad;
  window.__press = (index, on) => {
    pad.buttons[index].pressed = !!on;
    pad.buttons[index].value = on ? 1 : 0;
  };
  window.__axis = (index, value) => { pad.axes[index] = value; };
  window.__tap = (index, ms) => {
    window.__press(index, true);
    setTimeout(() => window.__press(index, false), ms || 70);
  };
  /* Right stick nudges: hold past the deadzone for a few frames, then release. */
  window.__stick = (axis, value, ms) => {
    window.__axis(axis, value);
    setTimeout(() => window.__axis(axis, 0), ms || 200);
  };

  /* The first-run setup is a separate flow; this harness starts past it. */
  window.addEventListener('load', () => {
    const hide = () => {
      const overlay = document.getElementById('onboarding-overlay');
      if (overlay) overlay.classList.add('hidden');
      document.body.classList.remove('onboarding-open');
    };
    hide();
    setTimeout(hide, 60);
    setTimeout(hide, 400);
  });
}());
