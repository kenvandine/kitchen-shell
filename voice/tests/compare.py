import glob, json, os, re, subprocess, time, urllib.request, wave
import numpy as np, sherpa_onnx as so
B = "https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/"
def get(n):
    if not os.path.isdir("/tmp/m/" + n):
        os.makedirs("/tmp/m", exist_ok=True)
        r = subprocess.run(f"curl -fsSL {B}{n}.tar.bz2 | tar xj -C /tmp/m", shell=True)
    return "/tmp/m/" + n
def f(d, pat):
    g = sorted(glob.glob(f"{d}/{pat}"), key=len)
    assert g, (d, pat, os.listdir(d) if os.path.isdir(d) else None)
    return g[0]
def moon(n):
    d = get(n); return so.OfflineRecognizer.from_moonshine_v2(encoder=f(d,"enc*"), decoder=f(d,"dec*"), tokens=f(d,"tokens.txt"), num_threads=3)
def whisper(s):
    d = get("sherpa-onnx-whisper-" + s); return so.OfflineRecognizer.from_whisper(encoder=f(d,"*encoder.int8.onnx"), decoder=f(d,"*decoder.int8.onnx"), tokens=f(d,"*tokens.txt"), num_threads=3)
def nemo(n):
    d = get(n); return so.OfflineRecognizer.from_transducer(encoder=f(d,"enc*.onnx"), decoder=f(d,"dec*.onnx"), joiner=f(d,"joi*.onnx"), tokens=f(d,"tokens.txt"), num_threads=3, model_type="nemo_transducer")
def zipf(n):
    d = get(n); return so.OfflineRecognizer.from_transducer(encoder=f(d,"enc*int8.onnx"), decoder=f(d,"dec*.onnx"), joiner=f(d,"joi*int8.onnx"), tokens=f(d,"tokens.txt"), num_threads=3)
M = {
 "moonshine-tiny": lambda: moon("sherpa-onnx-moonshine-tiny-en-quantized-2026-02-27"),
 "moonshine-base": lambda: moon("sherpa-onnx-moonshine-base-en-quantized-2026-02-27"),
 "whisper-base.en": lambda: whisper("base.en"),
 "whisper-small.en": lambda: whisper("small.en"),
 "parakeet-v2": lambda: nemo("sherpa-onnx-nemo-parakeet-tdt-0.6b-v2-int8"),
 "parakeet-110m": lambda: nemo("sherpa-onnx-nemo-parakeet_tdt_transducer_110m-en-36000-int8"),
 "fast-conformer": lambda: nemo("sherpa-onnx-nemo-fast-conformer-transducer-en-24500-int8"),
 "zipformer-gigaspeech": lambda: zipf("sherpa-onnx-zipformer-gigaspeech-2023-12-12"),
}
W = "zero one two three four five six seven eight nine ten".split()
def norm(s):
    s = re.sub(r"[^a-z0-9' ]", " ", s.lower()).replace("15", "fifteen").replace("ten", "10")
    return [str(W.index(w)) if w in W else w for w in s.split()]
def dist(a, b):
    r = list(range(len(b) + 1))
    for i, x in enumerate(a):
        d, r[0] = r[0], i + 1
        for j, y in enumerate(b): d, r[j+1] = r[j+1], min(d + (x != y), r[j] + 1, r[j+1] + 1)
    return r[-1]
clips = sorted(glob.glob("/tmp/clips/*.wav"))
for name, make in M.items():
    try: rec = make()
    except Exception as e: print("CMP", name, "unavailable", repr(e)[:300]); continue
    except BaseException as e: print("CMP", name, "exit", repr(e)[:300]); continue
    st = {}; T = 0; ex = []
    for c in clips:
        w = wave.open(c); a = np.frombuffer(w.readframes(w.getnframes()), np.int16).astype(np.float32) / 32768
        t = time.time(); s = rec.create_stream(); s.accept_waveform(16000, a); rec.decode_stream(s); T += time.time() - t
        want, got = norm(open(c[:-3] + "txt").read())[2:], norm(s.result.text)
        # drop the wake word: score against the best-matching tail
        e = min(dist(want, got[k:]) for k in range(min(len(got), 4) + 1))
        n = os.path.basename(c).split("_")[0]
        x = st.setdefault(n, [0, 0, 0, 0]); x[0] += 1; x[1] += e == 0; x[2] += e; x[3] += len(want)
        if e and len(ex) < 6: ex.append(s.result.text)
    print("CMP", name, f"{T/len(clips)*1000:.0f} ms/clip", {f"-{k}dB": f"{v[1]}/{v[0]} exact, WER {v[2]/v[3]:.0%}" for k, v in st.items()}, ex, flush=True)
