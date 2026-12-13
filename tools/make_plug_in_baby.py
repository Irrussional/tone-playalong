"""Generates songs/muse_plug_in_baby.json. PRIVATE PROTOTYPE, NOT FOR PUBLIC RELEASE: copyrighted
composition, needs a publisher licence before any chart ships. The chart is a simplified practice
riff set written for this prototype in the song's key (B minor), tempo (~136 bpm) and standard
tuning. It is not a transcription and was not copied from a tab site. Single notes only.
Shares the chart helpers with make_linkin_park.py."""
from make_linkin_park import Chart, tone, write, _

STANDARD = [64, 59, 55, 50, 45, 40]  # string 1 (high E) first


def s(string, fret):
    return (string, fret)


def plug_in_baby():
    # B minor. Lead box around 7th position: B=s3f4/s2f0... use upper frets for the fuzz lead.
    # String 3 (G): 4 B, 7 D, 9 E, 11 F#. String 2 (B): 7 F#, 8 G, 10 A, 12 B. String 1: 10 D, 12 E, 14 F#.
    c = Chart()
    c.section("Intro lead riff (fuzz)", "lead")
    r1 = [s(2, 12), s(3, 11), s(2, 10), s(3, 11), s(2, 8), s(3, 11), s(2, 7), s(3, 11)]
    r2 = [s(2, 12), s(3, 11), s(2, 10), s(3, 11), s(1, 10), s(2, 12), s(1, 12), "-"]
    r3 = [s(2, 8), s(3, 7), s(2, 7), s(3, 7), s(2, 8), s(3, 9), s(2, 10), s(3, 9)]
    r4 = [s(2, 7), s(3, 11), s(2, 7), s(3, 9), s(3, 11), "-", "-", _]
    for bar in (r1, r2, r3, r4):
        c.bar(bar)
    c.section("Verse (low fuzz riff)", "verse")
    v1 = [s(5, 2), _, s(5, 2), s(5, 2), s(6, 3), _, s(6, 2), _]
    v2 = [s(5, 2), _, s(5, 2), s(5, 2), s(5, 0), _, s(5, 5), _]
    for bar in (v1, v2, v1, [s(5, 2), _, s(5, 2), s(5, 2), s(4, 4), "-", s(5, 5), _]):
        c.bar(bar)
    c.section("Chorus (wide open fuzz)", "chorus")
    k1 = [s(6, 3), "-", s(6, 3), _, s(5, 0), "-", s(5, 0), _]
    k2 = [s(5, 2), "-", s(5, 2), _, s(6, 2), "-", "-", _]
    for bar in (k1, k2, k1, [s(5, 2), "-", s(5, 5), _, s(5, 2), "-", "-", _]):
        c.bar(bar)
    c.section("Lead riff again", "lead")
    for bar in (r1, r2, r3, [s(2, 7), s(3, 11), s(2, 7), s(3, 9), s(3, 4), "-", "-", "-"]):
        c.bar(bar)
    tones = [
        # Searing octave-fuzz-style lead: maximum gain, pushed upper mids and treble, short slap.
        tone("lead", "Searing fuzz lead", "#e879f9", 16, 1.0, -2, 6, 4, -52, -8.9, (110, 0.12, 0.1)),
        tone("verse", "Gritty low fuzz", "#22d3ee", 10, 0.75, 3, 1, 0, -55, -7.6),
        tone("chorus", "Wide open fuzz wall", "#fbbf24", 14, 0.95, 2, -1, 3, -50, -5.4),
    ]
    return {"title": "Plug In Baby (practice riffs)", "composer": "Muse (private prototype chart, not for release)",
            "bpm": 136, "beats_per_bar": 4, "click_every": 1.0, "count_in_beats": 4.0,
            "tuning": STANDARD, "tones": tones, "sections": c.sections, "notes": c.notes}


if __name__ == "__main__":
    write("muse_plug_in_baby.json", plug_in_baby())
