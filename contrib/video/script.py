#!/usr/bin/python3
"""Writes the narration script with times: python3 script.py REC_DIR NARRATION.json VOICE_DIR OUT.txt"""
import json, sys, textwrap

rec, narr_f, vdir, out = sys.argv[1:5]
scenes = {s[0]: (s[1], s[2]) for s in json.load(open(f"{rec}/scenes.json"))}
lens = json.load(open(f"{vdir}/lengths.json"))
SHOWS = {
    "title": "Title card",
    "login": "The login page; alice logs in",
    "dashboard": "The dashboard",
    "vms": "The Virtual machines list",
    "vmpage": "lab-01's page: notes, use, ways in, guest, hardware, access, activity",
    "console": "lab-01's console in the browser",
    "newvm": "The New VM form",
    "isos": "The ISO images page and its list of installers",
    "templates": "Templates, then Import a disk image with the cloud image list",
    "pools": "The lab pool",
    "users": "Users, Groups, and bob's profile and notes",
    "entanglement": "Entanglement title card",
    "ways": "carol-desktop's Ways in, with Entanglement",
    "desktop": "Entanglement's login page and carol's desktop",
    "admin": "Storage, the activity log, monthly reports",
    "end": "Closing card",
}


def mmss(t):
    return f"{int(t // 60)}:{t % 60:04.1f}"


lines = [
    "VMpire 0.7.0: a tour (narration script)",
    "=" * 40,
    "",
    "Each section starts at the time shown, 0.6 seconds after its scene",
    "begins. The time it has is the scene's length; the Piper voice took the",
    "time in brackets. To record your own voice, record each section as its",
    "own file named after the section (title.wav, login.wav, ...), no longer",
    "than the time it has; they are put in at these times.",
    "",
]
end = max(e for _, e in scenes.values())
for i, n in enumerate(json.load(open(narr_f)), 1):
    s, e = scenes[n["id"]]
    lines += [f"{i}. {n['id']}  at {mmss(s + 0.6)}, has {e - s - 0.6:.0f} s  (Piper: {lens[n['id']]:.0f} s)",
              f"   On screen: {SHOWS.get(n['id'], '')}", ""]
    lines += textwrap.wrap(n["text"], 72, initial_indent="   ", subsequent_indent="   ") + [""]
lines.append(f"Total length: {mmss(end)}")
open(out, "w").write("\n".join(lines) + "\n")
print(out)
