# CHANGELOG — StemSplitter

Più recente in alto. Una riga per modifica.

## Tolto il vecchio motore audio
- Il motore nativo (Rust) è l'unico: via il selettore Browser/Nativo, il pulsante 🔊 (`audio-recovery.js`) e il comando Rust `restart_audio_process`
- Via anche il calcolo di velocità/tonalità nel browser: `worker.js`, `worker-bundle.js`, dipendenza `soundtouchjs`; `bundle.js` rigenerato con esbuild

## Motore audio nativo, passo 2: velocità e tonalità (da testare)
- `audio.rs`: SoundTouch (crate `soundtouch`, stessa libreria di soundtouchjs) calcola tempo e semitoni per tutti gli stem in parallelo; si suonano i buffer pronti, posizione sempre in tempo originale (loop A>B compreso)
- Calcolo annullabile: se muovi di nuovo il cursore, quello vecchio si ferma; tornando a 1.00x e 0 si liberano i buffer
- `native-audio.js`: `applySpeed` nativo (pausa, calcolo, ripresa) e orologio che tiene conto della velocità; i cursori VEL e TONO tornano attivi
- Nuovi comandi Rust: `audio_render`, `audio_clear_render`, `audio_cancel_render`
- Richiede libclang per compilare (su Mac c'è con gli Xcode Command Line Tools)

## Motore audio nativo, passo 1 (testato)
- Nuovo `src-tauri/src/audio.rs` (cpal + symphonia): decodifica gli stem in Rust, mix in tempo reale con volume/mute/solo per traccia, volume master, loop A>B, interpolazione cubica per qualsiasi frequenza di uscita
- Lo stream audio si ricrea da solo se l'uscita predefinita o la sua frequenza cambiano (es. MainStage) o se dà errore: posizione, volumi e riproduzione restano
- `src/native-audio.js`: sostituisce le funzioni audio di app.js solo se Impostazioni → Motore audio = Nativo (predefinito: Browser, invariato); il browser decodifica solo per onde e tonalità su un contesto offline
- Con il motore nativo il pulsante 🔊 non compare e i cursori VEL e TONO sono spenti (passo 2: SoundTouch in Rust)
- Nuovi comandi Rust: `audio_init`, `audio_load`, `audio_play`, `audio_pause`, `audio_set_gain`, `audio_set_master`, `audio_status`


## Griglia accordi (da testare)
- Pulsante 🎶: `scripts/analyze_chords.py` (librosa: chroma CQT + template maj/min/7/maj7/min7 + Viterbi) sugli stem armonici; salva `chords.json` nella sessione
- Griglia mobile (`src/chords.js`): un quadrato per movimento, battute da 4 (selettore 2-6), accordo mostrato dove cambia, scorrimento fluido col brano, clic su un quadrato = vai lì
- Pulsanti ◀1 / 1▶ per spostare il primo tempo; nomi C G Am oppure Do Sol Lam; si adatta allo slider TON
- Rust: nuovo comando `analyze_chords` (helper condiviso con `analyze_structure`)

## Rilevamento automatico sezioni (da testare)
- Pulsante 🪄: lancia `scripts/analyze_structure.py` (All-In-One, ripiego librosa) sul mix degli stem; crea marker automatici (rilanciando si sostituiscono solo quelli automatici); salva `analysis.json` con battute e downbeat per griglia/accordi futuri

## Marker di sezione (testato)
- Pulsante 🏷+ nella barra: aggiunge un marker (Intro, Strofa, Pre-ritornello, Ritornello, Bridge, Assolo, Strumentale, Outro, o nome libero) nella posizione attuale
- Numerazione automatica (Strofa 1, Strofa 2…) e fascia colorata per sezione sulla timeline
- Clic su un marker: Vai qui, Loop di questa sezione (fino al marker successivo), Sposta alla posizione attuale, Cambia etichetta, Elimina
- Salvataggio in `markers.json` nella cartella della sessione (nuovi comandi Rust `read_text_file` / `write_text_file`)

## Non rilasciato
- Nuovo motore BS-Roformer SW (6 stem) via `mlx-audio-separator`, scelto con due pulsanti nel modal dopo la scelta del file (Demucs 4 stem / BS-Roformer SW 6 stem). Testato (`5b9276a`).
- Tracce chitarra e pianoforte: lette solo se `guitar.mp3` e `piano.mp3` esistono nella cartella della sessione. Testato (`5b9276a`).
- Testo del modello nella schermata di elaborazione ora dinamico (mostra il motore scelto) (`5b9276a`).
- Velocità in Web Worker (`01fc83c`): UI fluida, un worker per stem in parallelo, calcoli superati annullati, etichetta `1.25x ...` durante il calcolo, play ripreso a fine calcolo. Testato.
- Corretti 13 bug (testati, ok; commit `bacffe4`): errore demucs → torna alla home; reset velocità al cambio brano; riproduzione sicura se manca un buffer stirato; date libreria corrette (ora locale); ffmpeg/ffprobe cercati in più percorsi; wav cancellato solo se l'mp3 è stato creato; progresso reale (%) da demucs senza bloccare l'app; README e `package.json` allineati a `npx tauri`; parametro `model` rimosso; nomi brano inseriti come testo (no HTML); CSP attiva e scope fs ridotto; stem mancante gestito senza errori.
- Migliorie rimandate (cache, loop A-B, ecc.) in `TODO.md`.

## 0.1.0 (stato attuale, commit `68be0a0`)
- Aggiornamento generico (commit `68be0a0`).
- Aggiunta icona app (`6509e75`).
- Velocità senza cambio di intonazione con `soundtouchjs` (`5751f6e`).
- README aggiornato (`dc52bc6`).
- `.gitignore` aggiunto, `node_modules` tolto dal tracking (`ae9bd5b`).
- Primo commit: separazione 4 stem, vista DAW (mute/solo/volume/waveform/seek), libreria brani, cartella configurabile, output MP3 (`e0981e0`).

## Come aggiornare
1. Per ogni modifica: una riga sotto "Non rilasciato" con hash commit.
2. Quando Simone fa `git commit`, spostare le righe sotto il nuovo numero di versione.
