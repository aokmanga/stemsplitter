// Pulsante di recupero audio: ricrea il motore audio senza riavviare l'app,
// mantenendo posizione, volumi, mute/solo e riprendendo la riproduzione.
(function () {
  if (window._nativeAudio) return; // con il motore nativo il pulsante non serve
  const bar = document.querySelector('.transport-controls');
  if (!bar) return;

  const btn = document.createElement('button');
  btn.className = 'transport-btn';
  btn.id = 'btn-audio-recover';
  btn.textContent = '🔊';
  btn.title = 'Recupera audio (ricrea il motore audio)';
  bar.appendChild(btn);

  function paint() {
    const s = audioCtx ? audioCtx.state : 'closed';
    btn.style.opacity = s === 'running' ? '.6' : '1';
    btn.style.outline = s === 'running' ? '' : '2px solid #e5484d';
    btn.title = `Recupera audio (stato: ${s})`;
  }

  function watch(ctx) {
    ctx.onstatechange = paint;
    paint();
  }

  async function recover() {
    btn.disabled = true;
    try {
      const wasPlaying = state.isPlaying;
      if (wasPlaying) pausePlayback(); // salva pauseOffset

      const old = audioCtx;
      const Ctx = window.AudioContext || window.webkitAudioContext;
      const ctx = new Ctx();
      audioCtx = ctx;
      watch(ctx);

      // Nuovo master + nuovi gain per ogni traccia (i buffer restano gli stessi)
      state.masterGain = ctx.createGain();
      state.masterGain.gain.value = parseFloat(document.getElementById('master-volume')?.value || 1);
      state.masterGain.connect(ctx.destination);

      const anySolo = Object.values(state.tracks).some(t => t.solo);
      Object.values(state.tracks).forEach(t => {
        t.sourceNode = null;
        t.gainNode = ctx.createGain();
        const g = t.muted || (anySolo && !t.solo) ? 0 : t.volume;
        t.gainNode.gain.value = g;
        t.gainNode.connect(state.masterGain);
      });

      if (old && old.state !== 'closed') { try { await old.close(); } catch (_) {} }
      if (ctx.state !== 'running') { try { await ctx.resume(); } catch (_) {} }

      if (wasPlaying) startPlayback();
    } catch (err) {
      alert('Recupero audio non riuscito:\n' + (err.message || err));
    } finally {
      btn.disabled = false;
      paint();
    }
  }

  // Un solo clic: riavvia il processo audio di WebKit, poi ricrea il motore audio
  btn.addEventListener('click', async () => {
    btn.disabled = true;
    try {
      await window._invoke('restart_audio_process');
      await new Promise(r => setTimeout(r, 1500));
    } catch (e) {
      console.warn('restart_audio_process:', e);
    }
    await recover();
  });
  if (audioCtx) watch(audioCtx);
  // Il contesto viene creato al primo caricamento: ricontrolla ogni secondo lo stato
  setInterval(paint, 1000);
  if (navigator.mediaDevices) navigator.mediaDevices.addEventListener('devicechange', paint);
})();
