"""Writes crates/audio/tests/fixtures/eq_golden.json: the reference response of the equalizer.

Independent of the Rust and TypeScript code: plain RBJ "Audio EQ Cookbook" formulas
(https://www.w3.org/TR/audio-eq-cookbook/), shelves parametrised by Q (alpha = sin(w0) / 2Q),
the magnitude taken from H(z) on the unit circle. Standard library only; the same bytes on
every run.

The rules it measures (specs/018-equalizer/plan.md):
- a band that is off, or whose frequency is at or above 0.45 of the rate, is left out;
- the response is the sum of the bands' responses in dB;
- headroom = -max(0, peak of the summed response) over 512 log points from 20 Hz to 20 kHz,
  both ends included, plus the centre of every band that is in the sound.

    python specs/018-equalizer/golden.py
"""

import cmath
import json
import math
from pathlib import Path

OUT = Path(__file__).resolve().parents[2] / "crates/audio/tests/fixtures/eq_golden.json"

RATES = [16000, 44100, 48000, 96000, 192000]
TOP_OF_RATE = 0.45


def coefficients(kind, f0, gain_db, q, fs):
    a = 10.0 ** (gain_db / 40.0)
    w0 = 2.0 * math.pi * f0 / fs
    cw = math.cos(w0)
    alpha = math.sin(w0) / (2.0 * q)
    if kind == "peak":
        b = (1 + alpha * a, -2 * cw, 1 - alpha * a)
        den = (1 + alpha / a, -2 * cw, 1 - alpha / a)
        return b, den
    k = 2 * math.sqrt(a) * alpha
    if kind == "lowShelf":
        b = (
            a * ((a + 1) - (a - 1) * cw + k),
            2 * a * ((a - 1) - (a + 1) * cw),
            a * ((a + 1) - (a - 1) * cw - k),
        )
        den = (
            (a + 1) + (a - 1) * cw + k,
            -2 * ((a - 1) + (a + 1) * cw),
            (a + 1) + (a - 1) * cw - k,
        )
        return b, den
    if kind == "highShelf":
        b = (
            a * ((a + 1) + (a - 1) * cw + k),
            -2 * a * ((a - 1) + (a + 1) * cw),
            a * ((a + 1) + (a - 1) * cw - k),
        )
        den = (
            (a + 1) - (a - 1) * cw + k,
            2 * ((a - 1) - (a + 1) * cw),
            (a + 1) - (a - 1) * cw - k,
        )
        return b, den
    raise ValueError(kind)


def band_db(band, fs, hz):
    b, a = coefficients(band["kind"], band["hz"], band["gainDb"], band["q"], fs)
    z = cmath.exp(-2j * math.pi * hz / fs)
    h = (b[0] + b[1] * z + b[2] * z * z) / (a[0] + a[1] * z + a[2] * z * z)
    return 20.0 * math.log10(abs(h))


def audible(bands, fs):
    return [x for x in bands if x["on"] and x["hz"] < TOP_OF_RATE * fs]


def response_db(bands, fs, hz):
    return sum((band_db(x, fs, hz) for x in audible(bands, fs)), 0.0)


def headroom_db(bands, fs):
    points = [20.0 * 1000.0 ** (i / 511.0) for i in range(512)]
    points += [x["hz"] for x in audible(bands, fs)]
    return -max(0.0, max(response_db(bands, fs, f) for f in points))


def frequencies(fs):
    """64 log-spaced points from 20 Hz to 20 kHz, or to just under Nyquist."""
    top = min(20000.0, 0.495 * fs)
    return [round(20.0 * (top / 20.0) ** (i / 63.0), 4) for i in range(64)]


def band(kind, hz, gain_db, q, on=True):
    return {"kind": kind, "hz": hz, "gainDb": gain_db, "q": q, "on": on}


def preset(gains):
    shapes = [
        ("lowShelf", 80, 0.71),
        ("peak", 250, 1.0),
        ("peak", 1000, 1.0),
        ("peak", 4000, 1.0),
        ("highShelf", 10000, 0.71),
    ]
    return [band(kind, hz, g, q) for (kind, hz, q), g in zip(shapes, gains)]


SETS = [
    ("peak alone", [band("peak", 1000, 6.0, 1.41)]),
    ("low shelf alone", [band("lowShelf", 105, -7.5, 0.71)]),
    ("high shelf alone", [band("highShelf", 6000, 5.0, 0.71)]),
    ("preset bassUp", preset([4.5, 0, 0, 0, 0])),
    ("preset trebleUp", preset([0, 0, 0, 0.5, 4])),
    ("preset vocal", preset([-2, -1, 2, 2.5, 0])),
    ("preset warm", preset([2.5, 1, 0, -1, -2.5])),
    ("preset quiet", preset([5, 1, 0, 0.5, 3])),
    (
        "ten bands",
        [
            band("lowShelf", 105, 6.5, 0.7),
            band("peak", 31, -3.0, 1.2),
            band("peak", 180, -4.5, 0.6),
            band("peak", 420, 1.5, 2.0),
            band("peak", 1300, -2.0, 1.8),
            band("peak", 2900, 3.5, 2.5),
            band("peak", 3400, 4.0, 3.0),
            band("peak", 5500, -5.5, 4.0),
            band("peak", 8000, 12.0, 5.0, on=False),
            band("highShelf", 11000, -2.0, 0.7),
        ],
    ),
    (
        "extreme q",
        [band("peak", 50, 12.0, 20.0), band("peak", 2000, -12.0, 0.1), band("peak", 8.5, 9.0, 20.0)],
    ),
    (
        "extreme gain",
        [band("lowShelf", 40, 24.0, 0.71), band("peak", 3000, -24.0, 4.0), band("highShelf", 12000, 24.0, 0.71)],
    ),
    (
        "above 0.45 of 16 kHz",
        [band("peak", 7100, 4.0, 2.0), band("peak", 7200, 6.0, 2.0), band("highShelf", 10000, 8.0, 0.71)],
    ),
]


def clean(x):
    # Rounded, and never "-0.0".
    return round(x, 9) + 0.0


def self_check():
    """The cookbook's own properties, so a typo above cannot pass into the file."""
    fs = 48000
    near = lambda got, want: abs(got - want) < 1e-6 or (_ for _ in ()).throw(AssertionError((got, want)))
    near(band_db(band("peak", 1000, 6.0, 1.0), fs, 1000), 6.0)
    near(band_db(band("peak", 1000, 6.0, 1.0), fs, 0), 0.0)
    near(band_db(band("lowShelf", 200, -5.0, 0.71), fs, 0), -5.0)
    near(band_db(band("lowShelf", 200, -5.0, 0.71), fs, fs / 2), 0.0)
    near(band_db(band("lowShelf", 200, -5.0, 0.71), fs, 200), -2.5)
    near(band_db(band("highShelf", 5000, 4.0, 0.71), fs, fs / 2), 4.0)
    near(band_db(band("highShelf", 5000, 4.0, 0.71), fs, 0), 0.0)
    near(band_db(band("highShelf", 5000, 4.0, 0.71), fs, 5000), 2.0)


def main():
    self_check()
    assert len(SETS) == 12
    sets = [
        {
            "name": name,
            "bands": bands,
            "expected": [
                {
                    "rate": fs,
                    "headroomDb": clean(headroom_db(bands, fs)),
                    "responseDb": [clean(response_db(bands, fs, f)) for f in frequencies(fs)],
                }
                for fs in RATES
            ],
        }
        for name, bands in SETS
    ]
    golden = {
        "about": "made by specs/018-equalizer/golden.py; do not edit",
        "rates": RATES,
        "frequencies": {str(fs): frequencies(fs) for fs in RATES},
        "sets": sets,
    }
    # One set per line keeps the diff readable.
    head = {k: golden[k] for k in ("about", "rates", "frequencies")}
    dump = lambda x: json.dumps(x, separators=(",", ":"))
    text = dump(head)[:-1] + ',"sets":[\n' + ",\n".join(dump(s) for s in sets) + "\n]}\n"
    assert json.loads(text) == golden
    OUT.write_bytes(text.encode("ascii"))
    print(f"{OUT.name}: {len(sets)} sets, {len(RATES)} rates, {len(text)} bytes")


if __name__ == "__main__":
    main()
