/* ═══════════════════════════════════════════════════════════════════
   StemSplitter — native-audio.js
   Motore audio nativo (Rust, src-tauri/src/audio.rs) al posto di Web Audio.
   Si attiva dalle Impostazioni (Motore audio → Nativo). Con "Browser" non cambia nulla.

   Come funziona: app.js continua a decodificare gli stem nel browser solo per
   onde e tonalità, ma su un contesto "offline" che non apre nessuna uscita audio.
   La riproduzione (play, pausa, loop, volumi, mute/solo) la fa Rust.
   Qui si sostituiscono le funzioni globali di app.js che toccavano l'audio.
   Velocità e tonalità (SoundTouch) si calcolano in Rust per tutti gli stem insieme, poi si suonano i buffer pronti.
═══════════════════════════════════════════════════════════════════ */
(function () {
  const $ = id => document.getElementById(id);
  const store = {
    get: (k, d) => { try { return localStorage.getItem(k) || d; } catch (_) { return d; } },
    set: (k, v) => { try { localStorage.setItem(k, v); } catch (_) {} }
  };
  const engine = store.get('audioEngine', 'browser');

  // ── Scelta del motore (Impostazioni) ──
  const sel = $('audio-engine');
  if (sel) {
    sel.value = engine;
    sel.addEventListener('change', () => {
      store.set('audioEngine', sel.value);
      location.reload(); // si ricarica la finestra: si torna alla schermata dei brani
    });
  }
  if (engine !== 'native') return;

  window._nativeAudio = true;
  const invoke = window._invoke;
  const nat = { base: 0, t0: 0, playing: false };

  // ── Contesto offline: serve solo a decodificare per le onde, nessuna uscita audio ──
  let offCtx = null;
  window.getAudioContext = function () {
    if (!offCtx) {
      const C = window.OfflineAudioContext || window.webkitOfflineAudioContext;
      offCtx = new C(2, 1, 44100);
    }
    return offCtx;
  };

  // ── Caricamento: dopo la decodifica nel browser, Rust carica gli stessi file ──
  const origLoadStems = loadStems;
  window.loadStems = async function (paths) {
    await origLoadStems(paths);
    const stems = Object.keys(state.tracks)
      .filter(k => state.tracks[k].buffer && paths[k])
      .map(k => [k, paths[k]]);
    await invoke('audio_load', { stems });
    Object.keys(state.tracks).forEach(k => window.applyGain(k));
    invoke('audio_set_master', { gain: parseFloat($('master-volume')?.value || 1) });
  };

  // ── Volumi ──
  function finalGain(key) {
    const t = state.tracks[key];
    if (!t) return 1;
    const anySolo = Object.values(state.tracks).some(x => x.solo);
    if (t.muted || (anySolo && !t.solo)) return 0;
    return t.volume;
  }
  const origApplyGain = applyGain;
  window.applyGain = function (key) {
    origApplyGain(key);
    invoke('audio_set_gain', { name: key, gain: finalGain(key) }).catch(() => {});
  };
  const origSetMasterVolume = setMasterVolume;
  window.setMasterVolume = function (val) {
    origSetMasterVolume(val);
    invoke('audio_set_master', { gain: parseFloat(val) }).catch(() => {});
  };

  // ── Orologio: Rust suona, qui si stima la posizione e la si riallinea ogni 400 ms ──
  window.currentPos = function () {
    let e = nat.playing ? nat.base + (performance.now() - nat.t0) / 1000 * (state.playRate || 1) : nat.base;
    const lp = state.loop;
    if (state.loopEngaged && lp.on && lp.a != null && lp.b != null && lp.b > lp.a && e >= lp.b) {
      e = lp.a + ((e - lp.a) % (lp.b - lp.a));
    }
    return e;
  };

  window.startPlayback = function () {
    const lp = state.loop;
    const looping = lp.on && lp.a != null && lp.b != null && lp.b > lp.a;
    const offset = state.pauseOffset;
    // il loop vale solo se si parte prima della fine del loop: se ci si sposta oltre, si esce
    const engaged = looping && offset < lp.b;
    state.loopEngaged = engaged;
    // velocità/tonalità: valgono solo se Rust ha già calcolato i buffer (renderedRate/renderedPitch)
    state.playRate = state.renderedRate || 1;
    nat.base = offset; nat.t0 = performance.now(); nat.playing = true;
    state.isPlaying = true;
    btnPlay.textContent = '⏸';
    btnPlay.classList.add('playing');
    invoke('audio_play', {
      pos: offset,
      loopA: engaged ? lp.a : -1,
      loopB: engaged ? lp.b : -1,
      loopOn: engaged,
    }).catch(err => console.error('audio_play:', err));
    tickPlayhead();
  };

  window.pausePlayback = function () {
    state.pauseOffset = currentPos();
    nat.base = state.pauseOffset; nat.playing = false;
    state.isPlaying = false;
    btnPlay.textContent = '▶';
    btnPlay.classList.remove('playing');
    if (state.animFrame) cancelAnimationFrame(state.animFrame);
    invoke('audio_pause').then(pos => {
      // posizione esatta dal motore, se nel frattempo non si è ripartiti
      if (!state.isPlaying && typeof pos === 'number') { state.pauseOffset = pos; nat.base = pos; }
    }).catch(() => {});
  };

  // usata da stopPlayback, dai salti sulla timeline e dal loop: ferma e basta
  window.stopAllSources = function () {
    nat.base = state.pauseOffset; nat.playing = false;
    invoke('audio_pause').catch(() => {});
  };

  setInterval(async () => {
    if (!state.isPlaying) return;
    try {
      const s = await invoke('audio_status');
      if (!state.isPlaying) return; // nel frattempo l'utente ha messo in pausa
      nat.base = s.pos; nat.t0 = performance.now();
      if (!s.playing) { nat.playing = false; stopPlayback(); } // fine brano
    } catch (_) {}
  }, 400);

  // ── Velocità e tonalità: SoundTouch in Rust, stessa logica di app.js (pausa, calcolo, ripresa) ──
  window.applySpeed = async function () {
    const r = state.playbackRate, p = state.pitch;
    const label = $('master-spd-label');
    const fmt = `${r.toFixed(2)}x`;
    spdJobs.forEach(j => j.cancel());
    spdJobs = [];
    const token = ++spdToken;
    if (state.isPlaying) { spdResume = true; pausePlayback(); }

    if (r === 1 && p === 0) {
      await invoke('audio_clear_render').catch(() => {});
      if (token !== spdToken) return;
      state.renderedRate = 1;
      state.renderedPitch = 0;
    } else {
      label.textContent = `${fmt} ...`;
      spdJobs = [{ cancel: () => { invoke('audio_cancel_render').catch(() => {}); } }];
      try {
        await invoke('audio_render', { tempo: r, pitch: p });
        if (token !== spdToken) return;
        state.renderedRate = r;
        state.renderedPitch = p;
      } catch (err) {
        if (token !== spdToken) return;
        console.error('Errore velocità/tonalità:', err);
        state.renderedRate = 1;
        state.renderedPitch = 0;
      }
      spdJobs = [];
      label.textContent = fmt;
    }
    if (spdResume) { spdResume = false; startPlayback(); }
  };

  // ── Interfaccia: l'uscita si segue dal sistema ──
  const sink = $('audio-output');
  if (sink) sink.disabled = true;

  // ── Avvio dell'uscita audio; se non parte si torna al motore Browser ──
  invoke('audio_init').then(s => {
    const note = $('audio-output-note');
    if (note) note.textContent = `Motore nativo attivo: segue l’uscita predefinita del sistema (${s.device}, ${s.rate} Hz).`;
  }, err => {
    store.set('audioEngine', 'browser');
    alert(`Il motore audio nativo non è partito:\n${err.message || err}\n\nTorno al motore Browser.`);
    location.reload();
  });
})();
