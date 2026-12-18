# The VMpire tour video

How `VMpire-Tour-*.mp4` is made: headless Chrome records scripted scenes on
a VMpire host (the docs VM), Piper speaks the narration, and ffmpeg puts
them together with captions in a bar below the page.

| File | What it is |
|---|---|
| `narr.json` | The narration, one entry per scene (`say`: the spoken form, where Piper would misread the text). |
| `scenes.json` | What each scene does on screen (steps are described in `rec.py`) and how long it lasts at least (`min`: the speech plus 1.4 s). URLs, VM UUIDs and the card folder are the docs VM's and this machine's. |
| `cards/` | The title, Entanglement and closing cards. They need `vmpire-wordmark-dark.svg`, `vmpire-logo-flat.svg` (data/logo), `entanglement-logo-flat.svg` (Entanglement's data/logo) and `entanglement-login.jpg`, `entanglement-session.jpg` (docs/images) beside them. |
| `voice.py` | Speaks each scene with Piper (`~/.local/share/vmpire-dev/piper`, voice en_US-lessac-medium) and writes `lengths.json`. |
| `rec.py` | Records the scenes: frames, their times, and each scene's start and end. |
| `make.py` | Frames + speech + captions → MP4 (1920×1080, H.264, AAC). |
| `script.py` | The narration script with each section's start time, for re-recording by voice. |

```
python3 voice.py narr.json voice
VMPIRE_PASSWORD='...' python3 rec.py scenes.json run
python3 make.py run narr.json voice tour.mp4
python3 script.py run narr.json voice tour-script.txt
```

`VMPIRE_PASSWORD` is the password of the docs VM's administrator.
Before recording: lab-01 and carol-desktop running (graphs, Ways in with
Entanglement), lab-02 shut off (its console shows it booting), and no
leftover logins on the dashboard.
