# Equalizer for Mixtape: research and recommended design

Date 2026-12-22. PC first, phone later. Input for a Spec Kit spec; no code was changed.

Evidence tags:
- **[S]** read in the linked source (web pages partly through a summarising fetcher, raw files directly)
- **[S*]** seen only in search-result text, page not opened: treat as a lead
- **[R]** read in our repo (worktree `agent-ab60fda97aef8e55d`, HEAD 9b54b40 plus its uncommitted merge of main, so line numbers may shift)
- **[M]** measured by me with small standalone scripts (synthetic signals, this PC, no repo build, no sound played)
- **[I]** my inference or design judgement

## 1. Recommendation in short

1. One parametric chain, at most 32 biquads, run in the **output callback** after the ring and before volume. It then acts almost at once and only once, on the already mixed stream.
2. RBJ (Audio EQ Cookbook) coefficients, TDF2 structure, **f64** state, own code (about 200 lines), no new dependency.
3. Every change (drag, preset, bypass, band added) is a **20-30 ms crossfade between the old and new chain**, not coefficient interpolation. When flat or off, the chain is skipped and output stays bit-exact.
4. Automatic preamp from the real summed curve, plus the existing soft limiter as a safety net after the volume stage, only while the EQ is active.
5. One interactive curve with five dots already placed: drag up or down in simple mode, everything else in expert mode. Spectrum behind it. Loudness-matched "compare" button.
6. Two layers in the data model: **headphone correction (per output device)** and **taste (global)**.
7. Headphone profiles from **OPRA** (AutoEq plus oratory1990's own presets, CC BY-SA 4.0), bundled as a file of roughly 0.7 MB; import and export of Equalizer APO text.

## 2. Our engine: facts that decide the design [R]

Signal path:

```
engine thread: decode -> stereo -> resample to device rate -> normalisation gain (+soft limit if boosting)
               -> crossfade / smart mix (+soft limit) -> 300 ms ring
callback:      ring.pop -> pause ramp * volume * flush ramp * sleep fader -> device layout
```

| Fact | Where |
|---|---|
| Interleaved stereo f32 everywhere; device rate = default WASAPI shared config | `crates/audio/src/output.rs:1-8`, `339-353` |
| Ring is 300 ms | `output.rs:22` |
| Callback never allocates, locks or logs; talks through atomics | `output.rs:4-5`, `26-47` |
| Per-frame loop where the EQ would sit: between pop and `g` | `output.rs:185-208` |
| Volume is applied in the callback, so after the ring | `output.rs:206-208` |
| Flush: ramp down, discard the ring, acknowledge | `output.rs:168-178`, `219-225` |
| Source fades in over 10 ms after load or seek | `crates/audio/src/pipeline.rs:12`, `112-114`, `149-158` |
| Resampling happens before gain, at the device rate, so EQ after it needs one rate only | `pipeline.rs:133-142` |
| Normalisation: -14 LUFS target, cut up to 20 dB, boost at most 3 dB and only with a known true peak, ceiling -1 dBTP | `crates/audio/src/gain.rs:6-36` |
| `soft_limit`: tanh waveshaper with a knee at 0.891 (about -1 dBFS). No look-ahead, no true peak | `gain.rs:14`, `107-114` |
| Used only when a source is boosted, and always in the crossfade mixer | `pipeline.rs:189-200`, `crossfade.rs:90-91` |
| Crossfade and smart transitions are mixed **before** the ring: one stream reaches the device | `engine.rs:7-13` |
| An RBJ TDF2 biquad (f32; low shelf, LP, HP) already exists for smart transitions | `crates/audio/src/smart.rs:332-416` |
| A radix-2 FFT with a Hann window exists; the transform itself reuses its buffers | `crates/audio/src/fft.rs` |
| Output is reopened on error, default-device change or stall; the sleep fader is re-applied there | `engine.rs:1001-1023`, `1028-1057` |
| Engine commands and their player wrappers (pattern to copy: `Normalize`) | `engine.rs:563-567`, `crates/player/src/player.rs:526` |
| Preferences are one JSON value under key `prefs` in SQLite `settings`; the UI saves the whole object | `crates/session/src/commands/settings.rs:14`, `62-97`, `155-166` |
| Preferences are pushed to the engine when it starts | `settings.rs:135-141` |
| Volume is a lightweight command separate from `prefs_set` | `crates/session/src/commands/player.rs:186` |
| `Slider.svelte` already separates `oninput` (while dragging) from `onchange` (release) | `ui/src/lib/ui/Slider.svelte` |
| **Name clash:** `Equalizer.svelte` is the "now playing" bars animation | `ui/src/lib/ui/Equalizer.svelte` |
| Android takes `mixtape-audio`, `mixtape-player`, etc. as git dependencies by tag, not `mixtape-session`; it has its own `prefs.rs` | `../mixtape-android/src-tauri/Cargo.toml`, `src/prefs.rs:91` |

Device change on Windows [S, cpal 0.18.2 source]: WASAPI never rebinds the client. cpal reports `StreamInvalidated` when the default device changes (`src/host/wasapi/stream.rs`, `default_device_change_error`). Our error callback treats that as failed and the engine reopens the output. So `Output::open` runs for every device, and **that is the right hook for per-device profiles and for recalculating coefficients**. The device name is available there (`Device::description`, which prefers the Windows friendly name).

Constitution points that bind this feature (`.specify/memory/constitution.md`):
- I: sound is processed in Rust; Rust sends the UI at most 10 events per second and the UI interpolates; 60 fps; 150 MB idle RAM.
- II: full keyboard access; fine tuning hidden behind an explicit button.
- III: works offline.
- V: a new dependency needs a concrete reason.
- Tests never touch the network.

## 3. How the best products do it

| Product | What it does | Lesson |
|---|---|---|
| Equalizer APO [S][1] | System-wide text config: any number of filters, `Preamp`, `GraphicEQ`, per-`Device` blocks | De facto exchange format. Preamp is manual |
| Peace (APO GUI) [S*] | Up to 31 sliders, graph, AutoEq import, profiles, effects panel | Praised for hiding APO's own UI; criticised as cluttered, "a ton of redundant stuff" |
| Poweramp Equalizer [S*] | Graphic 5-32 bands or a separate parametric mode, +/-15 dB, bass/treble tone, limiter, presets per device | Per-device assignment is a headline feature. Graphic and parametric presets are kept apart |
| Wavelet [S*] | 9-band graphic, AutoEq, limiter with automatic preamp, channel balance | AutoEq's wiki calls it the best EQ app on Android [S][2] |
| foobar2000 [S][3] | xnor's Graphic Equalizer: 31 bands, +/-12 dB in 0.1 dB steps, minimum phase "to eliminate pre-echo", import/export | Users asked for a parametric EQ with an interactive curve [S*] |
| Roon [S][4][5] | Parametric EQ, separate manual headroom (start at -3 dB), clipping indicator triggered by one sample | Forum threads are full of clipping questions and requests for automatic headroom [S*]. Make it automatic |
| Spotify [S][6] | On/off, presets, drag dots on a curve | The simple model people know. Repeated complaints that turning the EQ on lowers the volume [S*][7] |
| Apple Music, Windows [S][8] | More than 20 presets, sliders, own presets, a preset per song | Per-song presets exist, set by hand in the song's properties |
| eqMac [S][9] | Three levels: Basic (bass/mid/treble), Advanced (10 bands), Expert (unlimited, curve, spectrum); presets switch by device | Good precedent for simple and expert levels |
| SoundSource [S][10] [S*] | 10-band EQ, headphone EQ from AutoEq data, simplified in version 6 with advanced controls behind a click | Simple first, detail on demand |
| EasyEffects [S*] | APO import; its APO-mode filters are bilinear biquads, as in APO | APO text implies bilinear RBJ filters |
| FabFilter Pro-Q [S][11] | See section 8 | Reference for curve interaction |
| Qobuz | I found no evidence of a built-in EQ | Could not verify |

What users value: dragging on a curve, headphone profiles, automatic switching by device, one-click bypass. What they complain about: volume drop, clipping, cluttered screens, manual preamp. The complaint evidence is mostly forum text and is anecdotal.

## 4. DSP

### 4.1 Parametric or graphic
- AutoEq's wiki: graphic sliders "don't offer enough flexibility"; with 10 parametric filters most headphones can be corrected [S][2].
- Bands of a cascade graphic EQ interact. This is the central problem in the literature (Välimäki, Liski, Rämö) [S*][12].
- [M] ten octave bands, naive gains, all sliders at +6 dB:

| Q | Real peak | Worst error at a slider's own frequency |
|---|---|---|
| 1.0 | +10.9 dB | 4.9 dB |
| 1.41 | +8.8 dB | 2.8 dB |
| 2.0 | +7.6 dB | 1.6 dB |

- [M] iterating a 10x10 linear solve brings the error at the band centres to 0 and the peak to about 6.0-6.1 dB. So an honest graphic EQ is possible later on the same chain.

**Choice:** one parametric chain. A graphic view, if ever wanted, is a different editor over the same chain.
**Rejected:** a separate 10- or 31-band graphic engine: two models, two preset kinds (Poweramp's situation), and sliders that lie unless solved.

### 4.2 Filter design: RBJ or matched
- The W3C Audio EQ Cookbook uses the bilinear transform with prewarping of frequency and bandwidth [S][13]. Its response cramps near Nyquist.
- Matched designs: Orfanidis peaking, Vicanek 2016 (closed form; lowpass, bandpass, highpass, peaking) [S][14], Vicanek 2024, revised 2025 (Butterworth shelves) [S][15]. In Vicanek's lowpass one step "requires double precision".
- [M] largest deviation of RBJ from the analogue curve, 20 Hz to 20 kHz:

| Filter | 44.1 kHz | 48 kHz | 96 kHz |
|---|---|---|---|
| Peak 4 kHz +6 dB Q1 | 0.35 dB | 0.29 | 0.08 |
| Peak 8 kHz +6 dB Q1 | 1.3 | 1.1 | 0.29 |
| Peak 10 kHz +6 dB Q1 | 2.0 | 1.7 | 0.45 |
| Peak 16 kHz +6 dB Q1.41 | 3.9 | 3.3 | 0.65 |
| High shelf 10 kHz +6 dB Q0.7 | 0.73 | 0.62 | 0.16 |

**Choice: RBJ.** AutoEq's optimiser uses these exact RBJ formulas, by default at 44.1 kHz [S][16], so its published filters already account for the cramping. A matched filter would play an imported profile *less* accurately. The UI draws the real digital response at the device's rate, so what you see is what you hear.
**Rejected for v1:** matched designs (benefit only for hand-made bands above about 8 kHz), oversampling (cost for the same small gain).

### 4.3 Topology and precision
- `biquad` crate docs: DF2T suits static filters and has the best numerical stability; they advise DF1 for retuning online [S][17]. The state-variable filter (SVF) is the usual recommendation for modulation (Simper [S][18]; Wishnick, DAFx-14 [S*][19]).
- [M] f32 TDF2 error relative to the signal, peak +6 dB: 20 Hz Q1 at 48 kHz: -62 dB; 20 Hz Q10 at 48 kHz: -54 dB; the same at 192 kHz: -37 dB; 1 kHz Q1 at 48 kHz: -115 dB. **f32 is not good enough for bass bands.**
- [M] CPU, stereo 48 kHz, f64, scalar, share of one core: 10 bands 0.18 % (SVF 0.32 %), 20 bands 0.39 %, 32 bands 0.67 %.

**Choice:** TDF2 with f64 coefficients and state, f32 in and out. The structure's weakness (changing coefficients while running) is avoided by 4.4.

### 4.4 Changing parameters without clicks
[M] worst case over 24 switch points. "Residue" is peak energy above 6 kHz produced by a low sine; lower is better.

| Method | 0 to +12 dB at 100 Hz, 100 Hz sine at -6 dBFS |
|---|---|
| Instant change, TDF2 | -54 dBFS |
| Instant change, SVF (Simper form) | -11 dBFS |
| 20 ms ramp, coefficients every 32 samples, TDF2 / SVF | -80 / -34 dBFS |
| 20 ms ramp, coefficients every sample, TDF2 / SVF | -110 / -70 dBFS |
| **Crossfade old and new chain, 20 ms, new chain warmed up** | **-117 dBFS** |

- In a harder case (1 kHz to 8 kHz at +12 dB, sine at -12 dBFS) an instant TDF2 change gave -22 dBFS, a 30 ms ramp -58, a crossfade with a cold new chain -112.
- Ramping frequency at 40 to 200 Hz also gave a level bump of up to 6 dB; the crossfade gave none.
- Remaining flaw: a cold or state-copied new chain with an extreme band (30 to 60 Hz, +12 dB, Q4) overshoots by 2.3-2.6 dB for a moment. A fully warmed chain does not. Running the new chain silently for a few tens of ms first should reduce it (not tested).
- These are single synthetic tests, not a listening test. The SVF numbers apply to this form, where the output mix gain changes at once; they do not show SVF is bad in general.

**Choice: crossfade of two chains.** It covers every kind of change, including a different number of bands and bypass, and needs no argument about time-varying stability because each chain is fixed. The cost is double only during a change.
During a drag: the UI sends at most one update per frame; when a crossfade ends, the callback takes the newest waiting settings and skips the ones in between.

### 4.5 Phase
- Minimum phase (plain biquads): no latency, no pre-echo. Linear phase needs long FIR filters with noticeable delay (LSP manual [S][20]); APO notes a linear-phase filter's latency is half its length [S][1].
- **Choice:** minimum phase only. Linear phase is a mastering tool; for a player it adds latency on every seek and pre-ringing in bass.

### 4.6 Life cycle details
| Event | Behaviour | Why |
|---|---|---|
| Gapless track change, crossfade | Keep state | The stream is continuous |
| Seek, manual skip (flush) | **Zero the state** when the ring is discarded | Otherwise the old bass tail starts abruptly over the new 10 ms fade-in [I] |
| Pause | Freeze state (no frames are popped) | Resume fades in from the same point |
| Device or rate change | New `Renderer`, coefficients for the new rate | Same place as the sleep fader restore, `engine.rs:1007-1012` |
| Band at or above about 0.45 of the sample rate | Leave that band out, tell the UI | Headsets in call mode can run at 16 kHz [I] |
| Long silence | Set tiny state values to zero once per block | [M] no slowdown in 60 s of f64 silence; values became denormal after about 40 s |

Do not set the CPU's flush-to-zero flag: Rust documents changing it as immediate undefined behaviour [S][21]; the `no_denormals` crate repeats that warning.

### 4.7 Where the chain runs
| Place | For | Against |
|---|---|---|
| **Callback, after the ring** | Change is heard within the device buffer; one instance; `Renderer` is testable without a device | Real-time code: no allocation, locks or logging |
| Engine thread, on the mixed stream before the ring | Not real-time | Up to 300 ms delay while dragging, or a flush with an audible dip at every step |
| Per track in `Pipeline` | Would allow per-track EQ | Two chains in a crossfade, state lost at gapless joins, same 300 ms delay |

**Choice:** callback. Hand-over: the engine thread computes coefficients and pushes a fixed-size `Copy` struct through a small `rtrb` queue (already a dependency). No `Arc` may be dropped in the callback, since that could free memory there.

## 5. Loudness, clipping, bypass

- Auto preamp = minus the maximum of the summed response, never above 0 dB. AutoEq's PEQ files do the same [S][16]. For OPRA profiles use our own computed value: we also add the taste layer.
- Compute it on a dense log grid (for example 512 points) **plus each band's centre frequency**, so narrow peaks are not missed [I].
- This does not strictly prevent clipping: filters shift phase. [M] with clipped synthetic pink noise peaking at -0.45 dBFS, five typical curves gave output peaks of -1.4 to -3.8 dBFS and no overs. The theoretical bound for a chain similar to AutoEq's HD 800 preset is about 3 dB above what the preamp covers. So overs are possible but should be rare.
- Windows shared mode already has a final limiter that does nothing below about +/-1 and then reduces gain quickly (comment on a Microsoft audio team post [S][22]).
- **Choice:** auto preamp + `soft_limit` as the last step after volume, only while the EQ is active. At lower volume it never acts.
- **Rejected for v1:** a look-ahead true-peak limiter (latency, more code, and it would hide a wrong preamp). Reconsider if a counter of limited samples shows real use.
- Interplay with normalisation: gains simply multiply, and the current gain stays before the ring. Loud masters turned down to -14 LUFS have spare headroom, so the preamp is often more cautious than needed. Using that per track would make the volume of tracks in an album shift: rejected.
- **Volume drop** is the most common complaint about EQs in players. Answers: show the preamp as a readable number with a one-line explanation, and make comparison fair.
- **Compare (A/B):** while held, play the flat signal at `preamp + L`, where `L` is the estimated loudness change of the curve (response weighted by a pink-like music spectrum and K-weighting). `L` cannot exceed the curve's maximum, so the flat signal is never boosted above its original level [I]. The normal on/off switch is a true bypass at original level.

## 6. Headphone correction and exchange formats

### 6.1 Sources
| Source | Licence | Size and content |
|---|---|---|
| AutoEq [S][16] | MIT (repo) | Active (pushed 2026-12-21). Index lists 8,850 profiles. 10 filters + preamp per `ParametricEQ.txt`, about 480 bytes each |
| **OPRA** (started by Roon Labs) [S][23] | Data CC BY-SA 4.0, code MIT | [M] 12,594 EQs, 6,230 products, 714 vendors. Authors: AutoEQ 10,784, oratory1990 1,342, Rtings/AutoEQ 468 |
| oratory1990's own PDFs | **Terms not found** | His hand-tuned presets differ from AutoEq's profiles based on his measurements [S*]. Do not scrape; use the 1,342 published through OPRA |
| squig.link sites | CrinGraph code has a permissive licence [S]; **no terms found for the measurements** | Link out at most; users can paste a filter text |

- [M] `database_v1.jsonl` is 12.6 MB, 1.18 MB gzipped. EQ rows reduced to what we need: 3.3 MB, **0.70 MB gzipped** (vendor and product names add to that).
- Band types in use: peak, low shelf, high shelf, and five low-pass bands in total. Up to 20 bands per profile, almost always 10. Gains -21 to +20 dB, Q up to 12, median preamp -5.9 dB.
- CC BY-SA 4.0 material may be adapted into GPLv3 works, one way only [S][24]. OPRA asks for its logo, a short description and a link in the browser, and more prominent credit for the preset's author [S][23].
- OPRA asks open-source and personal apps to use its mirror (`opra.roonlabs.net`) rather than GitHub [S][25]. The documented address is `http://`; I did not test https.

**Choice:** bundle a trimmed snapshot made by a script at release time. It works offline, needs no network code, and its freshness follows our releases. Read it only when the picker opens.
**Alternative:** download on first use and refresh monthly: fresher data, but more states to design (offline, error, stale).

### 6.2 How far to trust profiles
- Different measurements of the same model disagree. [M, OPRA data] For "Truthear x Crinacle Zero RED (Bass+)", profiles from four sources set the 105 Hz shelf at -2.8, +0.5, -2.0 and -1.0 dB, and ask for +2.3 to +5.9 dB in the main band between about 5 and 8 kHz.
- AutoEq itself treats the range above 10 kHz as an average instead of correcting it precisely [S][16].
- Preferred bass and treble differ between listeners by taste, age and experience (Olive and Welti, AES) [S*][26].
- So the UI should: show the measurement source, offer all variants for a model, have a **strength slider (0-100 %)**, and keep taste separate from correction.

### 6.3 Equalizer APO text
- Import: `Preamp:`, `Filter n: ON|OFF <type> Fc <f> Hz Gain <g> dB Q <q>`. APO accepts `PK`/`Modal`/`PEQ`, `LS`/`LSC`, `HS`/`HSC` (Q optional), `BW Oct` instead of Q, and `LP`, `HP`, `BP`, `NO`, `AP` [S][1]. Unknown lines are ignored, as in APO.
- Details to respect: `LSC`/`HSC` use the centre frequency; `LS 6dB`/`LS 12dB` use the corner frequency; decimal comma, missing filter number and `OFF` must be handled.
- v1 reads PK, LSC, HSC with Q (all AutoEq uses) and reports skipped lines by number. Untrusted text: cap size and band count, reject NaN and infinities, clamp ranges.
- `GraphicEQ:` (AutoEq: about 127 points, 1.3 KB) needs a curve fit or a convolver: later. `Convolution:`: no.
- Export: `Preamp` + `Filter` lines, so a curve can move into APO.

### 6.4 Per-device profiles
- Key by the **friendly device name**, not the endpoint ID: on this machine the ID of one USB DAC changed on reconnect (owner's notes, `~/.claude/notes/k11-audio.md`). Two identical devices would share a profile: acceptable.
- The engine must hold the map and choose at `Output::open`, before the first frame; asking the session afterwards would play the first moments with the wrong curve.
- The headphone cannot be detected behind an analogue output. The user links a headphone to an output once.
- **Double EQ risk:** Equalizer APO is installed on this PC and works system-wide, after us. The panel should say that system equalizers add up. Automatic detection through the registry is possible but fragile: later.

## 7. Which bands and limits
- Model limits: 32 bands in total for both layers, 10 Hz to 20 kHz, +/-24 dB, Q 0.1-20. This covers all OPRA data.
- Editor: +/-12 dB scale, growing automatically when a value exceeds it, as Pro-Q does [S][11].
- Starting dots, flat: low shelf 80 Hz, peaks 250 Hz, 1 kHz, 4 kHz, high shelf 10 kHz [I].
- Types in v1: peak, low shelf, high shelf. Low/high cut and notch: later (the OPRA data barely uses them).

## 8. UI and UX

Reference: FabFilter Pro-Q [S][11]: drag a dot for frequency and gain; wheel changes Q; Shift for fine steps; Alt locks an axis; double-click the background adds a band; double-click a dot to type values; right-click menu; Alt+click switches a band off; display range selectable and self-extending.

**Simple view (default):** on/off, preset chips, the curve with five dots that move **vertically only**, preamp value, compare button. This is Spotify's interaction with an honest curve.
**Expert switch:** horizontal drag, wheel for Q, add and delete bands, type, numeric fields, import/export. Same data, so switching views never changes the sound.

- **Place:** a button in the player bar or full-screen player opens a panel; a row in Settings, Playback. The button shows when the EQ is on. Not in the main interface otherwise (constitution II).
- **Drawing:** SVG for the curve and dots (few elements, focusable), canvas for the spectrum. The curve is computed in TypeScript for zero-latency dragging; a golden file produced by Rust guards that both formulas agree.
- **Live edits:** a light command without saving while dragging, save on release. Keep EQ data under its own `settings` key, not in `prefs`, because `prefs_set` rewrites the whole object and re-applies everything.
- **Undo:** Ctrl+Z inside the panel and "reset"; a drag is one step.
- **Presets:** about 8 built-in (Flat, Bass+, Bass-, Treble+, Treble-, Vocal, Warm, Quiet listening) with gentle shapes, plus own ones: save, rename, delete. Editing a built-in creates "Custom". Contents need the owner's ears.
- **Per-track, album or genre presets:** leave out. Apple has manual per-song presets [S][8]; a Roon thread asks for per-album settings, mostly to fix particular masters, while others there doubt the audience [S][27]. Genre tags from YouTube Music are not reliable enough [I]. In a crossfade two curves would be needed at once, which breaks the single-chain design.

**Keyboard and accessibility:**
- WAI-ARIA has slider and multi-thumb slider patterns; I found no pattern for a two-dimensional handle [S*][28].
- Proposal [I]: each dot is a focusable `role="slider"` for gain with `aria-valuetext` such as "Bass, 80 hertz, plus 3 decibels". Up/Down 0.5 dB, Shift 0.1 dB, Page keys 3 dB, Home/0 = 0 dB. Expert: Left/Right frequency by 1/12 octave, `[` and `]` for Q, Delete removes. Numeric fields give the same access.
- Panel keys must win over global ones while it has focus (`ui/src/lib/stores/hotkeys.ts`; the discovery game already does this).
- Respect reduced motion: the spectrum can be switched off.

### Spectrum within the 10 Hz rule
- Reference values: Web Audio's analyser defaults to FFT 2048, smoothing 0.8, range -100 to -30 dB, Blackman window [S][29].
- **Proposal:** the callback copies the pre-EQ signal (mono) into a small queue that may drop data; a worker thread exists only while the panel is open and music plays. It computes a 4096-point FFT (11.7 Hz per bin at 48 kHz) about 30 times per second, reduces it to about 96 log-spaced bands as bytes, and sends **one message with three frames 10 times per second**. The UI plays them back about 100 ms late and interpolates to 60 fps.
- That is about 3 KB/s [I]. The FFT cost was not measured; I expect it to be negligible.
- The "after EQ" picture is the pre-EQ spectrum plus the curve: no second FFT.
- Our `Fft` is `pub(crate)` and good enough.
- **Rejected:** the WebView's analyser (it has no access to the audio), 30-60 events per second (breaks constitution I), a permanent spectrum (battery and CPU).

## 9. Crates or own code

Checked on crates.io 2026-12-22 [S].

| Crate | State | Verdict |
|---|---|---|
| `biquad` 0.6.0, MIT/Apache | Updated 2026-03 | Healthy, but saves about 60 lines we partly have in `smart.rs` |
| `fundsp` 0.23, MIT/Apache | Updated 2026-01 | A whole synthesis framework: too big |
| `idsp` 0.23, MIT/Apache | Updated 2026-10 | Embedded focus: no need |
| `realfft` 3.5.1, MIT | Updated 2026-10; in `Cargo.lock` through other crates | Only if our FFT proves too slow |
| `autoeq` 0.4.46, GPL-3 | Updated 2026-06, few users | A fitting tool, not needed |
| `triple_buffer` 9.0, MPL-2.0 / `arc-swap` 1.9 | Active | `rtrb` already covers the hand-over |
| `assert_no_alloc` 1.1.2, BSD-1 | Last release 2021 | A counting test allocator is about 25 lines: write it |
| `no_denormals` 0.3, MIT | Updated 2025-09 | Undefined behaviour in Rust: do not use |

**Choice: no new dependency.** Move the biquad out of `smart.rs` only if its smart-transition output stays identical; otherwise leave it alone and write the f64 one separately.

## 10. Proposed structure [I]

```
crates/audio/src/eq.rs       Band, EqCurve, limits, RBJ coefficients, response(), auto_preamp(), Chain, crossfade
crates/audio/src/eq_text.rs  Equalizer APO import/export
crates/audio/src/spectrum.rs worker, bands, frames
output.rs                    Renderer owns the EQ stage and the spectrum tap
engine.rs                    Command::Eq, per-device map, re-apply in ensure_output
crates/player                set_eq pass-through
crates/session               commands: get, preview (no save), save, presets, import/export, spectrum subscribe
ui/                          EqPanel, EqCurve, eq maths with a golden test
```

`crates/audio` already has `serde` and `ts-rs`, so the types can live there and reach Android and Droplet Island unchanged. Nothing Windows-specific belongs in the core. On the phone the same `Renderer` runs in the callback; only commands and a touch UI remain. Whether Android reports usable device names through cpal was not checked.

## 11. Tests without sound

| What | How |
|---|---|
| Frequency response | Impulse through the chain, compare with the formula: within 0.01 dB at 20 Hz-20 kHz for 44.1, 48, 96, 192 kHz |
| Known values | Coefficients against fixtures from an independent implementation (AutoEq's Python or SciPy) |
| UI curve = Rust curve | Golden JSON written by a Rust test, read by vitest |
| Flat or off is bit-exact | Compare samples with the current `Renderer` output |
| No clicks | Low sine, change of gain/frequency/preset/bypass at many phases, energy above 6 kHz below about -90 dBFS |
| Level during a change | Peak never above the larger steady level by more than about 0.5 dB for ordinary settings |
| Drag storm | Hundreds of updates per second: last one wins, output finite, queue never blocks |
| Seek | State is zero after a flush: silence in gives silence out |
| Gapless | Split stream through the chain equals the unsplit one |
| No allocation in the callback | Counting global allocator in the crate's tests around `render`, including during a crossfade |
| Stability | Random settings within limits, all rates, 10 s of noise, then silence decays; NaN and infinity rejected at the border |
| Auto preamp | Sine sweep through random curves never exceeds the input level by more than 0.1 dB |
| Device change | `Output::fake` at another rate and name: right profile from the first frame |
| Text import | AutoEq samples, OFF filters, decimal comma, junk, huge input; export then import gives the same curve |
| Speed | 32 bands with a crossfade in progress stays below a generous limit, run in release only |

`Renderer` and `Output::fake` already allow all of this headless (`output.rs:390-408`, tests from `489`).
Live check by the owner at the end: dragging, preset switching during bass-heavy music, compare, device switch.

## 12. Neighbouring sound features

| Feature | Verdict |
|---|---|
| Bass / treble tone | Covered by the outer dots of the simple view |
| Channel balance | Small and natural, but a separate need: later. Wavelet and Peace have it [S*] |
| Mono output | Accessibility value, trivial: later, together with balance |
| Crossfeed | Matter of taste, separate DSP: later or never |
| Loudness compensation at low volume | Needs to know the real listening level, which we do not: leave out; the "Quiet listening" preset is the honest version |
| Compressor / night mode | Different feature: leave out |
| Surround, "enhancers" | Leave out |

## 13. Scope

**v1 (PC), in this order; each step is usable alone:**
1. EQ chain in the core: crossfaded changes, auto preamp, safety limiter, bypass, tests.
2. Panel with the curve, simple and expert view, presets, compare, keyboard, three languages.
3. Spectrum.
4. APO text import/export.
5. Headphone picker (OPRA), strength slider, per-device link.

**Later:** phone UI, more filter types, graphic view with solved gains, `GraphicEQ` import, separate left/right curves, balance and mono, matched high-frequency filters, true-peak limiter, sync of presets between devices.

If v1 must be smaller, cut step 5 first, but keep both layers in the stored data from the start so nothing has to be migrated.

## 14. Risks

| Risk | Answer |
|---|---|
| A bug in the callback silences or distorts everything | Flat = code skipped; non-finite output resets the chain and falls back to bypass; no-allocation test |
| "Quieter with EQ on" | Visible preamp, matched compare |
| Double EQ with Equalizer APO | Hint in the panel; the owner decides where the correction lives |
| Headphone profiles disappoint | Sources shown, strength slider, taste layer. In earlier APO work the owner rejected several curves for this headphone and preferred steps of about 1 dB (`k11-audio.md`) |
| Merge conflicts with the live-streams branch in `engine.rs` and `output.rs` | Start after 014 is merged. Live audio should pass through the same ring, so it should get the EQ for free (not traced) |
| Smart transitions duck the bass while the EQ boosts it | Linear and in series: works; check by ear |
| Spectrum costs battery or frames | Runs only while visible and playing; off switch |
| OPRA licence duties forgotten | Credit in the picker and in the third-party notices |

## 15. Decisions for the owner

1. **Headphone profiles in v1?** Recommended: yes, as the last step, bundled with the app. It adds roughly 1 MB to the installer.
2. **Classic 10 sliders as well?** Recommended: no, dots on a curve only.
3. **Where should the correction live on this PC?** In Mixtape (music only) or in Equalizer APO (all sound). Not both.
4. **Built-in presets:** which ones, and the final sound by ear.
5. **Spectrum:** on by default in the panel (recommended) or off.

Decided by engineering unless the owner objects: no per-track presets, no linear phase, no crossfeed in v1.

## 16. Not verified

- Wishnick's paper and the DAFx site (connection timed out), the AES papers and the Välimäki/Liski papers: abstracts or search text only.
- RTINGS' article on EQ accuracy: the body did not load.
- oratory1990's terms; terms for squig.link measurements; any Qobuz EQ.
- Peace, Poweramp, Wavelet and most complaint threads: search text only, apps not tried.
- My measurements use synthetic signals. No listening tests and no run inside the real engine.
- Behaviour of cpal device names on Android; https on the OPRA mirror; FFT cost.

## Sources

1. https://sourceforge.net/p/equalizerapo/wiki/Configuration%20reference/
2. https://github.com/jaakkopasanen/AutoEq/wiki/Choosing-an-Equalizer-App
3. https://www.foobar2000.org/components/view/foo_dsp_xgeq
4. https://help.roonlabs.com/portal/en/kb/articles/dsp-engine-headroom-management
5. https://help.roonlabs.com/portal/en/kb/articles/dsp-engine-parametric-equalizer
6. https://support.spotify.com/us/article/equalizer/
7. https://community.spotify.com/t5/Your-Library/Enabling-equalizer-decreases-the-volume/td-p/5474142
8. https://support.apple.com/guide/music-windows/museb684a3de/windows
9. https://eqmac.app/
10. https://www.rogueamoeba.com/soundsource/ ; https://weblog.rogueamoeba.com/2025/12/04/soundsource-6-is-here/ [S*]
11. https://www.fabfilter.com/help/pro-q/using/eqdisplay
12. https://acris.aalto.fi/ws/portalfiles/portal/40860405/V_lim_ki_Neurally_Controlle_Graphic_Equalizer.08809819_1.pdf ; https://dafx.de/paper-archive/details/Ycir51R86FWcfPNqrjV2kQ
13. https://www.w3.org/TR/audio-eq-cookbook/
14. https://www.vicanek.de/articles/BiquadFits.pdf
15. https://www.vicanek.de/articles/2poleShelvingFits.pdf
16. https://github.com/jaakkopasanen/AutoEq (README, LICENSE, `results/INDEX.md`, `autoeq/peq.py`, `constants.py`, `frequency_response.py`)
17. https://github.com/korken89/biquad-rs
18. https://cytomic.com/files/dsp/SvfLinearTrapOptimised2.pdf
19. https://dafx.de/paper-archive/details/yfd4LbdXr2Cywsqxfby8ug
20. https://lsp-plug.in/?page=manuals&section=para_equalizer_x16_stereo
21. https://doc.rust-lang.org/core/arch/x86_64/fn._mm_setcsr.html
22. https://learn.microsoft.com/en-us/archive/blogs/audiofool/audio-fidelity-clipping (first comment)
23. https://github.com/opra-project/OPRA
24. https://creativecommons.org/share-your-work/licensing-considerations/compatible-licenses/
25. https://github.com/opra-project/OPRA/blob/main/docs/CONSUMING.md
26. https://aes2.org/publications/elibrary-page/?id=17940
27. https://community.roonlabs.com/t/by-track-or-by-album-dsp-settings/51216?page=3
28. https://www.w3.org/WAI/ARIA/apg/patterns/slider/
29. https://www.w3.org/TR/webaudio/#AnalyserNode
