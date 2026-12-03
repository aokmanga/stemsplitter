//! Motore audio nativo di StemSplitter.
//!
//! Decodifica gli stem in memoria (symphonia), li mixa in tempo reale
//! (volume/mute/solo per traccia, volume master, loop A>B) e li manda
//! all'uscita predefinita del sistema con cpal.
//!
//! Perché esiste: il motore Web Audio di WebKit ogni tanto "perde" l'uscita
//! (processo "Graphics and Media" bloccato). Qui l'audio vive nel processo
//! dell'app: se l'uscita cambia o si rompe, si ricrea lo stream senza
//! ricaricare la finestra e senza perdere posizione e stato.
//!
//! Questo file non dipende da Tauri (solo serde), così si può provare da solo.

use std::fs::File;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use serde::Serialize;
use soundtouch::SoundTouch;
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::DecoderOptions;
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

const MAX_TRACKS: usize = 8;

fn f2b(v: f64) -> u64 { v.to_bits() }
fn b2f(v: u64) -> f64 { f64::from_bits(v) }
fn f32b(v: f32) -> u32 { v.to_bits() }
fn b32f(v: u32) -> f32 { f32::from_bits(v) }

// ── Tracce ────────────────────────────────────────────────────────

/// Uno stem decodificato: stereo interleaved a 16 bit (metà memoria rispetto a f32;
/// il rumore di quantizzazione a -96 dB è inudibile) alla frequenza del file.
pub struct Track {
    pub name: String,
    pub rate: f64,
    pub frames: usize,
    data: Vec<i16>,
    target: AtomicU32, // guadagno richiesto
    cur: AtomicU32,    // guadagno attuale (smussato dal callback)
}

fn hermite(y0: f32, y1: f32, y2: f32, y3: f32, x: f32) -> f32 {
    let c1 = 0.5 * (y2 - y0);
    let c2 = y0 - 2.5 * y1 + 2.0 * y2 - 0.5 * y3;
    let c3 = 0.5 * (y3 - y0) + 1.5 * (y1 - y2);
    ((c3 * x + c2) * x + c1) * x + y1
}

impl Track {
    pub fn from_samples(name: &str, rate: u32, data: Vec<i16>) -> Track {
        Track {
            name: name.to_string(),
            rate: rate as f64,
            frames: data.len() / 2,
            data,
            target: AtomicU32::new(f32b(1.0)),
            cur: AtomicU32::new(f32b(1.0)),
        }
    }

    pub fn seconds(&self) -> f64 { self.frames as f64 / self.rate }

    /// Campione stereo al tempo `t` (secondi), interpolazione cubica (Hermite):
    /// permette di suonare a qualsiasi frequenza dell'uscita senza ricampionare prima.
    #[inline]
    fn sample_at(&self, t: f64) -> (f32, f32) { sample_slice(&self.data, self.rate, t) }
}

#[inline]
fn at_slice(data: &[i16], k: isize) -> (f32, f32) {
    if k < 0 || k as usize * 2 + 1 >= data.len() { return (0.0, 0.0); }
    let i = k as usize * 2;
    (data[i] as f32 * (1.0 / 32768.0), data[i + 1] as f32 * (1.0 / 32768.0))
}

/// Campione stereo di un buffer i16 interleaved alla frequenza `rate`, al tempo `t` (secondi).
#[inline]
fn sample_slice(data: &[i16], rate: f64, t: f64) -> (f32, f32) {
    if t < 0.0 { return (0.0, 0.0); }
    let x = t * rate;
    let i = x.floor();
    let fr = (x - i) as f32;
    let i = i as isize;
    if i as usize * 2 >= data.len() { return (0.0, 0.0); }
    let (a0, b0) = at_slice(data, i - 1);
    let (a1, b1) = at_slice(data, i);
    let (a2, b2) = at_slice(data, i + 1);
    let (a3, b3) = at_slice(data, i + 2);
    (hermite(a0, a1, a2, a3, fr), hermite(b0, b1, b2, b3, fr))
}

/// Velocità/tonalità già calcolate (SoundTouch): un buffer per traccia, nello stesso ordine
/// di `Shared::tracks`. La posizione resta sempre in tempo originale: il buffer si legge a pos / tempo.
struct Rendered {
    tempo: f64,
    data: Vec<Vec<i16>>,
}

/// Applica SoundTouch (tempo + semitoni) a uno stem. Controlla ogni blocco se il calcolo
/// è stato superato da uno più recente (`gen` cambiato) e in tal caso si ferma.
fn stretch_track(data: &[i16], rate: u32, tempo: f64, pitch: i32, gen: &AtomicU64, my_gen: u64) -> Result<Vec<i16>, String> {
    let mut st = SoundTouch::new();
    st.set_channels(2).set_sample_rate(rate).set_tempo(tempo).set_pitch_semitones(pitch);
    const BLOCK: usize = 16384; // frame per blocco
    let mut inbuf = vec![0f32; BLOCK * 2];
    let mut outbuf = vec![0f32; BLOCK * 2];
    let mut out: Vec<i16> = Vec::with_capacity(((data.len() as f64 / tempo) as usize) + 65536);
    let to_i16 = |v: f32| (v.clamp(-1.0, 1.0) * 32767.0).round() as i16;
    let mut drain = |st: &mut SoundTouch, out: &mut Vec<i16>| loop {
        let n = st.receive_samples(&mut outbuf, BLOCK);
        if n == 0 { break; }
        out.extend(outbuf[..n * 2].iter().map(|&v| to_i16(v)));
    };
    for chunk in data.chunks(BLOCK * 2) {
        if gen.load(Ordering::SeqCst) != my_gen { return Err("annullato".into()); }
        for (d, &v) in inbuf.iter_mut().zip(chunk.iter()) { *d = v as f32 * (1.0 / 32768.0); }
        st.put_samples(&inbuf[..chunk.len()], chunk.len() / 2);
        drain(&mut st, &mut out);
    }
    st.flush();
    drain(&mut st, &mut out);
    Ok(out)
}

// ── Stato condiviso con il callback audio ─────────────────────────

pub struct Shared {
    tracks: RwLock<Vec<Arc<Track>>>,
    rendered: RwLock<Option<Rendered>>,
    render_gen: AtomicU64,
    playing: AtomicBool,
    pos: AtomicU64,      // secondi (f64)
    duration: AtomicU64, // secondi (f64)
    loop_a: AtomicU64,
    loop_b: AtomicU64,
    loop_on: AtomicBool,
    master: AtomicU32,
    master_cur: AtomicU32,
    stream_error: AtomicBool,
    running: AtomicBool,
    rebuilds: AtomicU32,
    device: Mutex<(String, u32)>,
}

impl Shared {
    pub fn new() -> Shared {
        Shared {
            tracks: RwLock::new(Vec::new()),
            rendered: RwLock::new(None),
            render_gen: AtomicU64::new(0),
            playing: AtomicBool::new(false),
            pos: AtomicU64::new(f2b(0.0)),
            duration: AtomicU64::new(f2b(0.0)),
            loop_a: AtomicU64::new(f2b(0.0)),
            loop_b: AtomicU64::new(f2b(0.0)),
            loop_on: AtomicBool::new(false),
            master: AtomicU32::new(f32b(1.0)),
            master_cur: AtomicU32::new(f32b(1.0)),
            stream_error: AtomicBool::new(false),
            running: AtomicBool::new(false),
            rebuilds: AtomicU32::new(0),
            device: Mutex::new((String::new(), 0)),
        }
    }

    pub fn set_tracks(&self, tracks: Vec<Track>) {
        self.playing.store(false, Ordering::SeqCst);
        let dur = tracks.iter().map(|t| t.seconds()).fold(0.0, f64::max);
        let list: Vec<Arc<Track>> = tracks.into_iter().map(Arc::new).collect();
        *self.tracks.write().unwrap() = list;
        self.render_gen.fetch_add(1, Ordering::SeqCst);
        *self.rendered.write().unwrap() = None;
        self.duration.store(f2b(dur), Ordering::SeqCst);
        self.pos.store(f2b(0.0), Ordering::SeqCst);
    }

    pub fn play(&self, pos: f64, loop_a: f64, loop_b: f64, loop_on: bool) {
        self.set_loop(loop_a, loop_b, loop_on);
        self.pos.store(f2b(pos.max(0.0)), Ordering::SeqCst);
        self.playing.store(true, Ordering::SeqCst);
    }

    pub fn pause(&self) -> f64 {
        self.playing.store(false, Ordering::SeqCst);
        b2f(self.pos.load(Ordering::SeqCst))
    }

    pub fn set_loop(&self, a: f64, b: f64, on: bool) {
        self.loop_a.store(f2b(a), Ordering::SeqCst);
        self.loop_b.store(f2b(b), Ordering::SeqCst);
        self.loop_on.store(on && b > a && a >= 0.0, Ordering::SeqCst);
    }

    pub fn set_gain(&self, name: &str, gain: f32) {
        for t in self.tracks.read().unwrap().iter() {
            if t.name == name { t.target.store(f32b(gain.max(0.0)), Ordering::SeqCst); }
        }
    }

    pub fn set_master(&self, gain: f32) {
        self.master.store(f32b(gain.max(0.0)), Ordering::SeqCst);
    }

    /// Calcola velocità (tempo, 1.0 = originale) e tonalità (semitoni) per tutti gli stem, in parallelo.
    /// Bloccante: si chiama da un thread di lavoro. Se arriva un calcolo più recente o `cancel_render`,
    /// questo si interrompe con Err("annullato") e non cambia nulla.
    pub fn render_stretch(&self, tempo: f64, pitch: i32) -> Result<(), String> {
        let tempo = tempo.clamp(0.25, 4.0);
        let my = self.render_gen.fetch_add(1, Ordering::SeqCst) + 1;
        let tracks: Vec<Arc<Track>> = self.tracks.read().unwrap().clone();
        if tracks.is_empty() { return Err("Nessuno stem caricato".into()); }
        let gen = &self.render_gen;
        let results: Vec<Result<Vec<i16>, String>> = std::thread::scope(|s| {
            let handles: Vec<_> = tracks
                .iter()
                .map(|t| s.spawn(move || stretch_track(&t.data, t.rate as u32, tempo, pitch, gen, my)))
                .collect();
            handles
                .into_iter()
                .map(|h| h.join().unwrap_or_else(|_| Err("Errore interno di calcolo".to_string())))
                .collect()
        });
        let mut data = Vec::with_capacity(results.len());
        for r in results { data.push(r?); }
        if gen.load(Ordering::SeqCst) != my { return Err("annullato".into()); }
        *self.rendered.write().unwrap() = Some(Rendered { tempo, data });
        Ok(())
    }

    /// Torna a velocità e tonalità originali (libera la memoria dei buffer calcolati).
    pub fn clear_render(&self) {
        self.render_gen.fetch_add(1, Ordering::SeqCst);
        *self.rendered.write().unwrap() = None;
    }

    /// Interrompe un calcolo in corso senza cambiare quello attivo.
    pub fn cancel_render(&self) {
        self.render_gen.fetch_add(1, Ordering::SeqCst);
    }

    pub fn status(&self) -> Status {
        let (device, rate) = self.device.lock().unwrap().clone();
        Status {
            pos: b2f(self.pos.load(Ordering::SeqCst)),
            playing: self.playing.load(Ordering::SeqCst),
            duration: b2f(self.duration.load(Ordering::SeqCst)),
            running: self.running.load(Ordering::SeqCst),
            device,
            rate,
            rebuilds: self.rebuilds.load(Ordering::SeqCst),
        }
    }
}

#[derive(Serialize, Clone, Debug)]
pub struct Status {
    pub pos: f64,
    pub playing: bool,
    pub duration: f64,
    pub running: bool,
    pub device: String,
    pub rate: u32,
    pub rebuilds: u32,
}

/// Riempie `out` (interleaved, `ch` canali) con il mix. Chiamata dal callback audio:
/// niente allocazioni, niente attese (se le tracce si stanno sostituendo, silenzio per un attimo).
pub fn render(sh: &Shared, out: &mut [f32], ch: usize, dev_rate: f64, k: f32) {
    let tracks = match sh.tracks.try_read() {
        Ok(t) => t,
        Err(_) => { out.iter_mut().for_each(|s| *s = 0.0); return; }
    };
    let rend_guard = sh.rendered.try_read().ok();
    let rend: Option<&Rendered> = rend_guard.as_ref().and_then(|g| g.as_ref());
    let speed = rend.map_or(1.0, |r| r.tempo); // quanto tempo originale passa per ogni secondo di uscita
    let frames = out.len() / ch.max(1);
    let n = tracks.len().min(MAX_TRACKS);
    let dur = b2f(sh.duration.load(Ordering::Relaxed));
    let (la, lb) = (b2f(sh.loop_a.load(Ordering::Relaxed)), b2f(sh.loop_b.load(Ordering::Relaxed)));
    let looping = sh.loop_on.load(Ordering::Relaxed) && lb > la;
    let mut playing = sh.playing.load(Ordering::SeqCst);
    let mut pos = b2f(sh.pos.load(Ordering::SeqCst));
    let dt = speed / dev_rate;

    let mut cur = [0f32; MAX_TRACKS];
    let mut tgt = [0f32; MAX_TRACKS];
    for i in 0..n {
        cur[i] = b32f(tracks[i].cur.load(Ordering::Relaxed));
        tgt[i] = b32f(tracks[i].target.load(Ordering::Relaxed));
    }
    let mtgt = b32f(sh.master.load(Ordering::Relaxed));
    let mut mcur = b32f(sh.master_cur.load(Ordering::Relaxed));

    for f in 0..frames {
        let (mut l, mut r) = (0.0f32, 0.0f32);
        mcur += (mtgt - mcur) * k;
        for i in 0..n {
            cur[i] += (tgt[i] - cur[i]) * k;
            if playing && cur[i] > 1e-6 {
                let (sl, sr) = match rend {
                    Some(r) if i < r.data.len() => sample_slice(&r.data[i], tracks[i].rate, pos / r.tempo),
                    _ => tracks[i].sample_at(pos),
                };
                l += sl * cur[i];
                r += sr * cur[i];
            }
        }
        if playing {
            pos += dt;
            if looping && pos >= lb { pos = la + (pos - lb) % (lb - la); }
            if pos >= dur { pos = dur; playing = false; }
        }
        l *= mcur;
        r *= mcur;
        let o = &mut out[f * ch..(f + 1) * ch];
        if ch == 1 { o[0] = (l + r) * 0.5; }
        else { o[0] = l; o[1] = r; for s in o.iter_mut().skip(2) { *s = 0.0; } }
    }

    for i in 0..n {
        tracks[i].cur.store(f32b(cur[i]), Ordering::Relaxed);
    }
    sh.master_cur.store(f32b(mcur), Ordering::Relaxed);
    sh.pos.store(f2b(pos), Ordering::SeqCst);
    if !playing { sh.playing.store(false, Ordering::SeqCst); }
}

// ── Decodifica ────────────────────────────────────────────────────

/// Decodifica un file audio in stereo i16 interleaved. Ritorna (campioni, frequenza).
pub fn decode_file(path: &str) -> Result<(Vec<i16>, u32), String> {
    let file = File::open(path).map_err(|e| format!("Impossibile aprire {}: {}", path, e))?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = Path::new(path).extension().and_then(|e| e.to_str()) { hint.with_extension(ext); }
    let fmt_opts = FormatOptions { enable_gapless: true, ..Default::default() };
    let probed = symphonia::default::get_probe()
        .format(&hint, mss, &fmt_opts, &MetadataOptions::default())
        .map_err(|e| format!("Formato non riconosciuto ({}): {}", path, e))?;
    let mut format = probed.format;
    let (track_id, params) = {
        let t = format.default_track().ok_or_else(|| format!("Nessuna traccia audio in {}", path))?;
        (t.id, t.codec_params.clone())
    };
    let rate = params.sample_rate.ok_or_else(|| format!("Frequenza sconosciuta in {}", path))?;
    let mut decoder = symphonia::default::get_codecs()
        .make(&params, &DecoderOptions::default())
        .map_err(|e| format!("Decoder non disponibile ({}): {}", path, e))?;

    let mut out: Vec<i16> = Vec::with_capacity(params.n_frames.unwrap_or(0) as usize * 2);
    let mut sbuf: Option<SampleBuffer<f32>> = None;
    loop {
        let packet = match format.next_packet() {
            Ok(p) => p,
            Err(SymError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(SymError::ResetRequired) => break,
            Err(e) => return Err(format!("Errore di lettura {}: {}", path, e)),
        };
        if packet.track_id() != track_id { continue; }
        match decoder.decode(&packet) {
            Ok(decoded) => {
                let spec = *decoded.spec();
                let ch = spec.channels.count().max(1);
                let need = decoded.capacity() * ch;
                if sbuf.as_ref().map_or(true, |b| b.capacity() < need) {
                    sbuf = Some(SampleBuffer::<f32>::new(decoded.capacity() as u64, spec));
                }
                let b = sbuf.as_mut().unwrap();
                b.copy_interleaved_ref(decoded);
                for fr in b.samples().chunks(ch) {
                    let l = fr[0];
                    let r = if ch > 1 { fr[1] } else { fr[0] };
                    out.push((l.clamp(-1.0, 1.0) * 32767.0).round() as i16);
                    out.push((r.clamp(-1.0, 1.0) * 32767.0).round() as i16);
                }
            }
            Err(SymError::DecodeError(_)) => continue, // pacchetto rovinato: si salta
            Err(e) => return Err(format!("Errore di decodifica {}: {}", path, e)),
        }
    }
    if out.is_empty() { return Err(format!("File vuoto o illeggibile: {}", path)); }
    Ok((out, rate))
}

// ── Uscita (cpal) ─────────────────────────────────────────────────

#[derive(PartialEq, Clone, Debug)]
struct DevKey { name: String, rate: u32, ch: u16 }

fn default_key() -> Option<DevKey> {
    let dev = cpal::default_host().default_output_device()?;
    let cfg = dev.default_output_config().ok()?;
    Some(DevKey { name: dev.name().unwrap_or_default(), rate: cfg.sample_rate().0, ch: cfg.channels() })
}

fn make_stream<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    sh: Arc<Shared>,
    err_cb: impl FnMut(cpal::StreamError) + Send + 'static,
) -> Result<cpal::Stream, String>
where
    T: cpal::SizedSample + cpal::FromSample<f32>,
{
    let ch = config.channels as usize;
    let rate = config.sample_rate.0 as f64;
    let k = (1.0 - (-1.0 / (0.02 * rate)).exp()) as f32; // costante di tempo 20 ms, come nel browser
    let mut scratch: Vec<f32> = Vec::new();
    device
        .build_output_stream(
            config,
            move |data: &mut [T], _| {
                if scratch.len() < data.len() { scratch.resize(data.len(), 0.0); }
                let buf = &mut scratch[..data.len()];
                render(&sh, buf, ch, rate, k);
                for (o, s) in data.iter_mut().zip(buf.iter()) {
                    *o = T::from_sample(s.clamp(-1.0, 1.0));
                }
            },
            err_cb,
            None,
        )
        .map_err(|e| format!("Impossibile aprire l'uscita audio: {}", e))
}

fn build_stream(sh: &Arc<Shared>) -> Result<(cpal::Stream, DevKey), String> {
    let device = cpal::default_host()
        .default_output_device()
        .ok_or("Nessuna uscita audio trovata")?;
    let name = device.name().unwrap_or_else(|_| "Uscita audio".into());
    let supported = device
        .default_output_config()
        .map_err(|e| format!("Configurazione uscita non leggibile: {}", e))?;
    let fmt = supported.sample_format();
    let config: cpal::StreamConfig = supported.into();
    let key = DevKey { name: name.clone(), rate: config.sample_rate.0, ch: config.channels };
    let esh = sh.clone();
    let err_cb = move |e: cpal::StreamError| {
        eprintln!("[audio] errore stream: {}", e);
        esh.stream_error.store(true, Ordering::SeqCst);
    };
    let stream = match fmt {
        cpal::SampleFormat::F32 => make_stream::<f32>(&device, &config, sh.clone(), err_cb),
        cpal::SampleFormat::I16 => make_stream::<i16>(&device, &config, sh.clone(), err_cb),
        cpal::SampleFormat::U16 => make_stream::<u16>(&device, &config, sh.clone(), err_cb),
        other => Err(format!("Formato audio non supportato: {:?}", other)),
    }?;
    stream.play().map_err(|e| format!("Impossibile avviare l'uscita: {}", e))?;
    *sh.device.lock().unwrap() = (name, key.rate);
    sh.running.store(true, Ordering::SeqCst);
    Ok((stream, key))
}

/// Thread che possiede lo stream (cpal::Stream non si può spostare tra thread).
/// Ogni secondo controlla se l'uscita predefinita o la sua frequenza sono cambiate
/// (es. un'altra app riconfigura la scheda audio) o se lo stream ha dato errore,
/// e in tal caso lo ricrea: posizione, volumi e stato di riproduzione restano nel Shared.
fn audio_thread(sh: Arc<Shared>, ready: mpsc::Sender<Result<(), String>>) {
    let mut current: Option<(cpal::Stream, DevKey)> = None;
    let mut first = true;
    loop {
        let changed = match (&current, default_key()) {
            (Some((_, k)), Some(now)) => *k != now,
            _ => false,
        };
        let need = current.is_none() || changed || sh.stream_error.swap(false, Ordering::SeqCst);
        if need {
            sh.running.store(false, Ordering::SeqCst);
            drop(current.take());
            match build_stream(&sh) {
                Ok(s) => {
                    if !first { sh.rebuilds.fetch_add(1, Ordering::SeqCst); }
                    current = Some(s);
                    if first { let _ = ready.send(Ok(())); first = false; }
                }
                Err(e) => {
                    if first { let _ = ready.send(Err(e)); return; }
                    eprintln!("[audio] ricreazione stream non riuscita: {}", e);
                }
            }
        }
        std::thread::sleep(Duration::from_millis(1000));
    }
}

// ── Interfaccia pubblica ──────────────────────────────────────────

#[derive(Clone)]
pub struct Engine {
    sh: Arc<Shared>,
    started: Arc<AtomicBool>,
}

#[derive(Serialize, Debug)]
pub struct LoadInfo {
    pub duration: f64,
    pub tracks: Vec<(String, u32, f64)>, // nome, frequenza, durata
}

impl Engine {
    pub fn new() -> Engine {
        Engine { sh: Arc::new(Shared::new()), started: Arc::new(AtomicBool::new(false)) }
    }

    #[allow(dead_code)] // serve solo ai test di riproduzione senza scheda audio
    pub fn shared(&self) -> Arc<Shared> { self.sh.clone() }

    /// Apre l'uscita audio (una sola volta). Ritorna lo stato con il nome del dispositivo.
    pub fn init(&self) -> Result<Status, String> {
        if !self.started.swap(true, Ordering::SeqCst) {
            let (tx, rx) = mpsc::channel();
            let sh = self.sh.clone();
            std::thread::Builder::new()
                .name("stemsplitter-audio".into())
                .spawn(move || audio_thread(sh, tx))
                .map_err(|e| e.to_string())?;
            match rx.recv_timeout(Duration::from_secs(8)) {
                Ok(Ok(())) => {}
                Ok(Err(e)) => { self.started.store(false, Ordering::SeqCst); return Err(e); }
                Err(_) => { self.started.store(false, Ordering::SeqCst); return Err("L'uscita audio non risponde".into()); }
            }
        }
        Ok(self.sh.status())
    }

    /// Decodifica gli stem (in parallelo) e sostituisce quelli in memoria.
    pub fn load(&self, stems: Vec<(String, String)>) -> Result<LoadInfo, String> {
        let results: Vec<Result<Track, String>> = std::thread::scope(|s| {
            let handles: Vec<_> = stems
                .iter()
                .map(|(name, path)| {
                    s.spawn(move || {
                        let (data, rate) = decode_file(path)?;
                        Ok(Track::from_samples(name, rate, data))
                    })
                })
                .collect();
            handles
                .into_iter()
                .map(|h| h.join().unwrap_or_else(|_| Err("Errore interno di decodifica".to_string())))
                .collect()
        });
        let mut tracks = Vec::new();
        for r in results { tracks.push(r?); }
        if tracks.is_empty() { return Err("Nessuno stem da caricare".into()); }
        let info = LoadInfo {
            duration: tracks.iter().map(|t| t.seconds()).fold(0.0, f64::max),
            tracks: tracks.iter().map(|t| (t.name.clone(), t.rate as u32, t.seconds())).collect(),
        };
        self.sh.set_tracks(tracks);
        Ok(info)
    }

    pub fn play(&self, pos: f64, loop_a: f64, loop_b: f64, loop_on: bool) { self.sh.play(pos, loop_a, loop_b, loop_on); }
    pub fn pause(&self) -> f64 { self.sh.pause() }
    pub fn set_gain(&self, name: &str, gain: f32) { self.sh.set_gain(name, gain); }
    pub fn set_master(&self, gain: f32) { self.sh.set_master(gain); }
    pub fn status(&self) -> Status { self.sh.status() }
    pub fn render(&self, tempo: f64, pitch: i32) -> Result<(), String> { self.sh.render_stretch(tempo, pitch) }
    pub fn clear_render(&self) { self.sh.clear_render() }
    pub fn cancel_render(&self) { self.sh.cancel_render() }
}

