#!/usr/bin/python3
"""Speaks each scene's narration with Piper: python3 voice.py NARRATION.json VOICE_DIR
Prints each scene's length; scenes.json "min" values come from these."""
import json, os, subprocess, sys, wave

D = os.path.expanduser("~/.local/share/vmpire-dev/piper")
narr, vdir = json.load(open(sys.argv[1])), sys.argv[2]
os.makedirs(vdir, exist_ok=True)
lens = {}
for s in narr:
    p = f"{vdir}/{s['id']}.wav"
    # (spoken forms for what Piper would misread)
    text = s.get("say", s["text"])
    subprocess.run([f"{D}/piper/piper", "--model", f"{D}/voices/en_US-lessac-medium.onnx", "--sentence_silence", "0.35",
                    "--length_scale", "1.02", "--output_file", p], input=text.encode(), check=True,
                   stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    w = wave.open(p)
    lens[s["id"]] = round(w.getnframes() / w.getframerate(), 2)
    print(f"{s['id']:12} {lens[s['id']]:6.1f} s")
json.dump(lens, open(f"{vdir}/lengths.json", "w"), indent=1)
print(f"total {sum(lens.values()):.1f} s")
