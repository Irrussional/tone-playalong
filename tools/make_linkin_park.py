"""Generates three PRIVATE PROTOTYPE song files: songs/lp_papercut.json, lp_with_you.json,
lp_by_myself.json.

NOT FOR PUBLIC RELEASE. These songs are copyrighted compositions; shipping any chart needs a
publisher print licence. The charts are simplified practice riffs written for this prototype in
each song's key, tempo and tuning. They are not transcriptions and were not copied from tab sites.
The point of these files is the tones: each song section loads its own predefined tone.

Tuning for all three: drop C# (drop D down a half step), C# G# C# F# A# D# low to high.
Charts are single notes (the root of each power chord): the note detector is monophonic and
does not register power chords yet.
Timing unit: beats (quarter notes). E8 = one eighth note = 0.5 beat.
"""
import json
import os

DROP_CS = [63, 58, 54, 49, 44, 37]  # string 1 (high D#) first
E8 = 0.5


def tone(id, name, color, gain, drive, bass, mid, treble, gate, level, delay=(0, 0, 0)):
    return {"id": id, "name": name, "color": color, "input_gain_db": gain, "drive": drive,
            "bass_db": bass, "mid_db": mid, "treble_db": treble, "gate_db": gate,
            "delay_ms": delay[0], "delay_mix": delay[1], "delay_feedback": delay[2], "level_db": level}


# Shared Hybrid Theory chorus sound: tight, very high gain, slight mid scoop, hard gate.
def wall(name="Drop-C# rectifier wall", color="#ff4d4d", level=-4.5):
    return tone("wall", name, color, 14, 0.95, 3, -3, 3, -48, level)


class Chart:
    def __init__(self):
        self.notes, self.sections, self.beat = [], [], 1.0

    def section(self, name, tone_id):
        self.sections.append({"name": name, "start_beat": self.beat, "tone": tone_id})

    def bar(self, cells, beats_per_bar=4):
        """cells: one entry per eighth note; (string, fret) plays, None rests.
        A note lasts until the next cell that is not '-' (tie)."""
        assert len(cells) == beats_per_bar * 2, cells
        for i, c in enumerate(cells):
            if c is None or c == "-":
                continue
            ties = 1
            while i + ties < len(cells) and cells[i + ties] == "-":
                ties += 1
            self.notes.append({"beat": self.beat + i * E8, "dur": ties * E8 * 0.9,
                               "string": c[0], "fret": c[1]})
        self.beat += beats_per_bar

    def rest(self, bars=1, beats_per_bar=4):
        self.beat += bars * beats_per_bar


def low(f):
    return (6, f)


def five(f):
    return (5, f)


_ = None


def song(title, bpm, tones, chart):
    return {"title": title, "composer": "Linkin Park (private prototype chart, not for release)",
            "bpm": bpm, "beats_per_bar": 4, "click_every": 1.0, "count_in_beats": 4.0,
            "tuning": DROP_CS, "tones": tones, "sections": chart.sections, "notes": chart.notes}


def papercut():
    # C# minor, ~151 bpm. Low string: 0 C#, 3 E, 5 F#, 7 G#, 8 A, 10 B.
    c = Chart()
    c.section("Verse riff (palm-muted)", "verse")
    a = [low(0), low(0), _, low(0), low(3), _, low(0), _]
    b = [low(0), low(0), _, low(0), low(5), _, low(3), _]
    for bar in (a, b, a, [low(0), low(0), _, low(0), low(7), "-", low(5), _]):
        c.bar(bar)
    c.section("Chorus (full gain)", "wall")
    ch1 = [low(0), low(0), low(0), low(0), low(8), low(8), low(8), low(8)]
    ch2 = [low(10), low(10), low(10), low(10), low(7), "-", low(5), _]
    for bar in (ch1, ch2, ch1, [low(10), low(10), low(12), "-", low(0), "-", "-", _]):
        c.bar(bar)
    c.section("Verse riff again", "verse")
    for bar in (a, b, a, b):
        c.bar(bar)
    c.section("Last chorus", "wall")
    for bar in (ch1, ch2, ch1, [low(10), "-", low(7), "-", low(0), "-", "-", "-"]):
        c.bar(bar)
    tones = [tone("verse", "Tight dark chug", "#c084fc", 9, 0.7, 2, 0, -2, -50, -6.8), wall()]
    return song("Papercut (practice riffs)", 151, tones, c)


def with_you():
    # E minor, ~98 bpm. Low string: 3 E, 5 F#, 6 G, 8 A, 10 B. String 5: 3 B, 5 C#, 6 D, 8 E.
    c = Chart()
    c.section("Verse (gritty, low gain)", "verse")
    v1 = [low(3), _, low(3), low(3), _, low(6), low(5), _]
    v2 = [low(3), _, low(3), low(3), _, low(5), low(1), _]
    for bar in (v1, v2, v1, [low(3), _, low(3), low(3), five(3), "-", low(10), _]):
        c.bar(bar)
    c.section("Chorus (full gain)", "wall")
    k1 = [low(3), low(3), low(3), low(3), low(8), low(8), low(6), low(6)]
    k2 = [low(1), low(1), low(1), low(1), low(3), "-", "-", _]
    for bar in (k1, k2, k1, [low(1), low(1), low(5), low(5), low(3), "-", "-", _]):
        c.bar(bar)
    c.section("Bridge (gritty)", "verse")
    for bar in ([five(8), _, five(6), _, five(3), _, low(10), _], [low(8), _, low(6), _, low(3), "-", "-", _]):
        c.bar(bar)
        c.bar(bar)
    c.section("Last chorus", "wall")
    for bar in (k1, k2, k1, [low(1), low(1), low(5), "-", low(3), "-", "-", "-"]):
        c.bar(bar)
    tones = [tone("verse", "Mid-forward grit", "#facc15", 6, 0.5, 0, 5, 1, -55, -11.3),
             wall(color="#fb7185")]
    return song("With You (practice riffs)", 98, tones, c)


def by_myself():
    # F# minor, ~103 bpm. Low string: 0 C#, 2 D#, 3 E, 5 F#, 7 G#, 8 A, 10 B.
    c = Chart()
    c.section("Verse (dark crunch + delay)", "verse")
    v1 = [low(5), _, low(5), _, low(5), low(8), low(7), _]
    v2 = [low(5), _, low(5), _, low(3), "-", low(0), _]
    for bar in (v1, v2, v1, v2):
        c.bar(bar)
    c.section("Chorus (full gain)", "wall")
    k1 = [low(5), low(5), low(5), low(5), low(3), low(3), low(3), low(3)]
    k2 = [low(1), low(1), low(1), low(1), low(0), "-", "-", _]
    for bar in (k1, k2, k1, k2):
        c.bar(bar)
    c.section("Breakdown (half-time, heavier)", "break")
    for bar in ([low(0), "-", "-", _, low(0), "-", low(1), _], [low(0), "-", "-", _, low(3), "-", low(1), _]):
        c.bar(bar)
        c.bar(bar)
    c.section("Last chorus", "wall")
    for bar in (k1, k2, k1, [low(1), low(1), low(0), "-", low(5), "-", "-", "-"]):
        c.bar(bar)
    tones = [tone("verse", "Dark crunch, short delay", "#38bdf8", 8, 0.65, 3, -2, -1, -52, -6.8, (290, 0.15, 0.2)),
             wall(color="#f97316"),
             tone("break", "Saturated breakdown", "#a3e635", 16, 1.0, 4, -4, 2, -46, -3.3)]
    return song("By Myself (practice riffs)", 103, tones, c)


def write(fname, s):
    here = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "songs")
    with open(os.path.join(here, fname), "w") as f:
        json.dump(s, f, indent=1, ensure_ascii=False)
    end = max(n["beat"] + n["dur"] for n in s["notes"])
    print(f"{fname}: {len(s['notes'])} notes, {end / s['bpm'] * 60:.0f} s, sections {[x['tone'] for x in s['sections']]}")


if __name__ == "__main__":
    for fname, s in (("lp_papercut.json", papercut()), ("lp_with_you.json", with_you()), ("lp_by_myself.json", by_myself())):
        write(fname, s)
