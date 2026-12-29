#!/bin/sh
#
# Download the speech models voice control uses, from the sherpa-onnx
# project's releases, into a directory laid out the way models.rs expects:
#
#   wake-word/        spots any English phrase (Zipformer, GigaSpeech)
#   silero_vad.onnx   tells speech from silence
#   speech-to-text/   NVIDIA Parakeet TDT 110M, English
#   voice/            Piper's LJSpeech voice, for replies
#   test-voices/      with --test: a Piper voice with 904 speakers
#
#   ./fetch-models.sh [--test] <directory>
#
# SPDX-License-Identifier: GPL-3.0-or-later

set -eu

TEST=
if [ "${1:-}" = --test ]; then
    TEST=1
    shift
fi
[ "$#" -eq 1 ] || { echo "usage: $0 [--test] <directory>" >&2; exit 1; }
mkdir -p "$1"
OUT=$(realpath "$1")
BASE=https://github.com/k2-fsa/sherpa-onnx/releases/download

TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT

# download <release>/<file> <sha256>, to $TMP/file
download() {
    echo "fetching $1"
    curl -fsSL --retry 5 --retry-all-errors -o "$TMP/file" "$BASE/$1"
    echo "$2  $TMP/file" | sha256sum -c --quiet || {
        echo "$1: unexpected contents, sha256 $(sha256sum "$TMP/file" | cut -d' ' -f1)" >&2
        exit 1
    }
}

# unpack <release>/<archive> <sha256>, to $TMP/model
unpack() {
    download "$1" "$2"
    rm -rf "$TMP/model" "$TMP/unpacked"
    mkdir "$TMP/unpacked"
    tar -xjf "$TMP/file" -C "$TMP/unpacked"
    # Each has everything in one directory.
    mv "$TMP"/unpacked/*/ "$TMP/model"
}

# voice <archive> <sha256> <directory>: a Piper voice
voice() {
    unpack "tts-models/$1" "$2"
    mkdir -p "$OUT/$3"
    cp "$TMP"/model/*.onnx "$OUT/$3/voice.onnx"
    cp "$TMP/model/tokens.txt" "$OUT/$3/"
    cp "$TMP/model/MODEL_CARD" "$OUT/$3/" 2>/dev/null || true
}

unpack kws-models/sherpa-onnx-kws-zipformer-gigaspeech-3.3M-2024-01-01.tar.bz2 \
    f170013b4716e41b62b9bfd809687c207cef798ef9bc6534d524e17af9b6561a
mkdir -p "$OUT/wake-word"
for part in encoder decoder joiner; do
    cp "$TMP"/model/$part-*-chunk-16-left-64.int8.onnx "$OUT/wake-word/$part.onnx"
done
cp "$TMP/model/tokens.txt" "$TMP/model/bpe.model" "$OUT/wake-word/"

download asr-models/silero_vad.onnx \
    9e2449e1087496d8d4caba907f23e0bd3f78d91fa552479bb9c23ac09cbb1fd6
cp "$TMP/file" "$OUT/silero_vad.onnx"

unpack asr-models/sherpa-onnx-nemo-parakeet_tdt_transducer_110m-en-36000-int8.tar.bz2 \
    f628312e9fdf8686374cb01a69425c41732529d540860311f16f37cbc32cfe9b
mkdir -p "$OUT/speech-to-text"
for part in encoder decoder joiner; do
    cp "$TMP"/model/$part*.onnx "$OUT/speech-to-text/$part.onnx"
done
cp "$TMP/model/tokens.txt" "$OUT/speech-to-text/"

voice vits-piper-en_US-ljspeech-medium.tar.bz2 \
    3dfb4b759d8be032a4903a9538d128b0fda2a06ab1de6cbc2d93a97e2dd83dba voice

if [ -n "$TEST" ]; then
    voice vits-piper-en_US-libritts_r-medium.tar.bz2 \
        10dc268f3e371696d721486123e2705a9fc1faa113491979fde4d88dba1f1b1c test-voices
fi

chmod -R u=rwX,go=rX "$OUT"
du -sh "$OUT"
