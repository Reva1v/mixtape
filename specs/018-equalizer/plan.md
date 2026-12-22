# Plan: Equalizer

Spec: [spec.md](spec.md). Owner's decisions: [decisions.md](decisions.md). Background and sources:
[research.md](research.md) (where this plan differs, the plan wins; see «Corrections to the research»).

## Shape of the change

A chain of at most 32 biquads runs in the device callback, on the one mixed stream, between the ring and the volume.
The engine thread turns settings into a fixed-size `Copy` struct of coefficients and hands it over through a small SPSC
queue; the callback crossfades from the old chain to the new one. The engine keeps the settings for all outputs and picks
the correction when it opens one. The spectrum is computed on the engine thread from a copy of the pre-EQ signal, only
while someone listens. The interface computes the same curve in TypeScript, so dragging needs no round trip.

Crates: `audio`, `player` (pass-through), `session`, new `headphones`; `ui/`. **No new third-party dependency, no
database migration** (settings are one JSON value).

## Engine facts this relies on (verified 2026-12-22, 014 merged in)

| Fact | Where |
| --- | --- |
| Callback loop: pop frame, `g = level * volume * ramp * fader`, `write_frame(l*g, r*g)` | `crates/audio/src/output.rs` `Renderer::render` |
| `Output::open` builds the `Renderer` and starts the stream; `State.open_output` (`Opener`) is swapped in tests | `output.rs`, `engine.rs` `State::new`, tests' `Device::install` |
| Reopened on error, default-device change (cpal reports it as an error) and stall; closed after 30 s suspended | `engine.rs` `check_output`, `idle_output` |
| A suspended stream makes no callbacks; `set_playing(true)` resumes it | `engine.rs` `set_playing` |
| `flush()` returns early when the ring is empty, so the callback sees no flush then | `engine.rs` `flush` |
| While playing the engine thread wakes at least every 100 ms (`MAX_WAIT`); a command wakes it at once | `engine.rs` `next_wait`, `run` |
| `Position` goes out once a second | `POSITION_EVERY` |
| Live sources are ordinary `Pipeline`s into the same ring | `lib.rs` `SourceOpener::Live`, `engine.rs` `open_pipeline` |
| Normalisation gain (and its limiter when boosting) is per source, before the ring | `pipeline.rs` `apply_gain` |
| `soft_limit`: transparent below 0.891, tanh above | `gain.rs` |
| Radix-2 `Fft` with a Hann window, reusable buffers | `fft.rs` |
| `prefs_set` rewrites and re-applies the whole object | `crates/session/src/commands/settings.rs` |
| The engine starts in `Session::engine()`, which applies the prefs; the island parks and restarts it | `crates/session/src/state.rs` |
| Letters used by hotkeys: K J S R L M F Q T Z C; **E is free** | `ui/src/lib/stores/hotkeys.ts` |
| Component tests render with `svelte/server` (no DOM), so gestures must live in plain modules to be tested | `ui/src/lib/ui/*.test.ts` |

## Decisions

- **D1 — in the callback, after the ring, before volume.** Before the ring a drag would lag up to 300 ms. Live, streamed,
  previewed and crossfaded audio is covered with no code of its own.
- **D2 — RBJ biquads, TDF2, f64 state, own code.** f32 state is too noisy for bass bands (research 4.3). RBJ is also what
  AutoEq's profiles were fitted with. `smart.rs` keeps its own f32 biquad untouched.
- **D3 — changes are a 20 ms linear crossfade between two complete chains**; the new one starts from zero state, no
  silent warm-up (measured: see «Corrections»). Off and compare are chains too, so there is one mechanism.
- **D4 — newest wins.** The callback empties the queue into one `waiting` slot every time; when a fade ends the next one
  starts from the newest settings. Paused (level 0) settings are taken at once without a fade.
- **D5 — the first frame of a new output is already right:** the chain is computed inside `Output::open`, from the
  device's name and rate, before the stream starts. It cannot be set afterwards like the sleep fader: the callback could
  pop audio first.
- **D6 — flat means skipped.** With a flat chain and no fade the callback executes today's expression. The soft limiter
  belongs to a non-flat path, so it fades in and out with it and never touches the bypassed sound.
- **D7 — automatic headroom** = −max(0, peak of the summed response), over 512 log points 20 Hz–20 kHz plus every band's
  centre. (Checked on 1 500 OPRA profiles: misses at most 0.02 dB.) A preamp inside an imported profile is ignored.
- **D8 — filters restart from zero when the ring is discarded and when it runs dry.** The second also covers a seek on an
  empty ring, where no flush reaches the callback. Known gap, accepted (review 2026-12-22): a seek that finds the ring empty
  exactly at the end of a callback and refills it before the next one keeps the old state, about 1 seek in hundreds of a dry
  ring; all it leaves is a short bass tail under the 10 ms fade-in.
- **D9 — spectrum on the engine thread, not a new thread.** It already owns the output and wakes about ten times a
  second; a separate worker would need the tap handed over on every device change. Cost: a few 4096-point FFTs per wake.
- **D10 — settings under their own key `eq`**, whole-document writes. Two commands: `eq_apply` (engine only, synchronous
  and ordered, used while dragging) and `eq_save` (disk only, on release). Neither can overtake the other's effect.
- **D11 — profiles are copied into the settings.** A newer snapshot or a removed profile never changes his sound.
- **D12 — correction is keyed by a normalised friendly name** (`device_key`), not the endpoint id, which changes when a
  USB DAC is re-plugged (`~/.claude/notes/k11-audio.md`).
- **D13 — the OPRA snapshot is a text file inside a new light crate** `crates/headphones` via `include_str!`. Why a crate:
  both apps (Mixtape and the island) get it without resource paths, the phone does not carry 3 MB until it wants it, and
  it is tested without building audio. Why uncompressed: the installer compresses it (about 0.6 MB), no decompressor
  dependency, and pages are only read into memory when searched.
- **D14 — a floating, non-modal panel**, not a drawer (360 px is too narrow for the curve) and not `Modal` (it blurs the
  app and stops animations through `visible.modals`).

## Interfaces (fixed up front: Rust and UI are built at once against these)

### `crates/audio`

`eq.rs` (pure; types derive `Serialize, Deserialize, TS`, camelCase, `#[ts(export)]` where the UI sees them):

```rust
pub const MAX_CURVE_BANDS: usize = 12;
pub const MAX_CORRECTION_BANDS: usize = 20;
pub(crate) const MAX_BANDS: usize = 32;
pub const EQ_FADE_MS: u32 = 20;
/// Bands at or above this share of the rate are left out.
pub const TOP_OF_RATE: f32 = 0.45;

pub enum BandKind { Peak, LowShelf, HighShelf }                    // "peak" | "lowShelf" | "highShelf"
pub struct EqBand { pub kind: BandKind, pub hz: f32, pub gain_db: f32, pub q: f32, pub on: bool }
impl EqBand { /// Non-finite → None; hz 5…22 000, gain ±24, q 0.1…20.
              pub fn sane(self) -> Option<Self>; }

/// What the engine needs, for every output at once.
#[derive(Clone, Default)] pub struct EqConfig { pub on: bool, pub curve: Vec<EqBand>, pub corrections: Vec<Correction> }
#[derive(Clone)] pub struct Correction { pub device: String /* key */, pub strength: f32 /* 0…1, scales gain_db */,
                                         pub bands: Vec<EqBand> }
pub fn device_key(name: &str) -> String;       // trims; drops Windows' "N- " after "(" or at the start
pub fn response_db(bands: &[EqBand], rate: u32, hz: f64) -> f64;
pub fn headroom_db(bands: &[EqBand], rate: u32) -> f64;            // ≤ 0
pub(crate) fn loudness_db(bands: &[EqBand], rate: u32) -> f64;     // pink × K-weighting, for compare

#[derive(Clone, Copy, PartialEq)] pub(crate) struct ChainSpec { n: u8, c: [[f64; 5]; MAX_BANDS], gain: f64 }
impl ChainSpec { pub const FLAT: Self; pub fn new(bands: &[EqBand], gain_db: f64, rate: u32) -> Self; fn is_flat(&self) -> bool; }
/// Settings plus «compare» → the chain for one output. Off → FLAT. Compare → no bands, gain = headroom + loudness (≤ 0).
#[derive(Default)] pub(crate) struct EqState { pub config: EqConfig, pub compare: bool }
impl EqState { pub fn spec(&self, device: &str, rate: u32) -> ChainSpec; }
```

`eq_stage.rs` (what the callback owns; everything preallocated):

```rust
pub(crate) struct EqStage { chains: [Chain; 2], cur: usize, fade_left: u32, fade_len: u32,
                            waiting: Option<ChainSpec>, rx: Consumer<ChainSpec> }
impl EqStage {
    pub fn new(rx: Consumer<ChainSpec>, first: ChainSpec, rate: u32) -> Self;
    pub fn poll(&mut self, silent: bool);                              // start of every callback
    pub fn frame(&mut self, l: f32, r: f32, g: f32) -> (f32, f32);     // filters × gain × g, limiter; flat → (l*g, r*g)
    pub fn reset(&mut self);                                           // zero state, finish a fade on the newest settings
    pub fn settle(&mut self);                                          // end of callback: |z| < 1e-30 → 0
}
```

`eq_presets.rs`: `pub struct BuiltinPreset { pub id: &'static str, pub bands: [EqBand; 5] }`, `pub const PRESETS`.

`spectrum.rs` (pure analyser; no thread, no I/O):

```rust
pub const SPECTRUM_BANDS: usize = 96; pub const SPECTRUM_FPS: u32 = 30; pub const SPECTRUM_EVERY: Duration = 100 ms;
/// Up to 4 frames, oldest first; each 96 log-spaced bands 20 Hz–20 kHz, 0 = −84 dB or less, 255 = −12 dB or more, after a +3 dB/octave
/// tilt around 1 kHz.
pub struct SpectrumFrames { pub frames: Vec<Vec<u8>> }
pub type SpectrumSink = Box<dyn Fn(SpectrumFrames) + Send>;
pub(crate) struct SpectrumAnalyser; // new(rate), push(&[f32]), take(now: Instant) -> Option<SpectrumFrames>
```

FFT length 4096 up to 50 kHz, 8192 up to 100 kHz, 16384 above: the same bass detail at every rate.

`eq_text.rs` (P3): `parse(text) -> Parsed { bands, skipped: Vec<u32> /* line numbers */ }`,
`format(bands, headroom_db) -> String`. Accepts `Filter [n]: ON|OFF PK|PEQ|Modal|LS|LSC|HS|HSC Fc x Hz Gain y dB Q z`, decimal
commas, any case; at most 64 KiB; `OFF` → `on: false`; `Preamp` and blank/comment lines are not reported as skipped.

`output.rs`: `Output::open(volume, paused, &EqState)`; `Output` gains `device: String` (`Device::description().name()`,
`""` when unreadable), `eq: Producer<ChainSpec>` (capacity 8), `tap: Consumer<f32>` (0.25 s mono). `Shared` gains `tap:
AtomicBool`. `Output::fake` gains `device: &str, eq: &EqState`.

`engine.rs`: `Engine::set_eq(EqConfig)`, `set_eq_compare(bool)`, `set_spectrum(Option<SpectrumSink>)`;
`EngineEvent::Output { device: String, rate: u32 }` whenever an output opens.
`pub fn default_output() -> Option<(String, u32)>`: name and rate without opening a stream (`None` under
`test`/`no-device`).

### `crates/player`

`Player::{set_eq, set_eq_compare, set_spectrum}` pass-throughs; `PlayerEvent::Output { device, rate }`, forwarded also
during a discovery preview. The phone matches `PlayerEvent` exhaustively in one place (`mixtape-android` `events.rs`): one arm there at
its next tag bump.

### `crates/headphones` (`mixtape-headphones`; depends on `serde`, `serde_json` only)

```rust
pub struct Model { pub id: String, pub vendor: String, pub name: String, pub form: String, pub profiles: u32 }
pub struct Profile { pub id: String, pub author: String, pub details: String, pub link: Option<String>, pub bands: Vec<RawBand> }
pub struct RawBand { pub kind: u8 /* 0 peak, 1 low shelf, 2 high shelf */, pub hz: f32, pub gain_db: f32, pub q: f32 }
pub fn search(query: &str, limit: usize) -> Vec<Model>;
pub fn profiles(model_id: &str) -> Option<Vec<Profile>>;
pub fn snapshot() -> Snapshot { date, models, profiles };
```

### `crates/session`, commands (plugin `mixtape`; each also in `build.rs` `COMMANDS` and `src-tauri/capabilities/default.json`)

```rust
pub struct EqSettings { pub version: u32 /* 1 */, pub on: bool, pub preset: Option<String> /* None = custom */,
    pub curve: Vec<EqBand>, pub own_presets: Vec<EqPreset>, pub outputs: Vec<OutputCorrection>,
    pub expert: bool, pub spectrum: Option<bool> /* None = default: on, except with reduced motion */ }
pub struct EqPreset { pub id: String /* "own:<n>" */, pub name: String, pub bands: Vec<EqBand> }
pub struct OutputCorrection { pub device: String /* key */, pub on: bool, pub strength: f32, pub profile: ProfileRef, pub bands: Vec<EqBand> }
pub struct ProfileRef { pub model_id: Option<String>, pub model: String, pub author: String, pub details: String }
pub struct EqOutput { pub key: String, pub name: String, pub rate: u32 }
pub struct EqView { pub settings: EqSettings, pub builtin: Vec<EqPreset>, pub output: Option<EqOutput> }
```

| Command | Kind | Does |
| --- | --- | --- |
| `eq_get() -> EqView` | async | reads the settings; output = the open one, else `default_output()` |
| `eq_apply(settings)` | sync | sanitises, `Player::set_eq` if the engine runs; no disk |
| `eq_save(settings) -> EqSettings` | async | sanitises, stores, returns what was stored; does not touch the engine |
| `eq_compare(on)` | sync | |
| `eq_spectrum(channel: Channel<SpectrumFrames>)` / `eq_spectrum_stop()` | sync | a new channel replaces the old |
| `headphones_search(query) -> Vec<HeadphoneModel>` (≤ 50) | async | |
| `headphones_profiles(model_id) -> Vec<HeadphoneProfile>` | async | the crate's `Profile` with its bands as `EqBand` |
| `eq_text_parse(text)`, `eq_text_format(bands)` | async | P3 |
| `eq_credit_open(what: "opra" \| "license")` | sync | opens one of two fixed URLs in the browser (the app has no link opener; no free-form URL) |

Event `eq:output` (`EqOutput`) on `PlayerEvent::Output`. `Session::engine()` and `handoff_in()` apply the stored
settings (the island and the app each read what the other saved). Sanitising: `EqBand::sane`, band limits, strength 0…1,
names 1–40 characters, 50 own presets, 32 outputs (the oldest entry goes), duplicate keys (last wins), unknown preset id →
`None`. A value that does not parse → defaults and a `warn!`; it is overwritten only by the next save.

### `ui/`

```ts
// lib/eq/curve.ts       bandGain(b, rate, hz), response(bands, rate, hz), headroom(bands, rate), audible(b, rate), x/y scales, path()
// lib/eq/edit.ts        pure: moveBand, nudge (keys), addBand, removeBand, setField, applyPreset, History (50), valueText(b, t)
// lib/eq/spectrum.ts    pure: FramePlayer.push(frames, now) / at(now) → Float32Array(96); attack at once, release 250 ms
// lib/ipc/eq.ts         typed calls of the table above
// lib/stores/eq.svelte.ts
class EqStore { view; output; open: boolean; selected: number | null; comparing: boolean;
  load(); edit(fn, {commit}); undo(); redo(); setOn(v); pickPreset(id); savePreset(name); …; compare(v) }
```

`edit(fn, { commit: false })` = dragging: `eq_apply` at most every 33 ms, the last change always sent.
`commit: true` = one history step, `eq_apply`, then `eq_save`; saves run one after another, only the newest waiting one
is kept. A failed save: error toast, the sound stays.

Components in `ui/src/lib/ui/eq/`: `EqPanel`, `EqCurve` (SVG, dots), `EqSpectrum` (canvas), `EqPresets`, `EqBandFields`,
`HeadphonePicker`, `EqImport`. `EqPanel` is mounted once in `App.svelte`, only while `eq.open && !layout.mini`.

## Audio-thread rules

1. No lock, allocation, free, log, or system call; nothing with a destructor crosses the queue (`ChainSpec` is `Copy`,
   1.3 KB).
2. Order inside `render`: `poll_fader` → `stage.poll(self.level == 0.0)` → frames → `stage.settle()`.
3. Per frame: pop → (tap on: push `0.5 * (l + r)`, dropped when full) → ramps as today → `stage.frame(l, r, g)` →
   `write_frame`.
4. `stage.reset()` in `discard()` and at the first starved frame of a callback.
5. A path is `soft_limit(filters(x) * gain * g)`; a flat path is `x * g`. During a fade the output is
   `(1 − t) * old + t * new`, and the last frame of the fade is exactly the new path.
6. Non-finite filter output: reset the stage, emit `x * g` for that frame.
7. Engine side: `Command::Eq`/`EqCompare` only mark `eq_dirty`; `sync_eq()` runs once per turn after all waiting commands and
   pushes one spec. Queue full or stream suspended → stay dirty. `set_playing(true)` calls `sync_eq` **before**
   `resume()`. Dirty while playing caps `next_wait` at 20 ms. `ensure_output` opens with the current state and clears it.
8. Do not set the CPU's flush-to-zero flag (undefined behaviour in Rust).

## Spectrum

Subscribed → `Shared.tap = true`, analyser created for the rate; each turn drains the tap, produces a frame per
`rate / 30` samples and sends at most one message per 100 ms (`next_wait` is capped by the next send time). Unsubscribed,
paused or no output → tap off, analyser dropped: the closed panel costs one relaxed atomic load per callback and an idle
48 KB ring. The signal is pre-EQ and pre-volume, so the picture does not shrink at low volume; «after» = spectrum + curve,
added in the UI. The UI plays frames back about 100 ms late, draws in one `requestAnimationFrame` loop only while the
page is visible and frames arrive, and lets the picture fall when music pauses. It subscribes when `eq.open && player.playing &&
visible.page && spectrumOn` and unsubscribes in the effect's cleanup.

## Built-in presets (starting point for the owner's ear)

Same five bands: low shelf 80 Hz (Q 0.71), peaks 250 Hz, 1 kHz, 4 kHz (Q 1.0), high shelf 10 kHz (Q 0.71). Computed at
48 kHz:

| id | EN / UK / RU | 80 | 250 | 1k | 4k | 10k | Headroom | Loudness |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `flat` | Flat / Рівно / Ровно | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| `bassUp` | More bass / Більше басу / Больше баса | +4.5 | 0 | 0 | 0 | 0 | −4.5 | +0.3 |
| `bassDown` | Less bass / Менше басу / Меньше баса | −4 | 0 | 0 | 0 | 0 | 0 | −0.2 |
| `trebleUp` | More treble / Більше верхів / Больше верхов | 0 | 0 | 0 | +0.5 | +4 | −4.0 | +1.1 |
| `trebleDown` | Less treble / Менше верхів / Меньше верхов | 0 | 0 | 0 | −0.5 | −4 | 0 | −0.8 |
| `vocal` | Vocals / Вокал / Вокал | −2 | −1 | +2 | +2.5 | 0 | −2.6 | +0.9 |
| `warm` | Warm / Тепло / Тепло | +2.5 | +1 | 0 | −1 | −2.5 | −2.5 | −0.4 |
| `quiet` | Quiet listening / Тихе прослуховування / Тихое прослушивание | +5 | +1 | 0 | +0.5 | +3 | −5.0 | +1.2 |

Picking a preset copies its bands into the curve. The stored bands are what sounds.

## Interface

- **Place:** `fixed`, right and bottom aligned above the player bar (`bottom: calc(var(--player-h) + 2 * var(--gap))`),
  640 px wide or the window minus gaps, at most the free height (then it scrolls), `z-45` (over the full-screen player's 40,
  under modals and menus at 50), opaque `bg-raised`, `shadow-pop`. In the full-screen player it sits at the bottom right the same
  way. `role="dialog"` without `aria-modal`, labelled by its title; focus moves to the first dot on open and back to the
  opener on close. Clicks outside do not close it (he changes tracks while tuning).
- **Buttons:** player bar capsule after the sleep timer (`slider-vertical-linear`, bright while the equalizer is on; hidden in
  the island's narrowest bar like its neighbours), the full-screen row, a row in Settings → Playback with a switch and «Open».
- **Layout, top to bottom:** title, switch, expert switch, close · preset chips · curve (scale ±12 dB, grows to ±24) ·
  expert: band fields · headroom line, reset, compare · headphones row (output, model, strength).
- **Look:** monochrome: his curve white, correction a dim dashed line, spectrum a soft fill of `--glow`. Dots are 14 px
  with a 32 px hit area; label under the pointer while dragging.
- **Pointer:** drag (Shift = ×0.1); expert: sideways = frequency, wheel over a dot = Q, double-click on empty space adds a
  peak, Alt+click switches a dot off, right click = menu (type, reset, delete).
- **Keys in the panel** (they stop there, everything else reaches the player as usual):

| Key | On a dot |
| --- | --- |
| ↑ / ↓ · Shift · Page Up/Down | ±0.5 dB · ±0.1 dB · ±3 dB |
| 0 · Home / End | 0 dB · −12 / +12 dB |
| ← / → (expert; simple view: previous/next dot) · Shift | ∓1/12 octave · ∓1/48 |
| `[` / `]` · Delete (expert) | Q ∓10 % · delete the dot |
| Ctrl+Z / Ctrl+Shift+Z, Ctrl+Y | undo / redo (anywhere in the panel) |

  Dots are `role="slider"`, `aria-orientation="vertical"`, `aria-valuemin/max` the scale, `aria-valuenow` the gain,
  `aria-valuetext` from `eq.dot(...)`. Compare is a button: hold with pointer, Space or Enter; released on `keyup`, `pointerup`,
  `pointercancel`, `blur`, window blur, panel close. A click without a hold (screen readers) toggles it, `aria-pressed`.
- **Hotkeys:** `KeyE` in `handleHotkey` toggles the panel (not in the mini window: add to `fullLayoutOnly`) and is listed in
  the shortcuts dialog. Esc through `escapeLayer`.
- **States:** no output known → headphone row says so; picker: empty query → hint, nothing found → text + «Paste a
  profile» (P3); loading rows; a band above the output's range → hollow dot with a tooltip.

### Texts (`ui/src/lib/i18n/{en,uk,ru}/eq.ts`; dynamic ones are functions)

| Key | EN | UK | RU |
| --- | --- | --- | --- |
| title | Equalizer | Еквалайзер | Эквалайзер |
| hint (Settings) | Your own curve, presets and headphone correction | Власна крива, пресети й корекція навушників | Своя кривая, пресеты и коррекция наушников |
| open | Open | Відкрити | Открыть |
| on | Turn the equalizer on | Увімкнути еквалайзер | Включить эквалайзер |
| expert | Expert view | Для досвідчених | Для опытных |
| presets · custom | Presets · Custom | Пресети · Свій | Пресеты · Свой |
| save · name | Save preset · Preset name | Зберегти пресет · Назва пресету | Сохранить пресет · Название пресета |
| rename · delete | Rename · Delete | Перейменувати · Видалити | Переименовать · Удалить |
| reset | Reset | Скинути | Сбросить |
| undo · redo | Undo · Redo | Скасувати · Повторити | Отменить · Повторить |
| headroom(db) | Headroom {db} dB | Запас {db} дБ | Запас {db} дБ |
| headroomHint | The whole sound is lowered by this much so boosted parts don't distort | Увесь звук тихіший на стільки, щоб підсилене не спотворювалося | Весь звук тише на столько, чтобы усиленное не искажалось |
| compare | Compare | Порівняти | Сравнить |
| compareHint | Hold to hear it without the equalizer, equally loud | Тримайте, щоб почути без еквалайзера з тією ж гучністю | Удерживайте, чтобы услышать без эквалайзера с той же громкостью |
| spectrum | Show the spectrum | Показувати спектр | Показывать спектр |
| dot(name, hz, db) | {name}, {hz} hertz, plus/minus {db} decibels | {name}, {hz} герц, плюс/мінус {db} децибел | {name}, {hz} герц, плюс/минус {db} децибел |
| names (5) | Bass, Low mids, Mids, Presence, Treble | Баси, Нижня середина, Середина, Присутність, Верхи | Басы, Нижняя середина, Середина, Присутствие, Верхи |
| band(n) | Band {n} | Смуга {n} | Полоса {n} |
| kinds | Peak, Low shelf, High shelf | Пік, Нижня полиця, Верхня полиця | Пик, Нижняя полка, Верхняя полка |
| fields | Frequency, Hz · Gain, dB · Width (Q) · On | Частота, Гц · Рівень, дБ · Ширина (Q) · Увімкнено | Частота, Гц · Уровень, дБ · Ширина (Q) · Включено |
| add · full | Add a band · No more than 12 bands | Додати смугу · Не більше 12 смуг | Добавить полосу · Не больше 12 полос |
| inaudible | Not audible on this output | Не чутно на цьому пристрої | Не слышно на этом устройстве |
| headphones | Headphones | Навушники | Наушники |
| forOutput(name) | Correction for {name} | Корекція для {name} | Коррекция для {name} |
| noOutput | Start playing something to see the output device | Увімкніть музику, щоб побачити пристрій виведення | Включите музыку, чтобы увидеть устройство вывода |
| choose · remove | Choose headphones · Remove | Вибрати навушники · Прибрати | Выбрать наушники · Убрать |
| strength | Strength | Сила | Сила |
| search | Model, for example HD 600 | Модель, наприклад HD 600 | Модель, например HD 600 |
| nothing | No such headphones in the database | Таких навушників у базі немає | Таких наушников в базе нет |
| profiles(n) | {n} profiles (plural) | {n} профіль/профілі/профілів | {n} профиль/профиля/профилей |
| by(author) | by {author} | автор: {author} | автор: {author} |
| variesHint | Measurements of one model differ: try several and lower the strength if it is too much | Вимірювання однієї моделі різняться: спробуйте кілька й зменште силу, якщо звук змінився надто помітно | Измерения одной модели отличаются: попробуйте несколько и уменьшите силу, если звук изменился слишком заметно |
| opra | Profiles from OPRA, an open database of headphone corrections (CC BY-SA 4.0) | Профілі з OPRA, відкритої бази корекцій навушників (CC BY-SA 4.0) | Профили из OPRA, открытой базы коррекций наушников (CC BY-SA 4.0) |
| opraLink · licence | About OPRA · Licence | Про OPRA · Ліцензія | Об OPRA · Лицензия |
| paste | Paste a profile | Вставити профіль | Вставить профиль |
| pasteHint | Text in the AutoEq / squig.link format | Текст у форматі AutoEq / squig.link | Текст в формате AutoEq / squig.link |
| asCorrection · asCurve | As headphone correction · As my curve | Як корекцію навушників · Як свою криву | Как коррекцию наушников · Как свою кривую |
| skipped(lines) | Not understood, lines: {lines} | Не зрозуміло, рядки: {lines} | Не распознано, строки: {lines} |
| badText | No filters found in this text | У цьому тексті немає фільтрів | В этом тексте нет фильтров |
| copy · copied | Copy as text · Copied | Копіювати як текст · Скопійовано | Скопировать как текст · Скопировано |
| saveFailed | Couldn't save the equalizer | Не вдалося зберегти еквалайзер | Не удалось сохранить эквалайзер |

## Headphone database

- `scripts/update-opra.ps1`, run by hand: downloads `https://opra.roonlabs.net/database_v1.jsonl` (OPRA asks personal and
  open-source apps to use this mirror; https answered 200 on 2026-12-22) to a temp folder, runs `cargo run -p
  mixtape-headphones --example build_opra -- <in> <out>`, prints the before/after counts and refuses a drop over 5 %.
- `crates/headphones/data/opra.tsv`, committed, sorted by id, one model per line: `id ⇥ vendor ⇥ name ⇥ form ⇥
  [[slug, author, details, link|null, [[kind, hz, gain, q], …]], …]`. First line: `# date, sha256 of the source, models, profiles`.
- Dropped: profiles with a low-pass band (5 of 12 594), zero-gain bands, profiles identical to another of the same model
  (145), pictures, the profile's own preamp. Result today: 6 229 models, 12 444 profiles, 3.4 MB.
- `search`: lower-case, split into words at anything not alphanumeric; every word must occur in «vendor name»; order: name
  starts with the query, a word starts with it, the rest; then shorter names. The model's own vendor prefix is not shown twice.
- `profiles` order: author oratory1990, then measured by oratory1990, crinacle, Rtings, then alphabetical. Equal labels
  (39 models have them) get « (2)», « (3)».
- **Licence.** Data CC BY-SA 4.0. Picker footer: OPRA logo (`ui/src/assets/opra.png`, from the project's `images/`), the
  `opra` sentence, two links; the author on every profile row is larger than the OPRA line, with his link when there is one. The linked
  profile shows its author in the panel too. `THIRD-PARTY-NOTICES.md` gets a section «Bundled data»: OPRA, © its
  contributors, AutoEq (Jaakko Pasanen), oratory1990, Rtings, source link, licence link, the list of changes above, and that
  `opra.tsv` stays under CC BY-SA 4.0. `crates/headphones/data/README.md` says the same beside the file.

## Droplet Island

It builds `crates/session` and this `ui/` by path, so it gets the feature with its next release, on the same settings.
No island code is needed, but: (1) `scripts/mixtape-sync.ps1` adds the new command permissions itself; (2) it stops for
a review because `crates/session/src/lib.rs` changed: run it with `-Accept` (nothing to mirror at start-up);
(3) its `THIRD-PARTY-NOTICES.md` needs the OPRA entry, because it ships the data too; (4) its exe grows by 3.4 MB. The panel
must fit the island's frame (narrow variant checked in the mock with `compact`).

## Constitution

- **I:** processing in Rust; ≤ 10 messages/s; nothing runs when the panel is closed; budgets SC-003…SC-007 have tests.
- **II:** one button, details behind «Expert view»; full keyboard; empty, loading and error states listed above.
  The extra icon in the player bar is a deliberate use of the «explicit button» rule.
- **III:** offline, bundled data. **IV:** YouTube untouched.
- **V:** no third-party dependency; one new workspace crate, reasons in D13.
- **VI:** nothing from Liner; FabFilter, Spotify and eqMac are only references for behaviour.

## Corrections to the research

- **Silent warm-up of the new chain does not help** (research 4.4 suggested it, untested). Simulated: 30 Hz, +12 dB, Q 4
  overshoots 1.7 dB with 0, 10, 30 or 60 ms of warm-up; ordinary settings show none in any case. Dropped: it would only
  delay the change.
- **Overs are less rare than it says.** On clipped pink noise at full scale 24 of 150 OPRA profiles exceeded 0 dBFS after
  automatic headroom, by up to 2.1 dB (research: five curves, none). Hence the soft limiter is required, not optional.
- **«10 Hz covers all OPRA data»**: one profile has a band at 8.5 Hz; the lower limit is 5 Hz.
- **The spectrum needs no worker thread** (D9).
- **A flush does not reach the callback when the ring is empty**, so «zero state on flush» alone is not enough (D8).
- **The friendly name is not always stable**: Windows may add «2- » (D12; from general Windows knowledge, not seen on the K11).

## Risks

- R1: `engine.rs`/`output.rs` conflicts with 014 → start only after it is merged.
- R2: cpal 0.18.2 `Device::description` has an `expect` on opening the property store; with `panic = "abort"` it would end the
  app. It is called only after the device answered `default_output_config`; if it ever happens, read the name through
  `mixtape-win` instead.
- R3: the UI and Rust formulas drift → one golden file, made by an independent script, read by both test suites.
- R4: «It got quieter» → headroom line and compare; presets stay gentle.
- R5: the owner disliked several corrections for this headphone and prefers steps of about 1 dB
  (`k11-audio.md`) → strength slider, all variants, correction never applied by itself.
- R6: a wrong correction when two different headphones share one DAC → the model's name is always visible in the panel.

## Tests (headless; `Renderer`, `Output::fake`, pure modules)

- **Golden** `crates/audio/tests/fixtures/eq_golden.json`, written once by `specs/018-equalizer/golden.py` (own RBJ in
  Python, not a port of the Rust): 12 band sets × 16/44.1/48/96/192 kHz × 64 frequencies, and headroom. Rust within 1e-4 dB (settings
  are f32), TypeScript within 1e-3 dB.
- **Chain:** impulse response → spectrum vs `response_db` ≤ 0.01 dB; random settings within limits at all rates, 10 s of
  noise → finite, decays to 0 after silence; `sane` on NaN, ∞, out of range; bands ≥ 0.45 of the rate left out;
  headroom ≤ 0; strength 0 = none, 0.5 = half the gains; compare gain ≤ 0; `device_key` table.
- **Stage/renderer:** flat and off bit-exact with the pre-feature loop (kept as a test-only reference function), also right after a fade
  to flat, at volume 1 with full-scale samples; click test (SC-002) for gain, frequency, preset, off, compare, band
  count; level during a change ≤ +0.5 dB over the louder side for ordinary settings; 500 updates in one second → the
  last one wins; change while paused applies to the first resumed frame; flush, starvation → zero state; split buffers =
  one buffer (gapless); NaN in the ring recovers; mono and 6-channel layouts; limiter only while non-flat.
- **No allocation:** `#[cfg(test)]` counting global allocator with a thread-local counter around `render`, during a fade, a
  flush, a starve and with the tap on.
- **Engine:** right correction in the first rendered frame after a reopen at another name and rate; settings sent while
  suspended/closed; full queue retried; event `Output`; crossfade, smart transition, live source (existing fixtures) with EQ on; no sink → tap
  off.
- **Spectrum:** a sine lands in its band at each rate; silence = 0; ≤ 10 messages/s and ≈ 30 frames/s over simulated time;
  no more than 4 frames; tap overflow drops; rate change.
- **Speed** (`#[ignore]`, release, run once after merge): 32 bands ≤ 1 % of a core, ≤ 2 % in a permanent fade; one spectrum
  frame ≤ 0.3 ms (30 a second = 0.9 %; not measured yet, research expected it to be negligible).
- **Headphones:** the committed file parses completely, every band passes `sane`, counts match its header, every profile
  has an author; search table («zero red», «HD600», «hd 600», empty, one letter, 1 000 characters, Cyrillic) and < 50 ms
  (release); build example on a 20-line fixture, incl. dropped cases, deterministic.
- **Text (P3):** AutoEq sample, `OFF`, commas, missing number, junk, 1 MB, 200 filters; format → parse is the same.
- **Session:** sanitising table; damaged JSON → defaults, not overwritten; `eq_save` does not touch the engine, `eq_apply` not the
  database; JSON shapes; `COMMANDS`, handler and capability lists agree for the new commands.
- **UI (vitest):** golden; `edit.ts` (limits, steps, history, drag = one step, value text in 3 languages, preset → custom);
  store with a fake `invoke` (33 ms throttle with the last value sent, saves in order, failure toast, edit while off turns on, compare
  released on close); `FramePlayer`; SSR markup (roles, values, simple vs expert, attribution, no output); hotkey E (ignored
  while typing and in the mini window); key sets equal in 3 languages.
- **After merge, once:** workspace clippy/tests, UI check/test, mutation check of `eq.rs`, `eq_stage.rs`, `spectrum.rs`,
  `edit.ts`.
