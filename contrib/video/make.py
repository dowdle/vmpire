#!/usr/bin/python3
"""Puts recorded frames, narration and captions together.

python3 make.py REC_DIR NARRATION.json VOICE_DIR OUT.mp4

NARRATION.json: [{"id": scene id, "text": "...", "lead": seconds before speech}]
VOICE_DIR/ID.wav: each scene's speech (from voice.py).
"""
import json, os, re, subprocess, sys, wave

rec, narr_f, vdir, out = sys.argv[1:5]
frames = json.load(open(f"{rec}/frames.json"))
scenes = {s[0]: (s[1], s[2]) for s in json.load(open(f"{rec}/scenes.json"))}
narr = json.load(open(narr_f))
end = max(e for _, e in scenes.values())

# frames, as a concat list with each one's duration
with open(f"{rec}/concat.txt", "w") as f:
    for i, (name, t) in enumerate(frames):
        nxt = frames[i + 1][1] if i + 1 < len(frames) else end
        f.write(f"file 'frames/{name}'\nduration {max(nxt - t, 0.001):.4f}\n")
    f.write(f"file 'frames/{frames[-1][0]}'\n")

# the speech, each scene's at its start
RATE = 22050
pcm = bytearray(int((end + 1) * RATE) * 2)
for s in narr:
    p = f"{vdir}/{s['id']}.wav"
    if s["id"] not in scenes or not os.path.exists(p):
        continue
    w = wave.open(p)
    assert w.getframerate() == RATE and w.getsampwidth() == 2 and w.getnchannels() == 1
    data = w.readframes(w.getnframes())
    at = int((scenes[s["id"]][0] + s.get("lead", 0.6)) * RATE) * 2
    pcm[at:at + len(data)] = data
    s["_len"] = w.getnframes() / RATE
with wave.open(f"{rec}/speech.wav", "wb") as w:
    w.setnchannels(1); w.setsampwidth(2); w.setframerate(RATE); w.writeframes(bytes(pcm))

# captions: each sentence for a share of its scene's speech, by length
def ts(t):
    return f"{int(t // 3600)}:{int(t % 3600 // 60):02d}:{t % 60:05.2f}"

ass = ["[Script Info]", "ScriptType: v4.00+", "PlayResX: 1920", "PlayResY: 1080", "WrapStyle: 0", "",
       "[V4+ Styles]",
       "Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding",
       "Style: Cap,Noto Sans,36,&H00FFFFFF,&H00FFFFFF,&H00000000,&H00000000,0,0,0,0,100,100,0,0,1,0,0,2,90,90,30,1",
       "", "[Events]", "Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text"]
for s in narr:
    if "_len" not in s:
        continue
    start = scenes[s["id"]][0] + s.get("lead", 0.6)
    parts = [p.strip() for p in re.split(r"(?<=[.!?])\s+", s["text"]) if p.strip()]
    total = sum(len(p) for p in parts)
    t = start
    for p in parts:
        d = s["_len"] * len(p) / total
        ass.append(f"Dialogue: 0,{ts(t)},{ts(t + d)},Cap,,0,0,0,,{p}")
        t += d
open(f"{rec}/captions.ass", "w").write("\n".join(ass) + "\n")

subprocess.run(["ffmpeg", "-v", "error", "-y", "-f", "concat", "-safe", "0", "-i", f"{rec}/concat.txt",
                "-i", f"{rec}/speech.wav",
                "-vf", f"fps=30,scale=1920:960,pad=1920:1080:0:0:color=0x2b1a45,subtitles={rec}/captions.ass",
                "-c:v", "libx264", "-preset", "slow", "-crf", "20", "-pix_fmt", "yuv420p",
                "-c:a", "aac", "-b:a", "128k", "-ar", "44100", "-shortest", "-movflags", "+faststart", out], check=True)
print(out, f"{end:.1f} s")
