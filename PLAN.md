# Piano Keyboard — Implementation Plan

A piano keyboard in safe-only, no-panic Rust, rendered with Iced in the browser
(WebAssembly, stable toolchain), played from the physical computer keyboard, with realistic
synthesized piano sound (A440 tuning, harmonics, inharmonicity, double decay,
resonance, and natural damper decay on key release).

## Goal

- Show a piano keyboard in the browser (Iced → WebAssembly via Trunk,
  stable Rust; Sauron is the spiked fallback — see Milestone 0 addendum).
- Overlay physical-keyboard glyphs on the piano keys they control.
- On physical key press: the piano key visually depresses and the note sounds.
- On physical key release: the piano key visually rises and the note **decays
  naturally** (damper engaged — fast exponential decay, never a hard stop/click).
- First-party code is safe-only (`#![forbid(unsafe_code)]`) and no-panic
  (all failures are `Result`s; enforced by Clippy lints in CI).
- Sound is synthesized from known piano acoustics: A440/12-TET pitch by
  default, stiff-string inharmonicity, hammer-strike spectrum, per-partial
  double decay (prompt sound + aftersound), unison-string beating,
  soundboard/body resonance, sympathetic resonance, hammer/damper noise.

## Non-goals (v1)

- Sampled/recorded piano sounds — synthesis only.
- Velocity-sensitive physical keys (computer keyboards send none) — fixed
  velocity, adjustable later in settings.
- MIDI-file playback, recording/sequencing, sustain-pedal foot controller
  hardware (Space-as-pedal is a later optional milestone).
- A guarantee of "zero unsafe in the whole binary": Iced, `wgpu`, `winit`,
  `web-sys`, and `wasm-bindgen` use `unsafe` internally. The guarantee is
  **zero `unsafe` in first-party source**, using only their safe APIs.
  Likewise "no-panic" covers first-party code paths; framework internals
  are out of our control, which is why versions are pinned.

## Key facts established at planning time

- UI framework (decided in the Milestone 0 addendum, 2026-12-13):
  **Iced 0.14.0 on stable Rust** via Trunk/winit/wgpu (WebGPU with WebGL2
  renderer feature augmentation, as in upstream examples), single
  `fn main() -> iced::Result` for wasm and native. GPUI 0.3.0 was spiked
  first (see M0 below) but rejected: it requires nightly
  (gpui/gpui-macros use unstable APIs; stable fails dev and release) and
  its web key events carry layout characters only. Sauron 0.70.0 was
  spiked as the fallback (DOM framework, also stable, 0.51 MB wasm).
- Browsers require a user gesture before `AudioContext` can start, so audio
  is created/resumed lazily on the first keypress/click.
- Keyboard input (verified in both re-spikes, Chrome headless): Iced's
  `keyboard::Event` carries `physical_key: Physical::Code(..)` (physical
  position, e.g. `Code(KeyZ)` even when the layout character is `"w"`),
  a `repeat` flag, and `window::Event::Unfocused` for blur — the typed
  subscription API feeds the pure mapping core directly, no web-sys
  listener needed for keys. (Sauron equivalent: `web-sys`
  `KeyboardEvent.code()` in `on_keydown`/`on_keyup`, plus a window blur
  listener dispatching into `update`.)

## Architecture

Dependency direction is one-way; all music theory lives in a pure crate
that is host-testable with no browser.

```
crates/
  piano-core/        Pitch (A440), inharmonicity/ spectrum/ decay tables,
                     key->note mapping, voice state machine, deterministic
                     offline renderer. No Iced, no web-sys.
  piano-audio-web/   web-sys AudioContext adapter (wasm only):
                     oscillator-graph voices (Phase A) and/or AudioWorklet
                     host (Phase B), convolver reverb, limiter.
  piano-ui/          Iced view: 88-key rendering, glyph labels, depression
                     animation, keyboard subscription (`physical_key`),
                     octave shift, UI chrome.
  kbd/               Binary: single Iced `main` (wasm + native);
                     crates/kbd/index.html is the Trunk entry page
                     (root Trunk.toml [build] target points at it, so
                     bare `trunk build`/`serve` work from the root).
assets/              Embedded OFL font for labels, if the spike requires it.
```

Data flow:

```
physical key down/up
  -> InputAdapter (Iced subscription: `physical_key` Code + repeat;
     `window::Unfocused` -> release-all)
  -> Mapping (physical code -> MidiNote, via stored press-time binding)
  -> PianoView state (depression animation) + AudioEngine.note_on/off
  -> Voice (partial oscillators or worklet voice; damper on release)
  -> dry bus + convolver send -> compressor/limiter -> destination
```

## Cross-cutting standards (apply to every milestone)

### Safe-only / no-panic

- `#![forbid(unsafe_code)]` at every first-party crate root.
- Workspace Clippy lints denied: `unwrap_used`, `expect_used`, `panic`,
  `todo`, `unimplemented`, `unreachable`, `indexing_slicing`,
  `arithmetic_side_effects`, `cast_possible_truncation`, `cast_sign_loss`.
  This forces `.get()`, `checked_*`/`saturating_*` arithmetic, `try_from`.
- Errors are typed enums in `piano-core`; Iced `update` stores errors in
  view state and show a banner instead of crashing.
- Float parameters validated with `is_finite`; non-finite input is an error.
- Release profile keeps `overflow-checks` off (defined wrapping) and relies
  on checked arithmetic in source.
- `assert!` allowed only inside `#[cfg(test)]` modules with a narrow
  `#[expect(..., reason = "...")]`.
- CI gates for every milestone: `cargo clippy --all-targets -- -D warnings`,
  host `cargo test`, `cargo check --target wasm32-unknown-unknown`,
  Trunk build, and a grep gate for `unsafe`/`unwrap(`/`expect(` in
  production sources.

### Tuning & acoustics (defaults)

- Pitch: `f0 = 440 * 2^((midi - 69) / 12)` — A440, 12-TET exactly
  (A0 = 27.5 Hz, C8 ≈ 4186.01 Hz). Optional Railsback-style stretch is a
  parameter defaulting to 0%, A4 always anchored at 440 Hz.
- Inharmonicity: `fn = n * f0 * sqrt((1 + B*n^2) / (1 + B))`, with `B(midi)`
  a versioned log-interpolated table (~1e-4 tenor, up to ~1e-3 short wound
  bass, ~1e-2 top octave), calibrated against published measurements.
- Spectrum: `1/n^p` rolloff (register/velocity dependent) times a
  hammer-strike factor at ~1/7–1/8 string length suppressing partials 7–8;
  partials above min(16 kHz, 0.45 * sample_rate) dropped.
- Decay: per partial, sum of two exponentials (fast prompt + slow
  aftersound); tau decreases with partial number and pitch (bass rings for
  seconds, top octave < 1 s).
- Unisons: 1 string (lowest bass), then 2, then 3, detuned a few cents for
  beating; in the oscillator phase, detune pairs only on strong partials.
- Resonance: generated-IR stereo convolver (filtered noise × exponential
  decay, ~2 s) as a send; sympathetic resonance from held/pedal notes'
  shared harmonics (approximated in Phase A, true coupling in Phase B);
  optional quiet duplex-scale resonance in the treble.
- Noise: filtered noise burst for hammer attack, thump/damper noise on
  release. Deterministic PRNG in `piano-core` (no `rand` dependency needed).
- Master chain: voice gain → dry + convolver send → compressor/limiter →
  destination, with per-register loudness normalization.

### Voice state machine

```
Idle --note_on--> Held --note_off (no pedal)--> Damping --(-60 dB)--> Idle
                    ^                                  |
                    +--- note_on (fade old ~20 ms) --+
Damping: per-partial tau compressed to ~70-250 ms (register dependent),
         plus damper noise. Never an instant gate.
Voice stealing: quietest/oldest Damping voice first. Polyphony cap set in
Milestone 4 by measurement.
```

### Input mapping (physical positions, layout-independent)

Default base octave C4; a single manual spanning 18 notes, C4–F5.
The home row is the white keys; selected keys in the row above supply
the black keys. This replaces the former two-manual layout
(`ZXCVBNM…` whites with `SD…` blacks, `QWERTYU…` whites with `23…`
blacks): the rows now work together as one keyboard, so black-key
placement follows the stagger of a real keyboard, which is also the
stagger of a real piano — each QWERTY-row key sits over the boundary
between two home-row keys:

```
 Q W E R T Y U I O P [ ]
  A S D F G H J K L ; '
```

| | Keys (physical positions) | Notes |
|---|---|---|
| Whites — home row | `A S D F G H J` · `K L ; '` | C D E F G A B · C D E F (next octave) |
| Blacks — QWERTY row, selected | `W E` · `T Y U` · `O P` | C# D# · F# G# A# · C# D# |

- Blacks are only the QWERTY-row keys that fall on a white-key
  boundary where a real piano has a black key: `W` over A\|S, `E` over
  S\|D, `T` over F\|G, `Y` over G\|H, `U` over H\|J, `O` over K\|L,
  `P` over L\|;. The remaining QWERTY-row keys are deliberately
  unmapped as notes: `Q` precedes the first white key, and `R` (D\|F),
  `I` (J\|K) and `[` (;\|') fall on the E–F and B–C semitone boundaries,
  where a real piano has no black key. The span therefore ends at F:
  the next white key would be `Return` (and its F# `]`), reserved
  below for octave shift.
- Keys are named by physical position (`KeyA`…`Quote`, `Semicolon`
  for `;`), not by the character a layout produces, so the mapping is
  identical on AZERTY/Dvorak/etc. — only the glyphs overlaid on the
  piano keys differ.
- `[` / `]` and on-screen buttons shift the base octave (clamped so
  the full 18-note span stays within MIDI 21–108). The binding
  captured at press time is what a later release turns off, so
  shifting mid-hold cannot stick a note.
- Held/repeated keydowns (`is_held` or held-set) never retrigger.
- Window blur / tab hidden releases all held notes (dampers engage,
  keys visually rise).
- Mapped keys are consumed by the subscription handler (no browser
  defaults such as Space-scroll; both re-spikes showed the framework
  prevent-defaulting mapped keys).

---

## Milestones

### Milestone 0 — Feasibility spike (go/no-go) — DONE 2026-12-13: GO (with conditions)

Prove the three risky assumptions before building anything real.
Spike code: `spike/` (standalone crate `kbd-spike-m0`, Trunk, own
`rust-toolchain.toml`). Rebuild/run:
`cd spike && trunk build --release` (nightly env, see findings), serve
`spike/dist/` with any static server, open `/?selftest=1` for the
synthetic-key sequence; `?backend=webgl|webgpu` forces a graphics
backend, `?nofont=1` skips the embedded font.

- [x] GPUI hello-world running in the browser via Trunk.
      Verified in Chrome 158 (headless, macOS arm64): Auto (WebGPU-first),
      forced `?backend=webgpu`, and forced `?backend=webgl` all render a
      labeled div that depresses on key events (screenshots taken).
      Firefox 162.0 / Safari 27.2 installed but **unverified**:
      headless Firefox blocked by profile/TCC permissions and GUI
      automation lacks Accessibility/Screen-Recording grants in the
      spike environment — manual checks remain (open the served spike,
      press keys, confirm the box depresses and the audio line updates).
- [x] Single-threaded determined and verified: build with
      `gpui_platform`/`gpui_platform_web` `default-features = false`
      (drops the default `multithreaded` feature / `wasm_thread`) and
      `WebPlatform::new_with_backend(false, ..)` ==
      `gpui_platform::single_threaded_web()`. Boots and runs served by a
      plain static server with `window.crossOriginIsolated == false`:
      no COOP/COEP headers, no `SharedArrayBuffer`. (Multithreaded would
      additionally need nightly `-Zbuild-std=std,panic_abort` + atomics
      rustflags per upstream `hello_web/.cargo/config.toml` — avoided.)
- [x] GPUI key events verified and decision made: **use a `web-sys`
      `KeyboardEvent.code` listener as the primary input adapter.**
      Evidence: gpui_platform_web 0.3.0 `dom_key_to_gpui_key` maps
      `event.key()` (layout char) only — `grep` finds no `.code()` use in
      the backend; `WebKeyboardLayout` is hardcoded `"US"`. Runtime
      self-test (synthetic `key="w", code="KeyZ"`): GPUI reports
      `key=w`, web-sys reports `code=KeyZ`. `is_held` correctly mirrors
      `event.repeat()`; modifier-only keys dispatch no KeyDown/KeyUp.
      Blur dispatches no synthetic keyup (source: `register_blur` only
      refreshes active status; runtime: blur-while-held leaves the GPUI
      held-set stuck) — release-all must listen to window `blur` /
      `visibilitychange` via web-sys. GPUI key delivery needs an
      explicitly focused view (`track_focus` + `window.focus(..)` at
      open); the web-sys window listener does not. Both listeners call
      `preventDefault` cooperatively for mapped keys.
- [x] `AudioContext` create/resume from a key handler + `sample_rate`
      readback verified mechanically in Chrome headless: context created
      lazily in the keydown handler, `sample_rate=48000` read from Rust,
      `resume()` called. Context stays `suspended` under synthetic
      (untrusted) events, as specified; the trusted-gesture transition
      to `running` (+ audible beep) is a manual step (GUI keystroke
      injection was permission-blocked in the spike environment).
- [x] Text rendering: **embedded OFL font is mandatory.** The web text
      system starts with an empty font database
      (`CosmicTextSystem::new_without_system_fonts(..)`); with
      `?nofont=1` the window paints blank white. Embedding IBM Plex Sans
      Regular (OFL 1.1, `spike/assets/`) via
      `cx.text_system().add_fonts(vec![Cow::Borrowed(include_bytes!(..))])`
      before `open_window` renders all labels correctly.
- [x] Exact versions pinned (spike `Cargo.lock`, 578 packages):
      `gpui =0.3.0`, `gpui_platform =0.3.0`, `gpui_platform_web =0.3.0`,
      `gpui_renderer_wgpu =0.3.0` (transitive), `wgpu 31.0.1`,
      `web-sys =0.3.107`, `wasm-bindgen =0.2.130`,
      `wasm-bindgen-futures 0.4.80`, `console_error_panic_hook 0.1.7`.
      Toolchain: **nightly-2026-11-30** (same pin as upstream
      `hello_web`); Trunk 0.22.2. Stable 1.99.1 fails both dev and
      release: `gpui-macros` uses unstable `str::trim_prefix` (dev,
      inspector module) and `gpui` itself uses unstable features
      (`drop_guard`, 4 errors) in release. Also note: a
      `RUSTUP_TOOLCHAIN` env var shadows `rust-toolchain.toml` — CI must
      set/align it explicitly. Release wasm (no wasm-opt, matching
      upstream `data-wasm-opt="0"`): 13.6 MB; dev wasm: 364 MB.

Exit criteria: hello-world with a labeled, depressing div responds to
physical keys in a real browser; audio context unlocks on first keypress;
all version pins recorded. **Status: GO.** Criteria met in Chrome
(headless Blink with real event/audio/GPU code paths; trusted-gesture
audio and Firefox/Safari runs remain as manual checks above). The
`web-sys` code-listener path is adopted as primary input (see above);
no different GPUI web crate needed. Safe-only feasibility also probed:
the spike crate root carries `#![forbid(unsafe_code)]` and compiles
clean for `wasm32-unknown-unknown` with no `unsafe` in first-party code.

#### Milestone 0 addendum (2026-12-13): framework re-spike — Iced primary, Sauron fallback

Nightly is objectionable, so GPUI was replaced before M1. Both preferred
alternatives were spiked on **stable** 1.99.1 (`spike-iced/`,
`spike-sauron/`; same labeled depressing div + physical-code/repeat/
blur/audio self-test as the GPUI spike, headless Chrome 158):

- **Iced 0.14.0** (`iced =0.14.0`, `iced_winit 0.14.1`, `winit 0.30.13`,
  `wgpu 27.0.1`; wasm features `webgl` + `fira-sans` per upstream
  counter example; MSRV 1.88): builds/renders via Trunk (9.2 MB release
  wasm). Keyboard subscription delivers `physical_key =
  Code(KeyZ)` with logical `"w"` (physical position preserved through
  winit), `repeat` on auto-repeat, and `window::Event::Unfocused` on
  blur — blur-while-held released app-side via the subscription
  (no synthetic keyup from the framework, handled in `update`).
  `AudioContext` unlock identical to GPUI spike (`sample_rate=48000`,
  suspended under synthetic events). Text via embedded Fira Sans.
- **Sauron 0.70.0** (`sauron-core 0.70.0`; last release 2025-01-27):
  also builds/renders on stable (0.51 MB release wasm, DOM, no GPU
  needed, system fonts). `on_keydown`/`on_keyup` expose web-sys
  `KeyboardEvent.code()`/`repeat()` directly (`code=KeyZ key=w`
  proven); root `tabindex=0` + programmatic focus on mount works;
  blur released app-side via web-sys window listener dispatching
  `Msg::WindowBlur` through a thread-local `Program` handle
  (`Program::dispatch`, safe-only on single-threaded wasm).

Decision: **Iced is primary** — actively maintained (0.14.0,
2025-12-07), physical-key/repeat/blur are first-class typed events
feeding the pure core through `update` with no out-of-band glue, and
the wgpu WebGL2 path covers browsers without WebGPU. Sauron remains
the documented fallback (DOM piano keys + CSS would also work; its
risks are the stale release cadence and split-crate API surface).
Other stable-wasm frameworks (Leptos/Yew/Dioxus/eframe) were not
spiked: both preferred candidates proved usable, so no third
candidate was needed. `spike/` (GPUI) is retained as historical
evidence only. Still unverified (all frameworks): Firefox/Safari
runs and the trusted-gesture `AudioContext` → `running` transition —
manual checks, unchanged from above.

### Milestone 1 — Workspace skeleton + lint regime

- [x] Workspace with the four crates above; empty-but-compiling modules.
      Pin stable in `rust-toolchain.toml` (tested: 1.99.1; Iced MSRV
      1.88) and align CI's toolchain env (a stray `RUSTUP_TOOLCHAIN`
      shadows the file — M0 gotcha). No nightly anywhere.
- [x] `#![forbid(unsafe_code)]` everywhere; workspace lint table as specified.
- [x] CI script/checks: clippy `-D warnings`, host tests, wasm check,
      Trunk build, source grep gate.
- [x] `piano-core` error types (no `anyhow` in core).

Exit criteria: `cargo test` and clippy green on host; wasm + Trunk build green.
**Status: DONE 2026-12-13.** `scripts/ci.sh` (grep gate, clippy
`-D warnings`, host tests, wasm check, Trunk build) passes end to end;
The entry HTML is passed positionally
(`trunk build crates/kbd/index.html --release`) with the root
`Trunk.toml` pointing `[build] target` at `crates/kbd/Cargo.toml`.
(Update: `[build] target` now points at
`crates/kbd/index.html` directly, so bare `trunk build`/`serve`
from the root work; targeting the `Cargo.toml` made bare runs
fall back to a missing `./index.html`.)

### Milestone 2 — `piano-core`: pitch, mapping, voice state machine

Pure logic, fully host-tested.

- [x] `MidiNote` newtype validated to 21..=108; note names; A440 pitch fn.
- [x] `AcousticParams`: `B(midi)` interpolation, partial list builder
      (frequency, amplitude, prompt/aftersound taus, string count/detunes),
      stretch parameter (default 0).
- [x] Physical-code → note mapping for the single home-row/QWERTY-row
      manual (18 notes, C–F), parameterized by base octave;
      press-binding store (`press(code) -> Option<Note>`,
      `release(code) -> Option<Note>`), octave shift with clamping.
- [x] `VoiceState` machine: `Held -> Damping -> Finished`, damper taus,
      re-press-during-damping, voice-stealing order, blur = release-all.
- [x] Tests: A4 = 440 Hz within 1e-6 (plus A0/C8 anchors); partials sharp
      and monotonic in `n`; mapping injective for every legal base octave;
      release enters Damping (not Finished) and finishes only after the
      computed tail; held-set survives octave shifts.

Exit criteria: all core tests pass on host; no `unsafe`, no denied lints.
**Status: DONE 2026-12-13.** `piano-core` modules `pitch`, `acoustic`,
`mapping`, `voice` land with 36 host tests passing (A4 = 440 Hz within
1e-6, A0/C8 anchors, sharp monotonic partials, injective mapping at
every legal base, Damping-only-after-release with computed tail,
held bindings surviving octave shifts), clippy `-D warnings` clean.

### Milestone 3 — Offline renderer + measured validation

The same DSP core later reused by the worklet; here it proves the model.

- [x] `render_note(midi, velocity, hold_secs, sample_rate, release_at)`
      returning `Result<Vec<f32>, Error>` with checked allocation/lengths.
      Additive partials with double-decay envelopes, unison detunes,
      hammer noise burst, damper tail after `release_at`.
- [x] Analysis tests: fundamental/partial peak frequencies via Goertzel
      probes; per-partial decay slopes (highs decay faster); release tail
      RMS falls smoothly with **no click** (max sample-to-sample delta at
      damper onset comparable to steady-state); no NaN/denormal blowups
      over all 88 notes at several velocities/sample rates.
- [x] Tune `AcousticParams` constants by ear against the rendered output
      (export WAV fixtures during development; not shipped).

Exit criteria: numeric evidence that pitch, inharmonicity, double decay,
and click-free damper release behave as modeled across the full range.
**Status: DONE 2026-12-13.** `render_note` (+ `render_note_with_release`)
land in `piano-core::render` with stochastic-free deterministic output
(seeded `SplitMix64`). Analysis tests measure: fundamental and
inharmonic partial peaks by Goertzel probing, high partials decaying
faster than the fundamental, double decay slowing over time, damper
onset delta within 3x steady-state with smoothly falling tail RMS, and
clean finite output for all 88 notes at 22.05 and 48 kHz
and two velocities — 46 core tests pass, 1 ignored manual WAV export.
WAV fixtures exported for notes 21/45/60/69/96/108 under
`$TMPDIR/kbd-wav-fixtures` (peaks 0.25–0.65, tails ending near zero);
v1 anchor constants retained as measured values fit the model.

### Milestone 4 — Web audio engine, Phase A (oscillator graph)

- [x] `AudioEngine` (wasm): lazy `AudioContext` on first gesture; `note_on` /
      `note_off` / `release_all` mirroring the core state machine.
- [x] Per-voice partial oscillators + gains; envelopes from `AcousticParams`
      via `setTargetAtTime`/exponential ramps; damper = scheduled tau
      compression + noise buffer source; cleanup via `onended`/timeout
      accounting (no leaks).
- [x] Shared noise buffer (hammer/damper), convolver send with generated IR,
      dry path, compressor limiter, master gain; per-register normalization.
- [x] Sympathetic approximation: quiet resonance gain fed by existing voices
      (convolver first; per-held-note harmonic filters only if cheap).
- [x] Polyphony cap + stealing wired to core policy; failed context falls
      back to a user-visible "audio unavailable" state, never a panic.

Exit criteria: in-browser, mapped keys produce correct pitches with natural
release decay; 10-note chord and rapid glissando run without distortion,
runaway node counts, or leaked oscillators (inspect via `about:web-audio`
/ browser tooling during development).
**Status: DONE 2026-12-13 (headless-verified; audible check manual as in
M0).** `piano-audio-web::AudioEngine` implements Phase A: lazy context,
per-partial oscillators (unison-detuned on strong partials only) with
segmented double-decay envelopes, damper tau-compression ramps plus
hammer/damper noise from a shared buffer, generated-IR convolver send
(Phase A sympathetic approximation), dry bus, compressor limiter, master
gain, per-register normalization, core-policy stealing with 20 ms fades,
and `onended` counters with sweep/disconnect cleanup. CI gains a
wasm32 clippy step. Verified headless Chrome 158 via the binary's M4
harness DOM log: `sr=48000`, correct note mapping (KeyA→C4, KeyW→C#4,
…), 10-note chord (11 active with overlap, ~40 oscillators/note), rapid
glissando W→E→T→Y→U, blur `mapped=1 released=1`, zero audio errors.
Context stays `suspended` under synthetic events (as in M0), so tail
timing/`onended` counts and audible pitch remain trusted-gesture manual
checks; the temporary harness is replaced by the PianoView in M5.

### Milestone 5 — Iced piano view

- [x] `PianoView` state + `subscription`: Iced keyboard events
      (`physical_key` Code + `repeat`) routed to the mapping core;
      view re-renders on state change.
- [x] Keyboard rendering: 88 keys (A0–C8) scaled to window — whites in a
      row, blacks overlaid at boundaries (stack/layered containers);
      narrow-window mode shows a windowed range following the mapped
      octave.
- [x] Glyph labels on mapped keys (update on octave shift); note-name
      labels on C keys. Font: embedded (Fira Sans via the `fira-sans`
      feature proven in the spike, or a bundled OFL font if its loader
      API is confirmed in M5).
- [x] Depression animation: press ~30–50 ms down (offset + color/shadow
      change), release ~80–120 ms up; redraw tick only while a key is
      animating (no idle repaint loop).
- [x] Chrome: title, octave indicator with −/+ buttons, "press any key to
      enable sound" hint until context runs, error banner.
- [x] Wire audio unlock to the first keypress; `window::Unfocused`
      subscription event releases all held keys (proven in re-spike).

Exit criteria: press/release of every mapped key visually depresses/raises
the correct piano key in sync with sound; idle window does not busy-repaint.
**Status: DONE 2026-12-13 (headless Chrome verified).**
`piano-ui::PianoView` owns mapping/animation state and emits audio
`Effect`s; the binary glues them to the engine. Rendering uses a
responsive stack: 52 whites in a row, 36 blacks centered on boundaries
(geometry unit-tested), glyph labels from the current base octave plus
C-key note names, embedded Fira Sans, and a 36-semitone windowed range
below 720 px that follows the mapped octave. Depression animates
40 ms down / 100 ms up with offset + color mixing; the 16 ms tick
subscription (`iced::time::every`, tokio feature) is batched in only
while `is_animating()`, so idle windows do not repaint. Chrome shows
title, status, hint until unlock, error banner, and −/+ octave buttons.
Headless selftest confirms: correct keys depress (C4 white + C#4 black
held in final frame), `[`/`]` shift voices C4→C5→C4, blur releases all,
zero audio errors; narrow (500 px) window renders the windowed range.

### Milestone 6 — Hardening + Phase B decision gate

- [x] Browser matrix (Chrome/Firefox/Safari, WebGPU + WebGL2): keyboard
      layouts, repeat, blur mid-hold, resize, octave-shift-while-held.
- [x] Benchmarks: oscillator/node counts and CPU under chord/glissando
      stress; first-note latency after unlock; memory of cached buffers/IR.
- [x] Decision: stay on Phase A, or trigger Phase B.
      Phase B = AudioWorklet: JS processor shim + separate Rust→WASM DSP
      module (reusing the Milestone 3 block renderer), one node, notes via
      `postMessage`, true sympathetic-string coupling. UI and theory
      unchanged; only `piano-audio-web` behind the same trait grows.

Exit criteria: benchmark numbers recorded; Phase A/B call documented in
this plan (amend the file with the outcome).
**Status: DONE 2026-12-13. Decision: STAY on Phase A (no Phase B trigger).**

Browser matrix (headless Chrome 158 via CDP/DOM log, real clock):
WebGL2 (`--use-angle=swiftshader-webgl`) and WebGPU-forced
(`--use-angle=swiftshader`) both render and play the full selftest
sequence with zero audio errors. Verified there: layout independence
(`code=KeyA,key=q` → C4; `code=KeyZ,key=w` → no note), auto-repeat
swallowed (one note per physical press), blur mid-hold releases all,
octave-shift-while-held releases the pressed note (C4 released at
base C5, next press C5), resize 1100→500 px switches to the windowed
range. Firefox headless screenshot came up blank in this environment
(content/GPU sandbox failures in the log; same class as the M0
environment limits) and Safari WebDriver session creation returned
HTTP 500 (remote-automation permission needs a GUI toggle) — those two
remain manual trusted-gesture checks, unchanged from M0.

Benchmarks (48 kHz unless noted; `benchmark_report` /
`benchmark_chord_render` ignored tests):
- Oscillators/voice: C4 = 40 (matches the browser counter exactly),
  max 42 over all 88 notes, average 29.9. Estimated nodes/voice
  ≈ 2×oscillators + partials + 5; 10-note chord ≈ 377 oscillators /
  ~1101 nodes; worst case at the 32-voice cap ≈ 4256 nodes.
- First-note latency (first keydown → engine note-on + DOM log,
  includes `AudioContext` creation, graph build, and IR generation):
  99 ms (WebGL2 run), 95 ms (WebGPU run), headless SwiftShader.
- Cached buffers: noise 192,000 B (1 s mono), convolver IR 768,000 B
  (2 s stereo) at 48 kHz; 384,000 B / 1,536,000 B at 96 kHz.
- Offline chord render (CPU proxy for a worklet renderer): 10 notes ×
  2 s @ 48 kHz rendered+ mixed in 493 ms in a **debug** build
  (~40× realtime; release will be faster) — the DSP model itself is
  cheap if Phase B is ever needed.
- Caveat: the headless context stays `suspended` under synthetic
  events, so sustained audio-render CPU (oscillators actually
  sounding) could not be measured here; node counts above are the
  binding constraint and they are comfortably bounded.

Decision rationale: node counts are bounded and modest (the 10-note
chord that the plan worried about is ~1.1k nodes, not a runaway),
first-note latency is ~100 ms worst-case including one-time unlock
costs, and the glissando/chord stress sequence runs error-free.
Phase B triggers instead if a trusted-device run shows dropouts or
high CPU under sustained glissando at the 32-voice cap — at that
point only `piano-audio-web` changes behind the same engine API,
reusing the Milestone 3 block renderer in a worklet.

### Milestone 7 — Polish (optional, after core acceptance)

- [x] Mouse/touch playing: click keys, drag glissando, release damps.
- [x] Space bar as sustain pedal (core state machine already anticipates it).
- [x] Label modes (glyphs / note names / both), hide labels when narrow.
- [x] Settings: velocity, master volume, stretch amount, reverb mix.
- [x] Custom canvas/widget piano rendering if widget layout/perf proves limiting.

**Status: DONE 2026-12-13.** Mouse/touch playing via per-key
`MouseArea` (press/release/enter glissando + global release) with
keyboard-held notes protected from mouse retrigger; Space is the
sustain pedal end-to-end (core deferral → engine scheduling, blur
clears it); label modes glyphs/notes/both with narrow-width hiding;
settings sliders for velocity, volume, stretch (±10¢), and reverb
mix wired into the engine. Browser-verified via CDP real input:
click C4 → drag glissando E4→F4 → release damps; touch tap G4;
velocity slider drag logged `settings vel=0.1→1`; Labels button
cycled to glyphs; Space pedal deferred C4 until lift
(`pedal=false released=1`); oscillator cleanup reached started=ended
in the running context. That verification caught and fixed a real
hit-area bug (full-area black-key wrappers made every black
`MouseArea` span the piano; hit areas are now exactly the key boxes).
Custom canvas rendering is **not triggered**: the widget stack layout
renders all 88 keys correctly at wide and narrow sizes with no
observed perf limit, so the conditional item closes as evaluated-not-needed.

---

## Acceptance criteria (whole project)

- Every mapped physical key depresses the matching piano key visually and
  sounds the correct A440 pitch; release raises the key and the note decays
  audibly (measured tail, no hard cut, no click).
- A4 measures 440 Hz; partials follow the inharmonic formula; highs decay
  faster than lows; bass rings longer than treble.
- Chords/glissandi do not clip (limiter), leak nodes, or stick notes after
  blur, repeat, or mid-hold octave shift.
- First-party sources contain no `unsafe`, `unwrap`, `expect`, or indexing;
  clippy `-D warnings`, host tests, wasm check, and Trunk build all pass.
- Runs in current Chrome/Firefox/Safari over a local Trunk server
  (single-threaded build; COOP/COEP headers only if multithreaded).

## Risks & mitigations

| Risk | Mitigation |
|---|---|
| Iced pre-1.0 churn (0.14); wgpu/winit web maturity | Pin exact versions (M0 addendum); isolate Iced API use to `piano-ui`/`kbd`; Sauron fallback already spiked behind the same `piano-core` interface |
| GPUI web key events lack physical codes; GPUI needs nightly | Resolved by framework switch (M0 addendum): Iced subscription carries `physical_key` Code + repeat + `Unfocused`; GPUI spike retained as history only |
| WebGPU/WebGL2 unavailable in some browser (Iced/wgpu) | `webgl` renderer feature for the WebGL2 path (proven headless); Sauron DOM fallback needs no GPU at all |
| Oscillator node explosion (Phase A) | Partial caps, detune pairs only on strong partials, polyphony cap, Milestone 6 gate to worklet |
| `AudioContext` sample-rate variance | All model math parameterized by `ctx.sample_rate`; renderer tests at multiple rates |
| First-gesture latency/jank | Lazy init on any pointer/key gesture; IR and noise precomputed at unlock |
| Constants (`B`, taus) sound wrong | Milestone 3 measurement harness + WAV fixtures; constants isolated in one versioned table |

## Open decisions (defaults assumed unless changed)

1. Display: full 88 keys scaled (narrow-window fallback) — assumed.
2. Audio: oscillator-graph MVP first, worklet only if benchmarks fail — assumed.
3. Sustain pedal (Space): Milestone 7, not v1 core — assumed.
4. Tuning: pure A440 equal temperament; stretch optional at 0% — assumed.
5. UI framework: Iced 0.14.0 primary (stable), Sauron 0.70.0 fallback —
   decided in Milestone 0 addendum (both spiked on stable; GPUI rejected
   over its nightly requirement).
