/* Primo avvio e "Installa o ripara i motori": esegue scripts/install-env.sh dal backend e ne mostra l'avanzamento. */
(function () {
  const $ = id => document.getElementById(id);
  const invoke = window._invoke, listen = window._listen;
  const modal = $('setup-modal');
  let running = false, finished = false, firstRun = false;

  function setBar(p) { $('setup-bar').style.width = Math.max(0, Math.min(100, p)) + '%'; }

  function openSetup(first, st) {
    firstRun = first; running = false; finished = false;
    $('setup-title').textContent = first ? 'Prepariamo StemSplitter' : 'Motori di separazione';
    $('setup-e4').checked = first || !(st && st.e4);
    $('setup-e6').checked = first || !(st && st.e6);
    $('setup-e4-have').textContent = st && st.e4 ? '(già installato)' : '';
    $('setup-e6-have').textContent = st && st.e6 ? '(già installato)' : '';
    $('setup-choose').classList.remove('hidden');
    $('setup-progress').classList.add('hidden');
    $('setup-error').classList.add('hidden');
    $('btn-setup-go').textContent = 'Installa';
    $('btn-setup-go').disabled = false;
    $('btn-setup-close').classList.toggle('hidden', first);
    setBar(0);
    modal.classList.remove('hidden');
  }

  async function start() {
    if (finished) { modal.classList.add('hidden'); try { checkDemucs(); } catch (_) {} return; }
    const comps = [];
    if ($('setup-e4').checked) comps.push('4');
    if ($('setup-e6').checked) comps.push('6');
    if (!comps.length) { $('setup-error').textContent = 'Scegli almeno un motore.'; $('setup-error').classList.remove('hidden'); return; }
    running = true;
    $('btn-setup-go').disabled = true;
    $('btn-setup-close').classList.add('hidden');
    $('setup-choose').classList.add('hidden');
    $('setup-error').classList.add('hidden');
    $('setup-progress').classList.remove('hidden');
    $('setup-step').textContent = 'Avvio…'; $('setup-line').textContent = ''; setBar(2);
    try {
      await invoke('env_install', { components: comps });
      finished = true; running = false;
      setBar(100);
      $('setup-step').textContent = 'Tutto pronto!';
      $('setup-line').textContent = '';
      $('btn-setup-go').textContent = 'Inizia';
      $('btn-setup-go').disabled = false;
    } catch (err) {
      running = false;
      $('setup-progress').classList.add('hidden');
      $('setup-choose').classList.remove('hidden');
      $('setup-error').textContent = String(err);
      $('setup-error').classList.remove('hidden');
      $('btn-setup-go').textContent = 'Riprova';
      $('btn-setup-go').disabled = false;
      if (!firstRun) $('btn-setup-close').classList.remove('hidden');
    }
  }

  listen('env-progress', ({ payload }) => {
    if (!running) return;
    if (payload.kind === 'step') {
      const [num, text] = payload.text.split('|');
      const [n, tot] = num.split('/').map(Number);
      $('setup-step').textContent = text || '';
      if (tot > 0) setBar(Math.max(3, ((n - 1) / tot) * 100));
    } else if (payload.kind === 'line') {
      $('setup-line').textContent = payload.text;
    }
  });

  $('btn-setup-go').addEventListener('click', start);
  $('btn-setup-close').addEventListener('click', () => { if (!running) modal.classList.add('hidden'); });
  $('btn-setup-open').addEventListener('click', async () => {
    if (running) { modal.classList.remove('hidden'); return; }
    $('settings-modal').classList.add('hidden');
    let st = null; try { st = await invoke('env_status'); } catch (_) {}
    openSetup(false, st);
  });

  window.setupGate = async () => {
    try {
      const st = await invoke('env_status');
      if (st.supported) $('setup-row').classList.remove('hidden');
      if (st.supported && st.needs_setup) openSetup(true, st);
    } catch (_) {}
  };
})();
