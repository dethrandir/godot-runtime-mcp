import json, os, sys
out = sys.argv[1]
print("| experiment | rendered | driver / adapter | fps(first/mid/last 2s) | godot took focus | front sequence | inject loaded | click | focused | typed | tooltip win | size | cursor before>after |")
print("|---|---|---|---|---|---|---|---|---|---|---|---|---|")
for name in sorted(os.listdir(out)):
    d = os.path.join(out, name)
    if not os.path.isdir(d):
        continue
    g = {}
    try:
        g = json.load(open(os.path.join(d, "godot.json")))
    except Exception:
        pass
    shots = g.get("shots", [])
    ok = "yes" if shots and shots[0].get("distinct", 0) >= 3 else ("blank" if shots else "NO")
    adapter = f"{g.get('driver','?')} / {g.get('adapter','?')}" if g else "-"
    fps = f"{g.get('frames_first2s','?')}/{g.get('frames_2to4s','?')}/{g.get('frames_last2s','?')}" if g else "-"
    seq = []
    try:
        for line in open(os.path.join(d, "front.log")):
            parts = line.strip().split(" ", 1)
            b = parts[1].split("=")[-1].strip('"') if len(parts) > 1 else "?"
            seq.append(b)
    except Exception:
        pass
    took = "YES" if any("godot" in s.lower() for s in seq) else ("no" if seq else "?")
    loaded = ""
    try:
        loaded = "yes" if "[inject] loaded" in open(os.path.join(d, "stderr.log"), errors="replace").read() else "no"
    except Exception:
        pass
    cur = ""
    try:
        m = open(os.path.join(d, "meta.txt")).read()
        cb = [l.split("=")[1] for l in m.splitlines() if l.startswith("cursor_before")]
        ca = [l.split("=")[1] for l in m.splitlines() if l.startswith("cursor_after")]
        cur = f"{cb[0]}>{ca[0]}" if cb and ca else ""
    except Exception:
        pass
    print(f"| {name} | {ok} | {adapter} | {fps} | {took} | {' > '.join(seq)} | {loaded} | {g.get('button_presses','-')} | {g.get('focused','-')} | {g.get('line_text','-')} | {g.get('tooltip_windows','-')} | {g.get('win_size','-')}/{g.get('vp_size','-')} | {cur} |")
