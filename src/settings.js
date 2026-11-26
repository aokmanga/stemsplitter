/* Impostazioni (tema, uscita audio), schede della home, Loop sezione. Usa i globali di app.js: state, loopMarker. */
(function () {
  const $ = id => document.getElementById(id);
  const root = document.documentElement;
  const store = {
    get: (k, d) => { try { return localStorage.getItem(k) || d; } catch (_) { return d; } },
    set: (k, v) => { try { localStorage.setItem(k, v); } catch (_) {} }
  };

  // ── Tema ──
  const themeSel = $('theme-select');
  themeSel.value = store.get('theme', 'light');
  themeSel.addEventListener('change', () => { root.dataset.theme = themeSel.value; store.set('theme', themeSel.value); });

  // ── Finestra impostazioni ──
  const modal = $('settings-modal');
  const close = () => modal.classList.add('hidden');
  $('btn-settings').addEventListener('click', () => modal.classList.remove('hidden'));
  $('btn-settings-close').addEventListener('click', close);
  modal.addEventListener('click', e => { if (e.target === modal) close(); });
  document.addEventListener('keydown', e => { if (e.key === 'Escape') close(); });

  // ── Schede home: Da YouTube / Da file ──
  const tabs = { yt: [$('tab-yt'), $('panel-yt')], file: [$('tab-file'), $('panel-file')] };
  function showTab(k) {
    for (const [name, [tab, panel]] of Object.entries(tabs)) {
      const on = name === k;
      tab.classList.toggle('active', on); tab.setAttribute('aria-selected', String(on));
      panel.classList.toggle('hidden', !on);
    }
    // i pulsanti "Separa N tracce" servono solo per YouTube: per un file il motore si sceglie dopo averlo aperto
    $('engine-row').classList.toggle('hidden', k !== 'yt');
  }
  $('tab-yt').addEventListener('click', () => showTab('yt'));
  $('tab-file').addEventListener('click', () => showTab('file'));
  showTab('yt');

  // ── Uscita audio ──
  const sel = $('audio-output'), note = $('audio-output-note');
  const canSink = typeof AudioContext !== 'undefined' && 'setSinkId' in AudioContext.prototype;
  window._applySink = ctx => {
    if (!canSink || !ctx) return;
    const id = store.get('audioSink', 'default');
    ctx.setSinkId(id === 'default' ? '' : id).catch(() => {});
  };
  async function fillOutputs() {
    try {
      const devs = (await navigator.mediaDevices.enumerateDevices()).filter(d => d.kind === 'audiooutput');
      const saved = store.get('audioSink', 'default');
      sel.innerHTML = '';
      const add = (v, t) => { const o = document.createElement('option'); o.value = v; o.textContent = t; sel.appendChild(o); };
      add('default', 'Predefinita del sistema');
      devs.filter(d => d.deviceId !== 'default').forEach((d, i) => add(d.deviceId, d.label || ('Uscita ' + (i + 1))));
      sel.value = [...sel.options].some(o => o.value === saved) ? saved : 'default';
    } catch (_) {}
  }
  if (!canSink) {
    sel.disabled = true;
    note.textContent = 'Su questo sistema l’uscita si sceglie dalle impostazioni audio del computer.';
  } else {
    fillOutputs();
    navigator.mediaDevices?.addEventListener?.('devicechange', fillOutputs);
    sel.addEventListener('change', () => {
      store.set('audioSink', sel.value);
      try { window._applySink(audioCtx); } catch (_) {}
    });
  }

  // ── Loop sezione: attiva/disattiva il loop della sezione in cui si trova la testina ──
  const loopBtn = $('btn-loop-section');
  function activeSection() {
    const lp = state.loop;
    if (!lp || !lp.on || lp.a == null || lp.b == null) return null;
    return (state.markers || []).find(m => Math.abs(m.t - lp.a) < 0.01 && Math.abs(markerEnd(m) - lp.b) < 0.01) || null;
  }
  window._syncLoopSection = () => loopBtn.classList.toggle('active', !!activeSection());
  loopBtn.addEventListener('click', () => {
    if (activeSection()) { $('btn-loop-clear').click(); return; }   // spegne il loop senza ripartire da capo
    const ms = state.markers || [];
    if (!ms.length) {
      loopBtn.textContent = 'Crea prima le sezioni';
      setTimeout(() => { loopBtn.textContent = 'Loop sezione'; }, 1800);
      return;
    }
    const sec = $('time-current').textContent.split(':').map(Number).reduce((x, p) => x * 60 + (p || 0), 0);
    let m = ms[0];
    for (const x of ms) if (x.t <= sec + 0.05) m = x;
    loopMarker(m);
  });

  // ── Griglia accordi riducibile ──
  const cp = $('chord-panel'), ct = $('btn-chord-toggle');
  function setChordCollapsed(c) {
    cp.classList.toggle('collapsed', c);
    ct.textContent = c ? 'Mostra griglia' : 'Nascondi griglia';
    ct.setAttribute('aria-expanded', String(!c));
    store.set('chordCollapsed', c ? '1' : '0');
    window.dispatchEvent(new Event('resize'));
  }
  ct.addEventListener('click', () => setChordCollapsed(!cp.classList.contains('collapsed')));
  setChordCollapsed(store.get('chordCollapsed', '0') === '1');

  // ── Stessa larghezza per sezioni, griglia accordi e stem (compensa la barra di scorrimento) ──
  const tc = $('tracks-container');
  function syncAlign() {
    root.style.setProperty('--sb', Math.max(0, tc.offsetWidth - tc.clientWidth) + 'px');
  }
  new MutationObserver(syncAlign).observe(tc, { childList: true });
  window.addEventListener('resize', syncAlign);
  syncAlign();
})();
