#!/bin/bash
# StemSplitter — crea l'ambiente Python PRIVATO dell'app (solo Mac Apple Silicon).
# Uso: ./scripts/install-env.sh [base] [4] [6] [models]
#   base   = Python + librerie di analisi (accordi, sezioni)
#   4      = motore "Separa 4 tracce"  (demucs-mlx)
#   6      = motore "Separa 6 tracce"  (BS-Roformer, mlx-audio-separator)
#   models = scarica subito i modelli dei motori installati (poi la prima separazione è veloce)
# Senza argomenti installa tutto. Si può rilanciare per aggiungere un motore.
# Lo script scrive righe "##STEP## n/totale|testo": l'app le usa per la barra di avanzamento.
set -e
ENVDIR="$HOME/Library/Application Support/StemSplitter/python"
PY="$ENVDIR/bin/python3"
WANT="${*:-base 4 6 models}"

N=0; TOTAL=0
[ -x "$PY" ] || TOTAL=2
for w in $WANT; do case "$w" in base|4|6) TOTAL=$((TOTAL+1));; esac; done
case " $WANT " in *" models "*) for w in $WANT; do case "$w" in 4|6) TOTAL=$((TOTAL+1));; esac; done;; esac
step() { N=$((N+1)); echo "##STEP## $N/$TOTAL|$1"; }

if [ ! -x "$PY" ]; then
  step "Scarico Python"
  TAG=$(curl -sI https://github.com/astral-sh/python-build-standalone/releases/latest | tr -d '\r' | sed -n 's/^[Ll]ocation:.*\/tag\///p')
  URL=$(curl -s "https://github.com/astral-sh/python-build-standalone/releases/expanded_assets/$TAG" \
        | grep -o 'href="[^"]*cpython-3\.13[^"]*aarch64-apple-darwin-install_only\.tar\.gz"' | head -1 | sed 's/href="//;s/"$//')
  [ -n "$URL" ] || { echo "Python non trovato su GitHub (controlla la connessione a internet)"; exit 1; }
  TMP="$(mktemp -d)"
  curl -fsSL "https://github.com$URL" -o "$TMP/python.tar.gz"
  step "Installo Python"
  mkdir -p "$(dirname "$ENVDIR")"
  tar -xzf "$TMP/python.tar.gz" -C "$TMP"
  rm -rf "$ENVDIR"
  mv "$TMP/python" "$ENVDIR"
  rm -rf "$TMP"
fi

export PYTHONNOUSERSITE=1
pipi() { "$PY" -m pip install --disable-pip-version-check --no-warn-script-location "$@"; }

prefetch() {
  FF="${FFMPEG:-$(command -v ffmpeg || true)}"
  if [ -z "$FF" ]; then echo "ffmpeg non trovato: salto lo scarico dei modelli"; return 0; fi
  export PATH="$(dirname "$FF"):$PATH"
  T="$(mktemp -d)"
  "$FF" -v error -f lavfi -i anullsrc=r=44100:cl=stereo -t 5 "$T/prova.wav" || { echo "salto lo scarico dei modelli"; return 0; }
  for w in $WANT; do
    case "$w" in
      4) if [ -x "$ENVDIR/bin/demucs-mlx" ]; then
           step "Scarico il modello a 4 tracce"
           "$ENVDIR/bin/demucs-mlx" --prefetch-tracks 0 -o "$T/out4" "$T/prova.wav" \
             || echo "avviso: modello 4 tracce non scaricato (lo scaricherà alla prima separazione)"
         fi ;;
      6) if [ -x "$ENVDIR/bin/mlx-audio-separator" ]; then
           step "Scarico il modello a 6 tracce"
           mkdir -p "$T/out6"
           "$ENVDIR/bin/mlx-audio-separator" -m BS-Roformer-SW.ckpt --output_format MP3 --output_dir "$T/out6" "$T/prova.wav" \
             || echo "avviso: modello 6 tracce non scaricato (lo scaricherà alla prima separazione)"
         fi ;;
    esac
  done
  rm -rf "$T"
}

for w in $WANT; do
  case "$w" in
    base) step "Installo le librerie di analisi (accordi e sezioni)"
          pipi numpy scipy scikit-learn librosa soundfile all-in-one-infer torchaudio ;;
    4)    step "Installo il motore a 4 tracce"
          pipi demucs-mlx ;;
    6)    step "Installo il motore a 6 tracce"
          pipi "mlx-audio-separator==0.1.20" ;;
    models) prefetch ;;
  esac
done

echo "##STEP## $TOTAL/$TOTAL|Fatto"
"$PY" --version
