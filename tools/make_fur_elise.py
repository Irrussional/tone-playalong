"""Generates songs/fur_elise.json: the opening theme of Beethoven's Fur Elise (public domain),
played three times, each pass with its own tone (clean -> crunch -> lead).
Guitar sounds an octave below the piano right hand, so it fits open position.
Timing unit: beats (quarter notes). The piece is in 3/8, so one bar = 1.5 beats, one 16th = 0.25."""
import json

# (string, fret) in standard tuning; string 1 = high E.
P = {"E4": (1, 0), "D#4": (2, 4), "B3": (2, 0), "D4": (2, 3), "C4": (2, 1),
     "A3": (3, 2), "C3": (5, 3), "E3": (4, 2), "G#3": (3, 1)}
S = 0.25  # one sixteenth in beats

def theme(start, last):
    """start = beat of the pickup. Returns list of (beat, dur, name)."""
    n = []
    def add(step, name, dur=1):
        n.append((start + step * S, dur * S, name))
    add(0, "E4"); add(1, "D#4")
    bar = 2  # m1 starts 2 sixteenths after the pickup
    run = ["E4", "D#4", "E4", "B3", "D4", "C4"]
    for m, kind in enumerate(["run", "A", "B", "C", "run", "A", "B2", "end"]):
        b = bar + m * 6
        if kind == "run":
            for i, x in enumerate(run): add(b + i, x)
        elif kind == "A":
            add(b, "A3", 2); add(b + 3, "C3"); add(b + 4, "E3"); add(b + 5, "A3")
        elif kind == "B":
            add(b, "B3", 2); add(b + 3, "E3"); add(b + 4, "G#3"); add(b + 5, "B3")
        elif kind == "C":
            add(b, "C4", 2); add(b + 3, "E3"); add(b + 4, "E4"); add(b + 5, "D#4")
        elif kind == "B2":
            add(b, "B3", 2); add(b + 3, "E3"); add(b + 4, "C4"); add(b + 5, "B3")
        elif kind == "end":
            add(b, "A3", 6 if last else 4)
    return n

tones = [
    {"id": "clean", "name": "Glassy clean", "color": "#4fa3ff",
     "input_gain_db": 0, "drive": 0.05, "bass_db": 1, "mid_db": -2, "treble_db": 2,
     "gate_db": -70, "delay_ms": 0, "delay_mix": 0, "delay_feedback": 0, "level_db": 2.5},
    {"id": "crunch", "name": "Edge-of-breakup crunch", "color": "#ffb347",
     "input_gain_db": 6, "drive": 0.45, "bass_db": 0, "mid_db": 3, "treble_db": 0,
     "gate_db": -60, "delay_ms": 0, "delay_mix": 0, "delay_feedback": 0, "level_db": -10},
    {"id": "lead", "name": "Singing lead + delay", "color": "#ff5c7a",
     "input_gain_db": 12, "drive": 0.85, "bass_db": -1, "mid_db": 5, "treble_db": 1,
     "gate_db": -55, "delay_ms": 380, "delay_mix": 0.22, "delay_feedback": 0.3, "level_db": -8.5},
]
notes, sections = [], []
names = [("Theme (clean)", "clean"), ("Theme again (crunch)", "crunch"), ("Theme, lead voice", "lead")]
for i, (nm, tone) in enumerate(names):
    start = 1.0 + 12 * i
    sections.append({"name": nm, "start_beat": start, "tone": tone})
    notes += theme(start, last=(i == len(names) - 1))
song = {
    "title": "Für Elise (opening theme)",
    "composer": "Ludwig van Beethoven (public domain)",
    "bpm": 66, "beats_per_bar": 1.5, "click_every": 0.5, "count_in_beats": 3.0,
    "tuning": [64, 59, 55, 50, 45, 40],
    "tones": tones, "sections": sections,
    "notes": [{"beat": b, "dur": d, "string": P[x][0], "fret": P[x][1]} for b, d, x in notes],
}
json.dump(song, open("songs/fur_elise.json", "w"), indent=1, ensure_ascii=False)
print(len(notes), "notes, ends at beat", max(b + d for b, d, _ in notes))
