#![forbid(unsafe_code)]
//! Iced piano view: 88-key rendering, glyph labels, depression animation,
//! keyboard subscription, octave-shift chrome. Audio is reached only
//! through [`Effect`]s consumed by the binary's glue code.
//!
//! The physical-key conversion lives here (Iced-aware) while the mapping
//! itself lives in `piano-core` (Iced-free): Iced reports
//! `Physical::Code(..)` positions, and this module translates exactly the
//! positions the mapping models.

use iced::event;
use iced::keyboard;
use iced::time::Instant;
use iced::widget::{
    Column, Row, Space, Stack, button, container, mouse_area, responsive, slider, text,
};
use iced::{Background, Border, Color, Element, Length, Padding, Subscription, Theme, alignment};
use piano_core::{KeyMapping, MidiNote, PhysicalKey};

/// Translate an Iced physical key code to the core's `PhysicalKey`.
/// Positions the mapping does not model (digits, modifiers, function
/// keys, letters outside the diagram, …) return `None`.
#[must_use]
pub fn physical_key_from_code(code: iced::keyboard::key::Code) -> Option<PhysicalKey> {
    use iced::keyboard::key::Code;
    Some(match code {
        Code::KeyQ => PhysicalKey::KeyQ,
        Code::KeyW => PhysicalKey::KeyW,
        Code::KeyE => PhysicalKey::KeyE,
        Code::KeyR => PhysicalKey::KeyR,
        Code::KeyT => PhysicalKey::KeyT,
        Code::KeyY => PhysicalKey::KeyY,
        Code::KeyU => PhysicalKey::KeyU,
        Code::KeyI => PhysicalKey::KeyI,
        Code::KeyO => PhysicalKey::KeyO,
        Code::KeyP => PhysicalKey::KeyP,
        Code::KeyA => PhysicalKey::KeyA,
        Code::KeyS => PhysicalKey::KeyS,
        Code::KeyD => PhysicalKey::KeyD,
        Code::KeyF => PhysicalKey::KeyF,
        Code::KeyG => PhysicalKey::KeyG,
        Code::KeyH => PhysicalKey::KeyH,
        Code::KeyJ => PhysicalKey::KeyJ,
        Code::KeyK => PhysicalKey::KeyK,
        Code::KeyL => PhysicalKey::KeyL,
        Code::Semicolon => PhysicalKey::Semicolon,
        Code::Quote => PhysicalKey::Quote,
        Code::BracketLeft => PhysicalKey::BracketLeft,
        Code::BracketRight => PhysicalKey::BracketRight,
        Code::Comma => PhysicalKey::Comma,
        Code::Period => PhysicalKey::Period,
        Code::Slash => PhysicalKey::Slash,
        Code::Backslash => PhysicalKey::Backslash,
        Code::Minus => PhysicalKey::Minus,
        Code::Equal => PhysicalKey::Equal,
        Code::Space => PhysicalKey::Space,
        Code::Enter => PhysicalKey::Enter,
        _ => return None,
    })
}

/// Messages the piano view understands (the binary's app message type).
#[derive(Debug, Clone)]
pub enum Message {
    /// Physical key pressed (repeat already filtered by the subscription).
    KeyDown(PhysicalKey),
    /// Physical key released.
    KeyUp(PhysicalKey),
    /// Window lost focus: release everything.
    Blurred,
    /// On-screen octave-down button.
    OctaveDown,
    /// On-screen octave-up button.
    OctaveUp,
    /// Animation clock tick (subscribed only while a key animates).
    /// The payload-less tick reads `Instant::now()` in `update`, because
    /// the wasm time backend's instant type differs from `web_time`.
    Tick,
    /// Pointer pressed on a piano key (mouse/touch playing).
    MouseDown(MidiNote),
    /// Pointer released on a piano key.
    MouseUp(MidiNote),
    /// Pointer entered a piano key (drag glissando while held).
    MouseEnter(MidiNote),
    /// Left button released anywhere (global, for drag-off release).
    PointerReleased,
    /// Cycle the key-label mode.
    CycleLabels,
    /// Settings sliders.
    VelocityChanged(f32),
    MasterChanged(f32),
    StretchChanged(f32),
    ReverbChanged(f32),
}

/// An instruction for the binary glue (audio engine).
#[derive(Debug, Clone, PartialEq)]
pub enum Effect {
    /// Start sounding a note.
    NoteOn(MidiNote),
    /// Damp a note (key release).
    NoteOff(MidiNote),
    /// Damp every held note (blur).
    ReleaseAll(Vec<MidiNote>),
    /// Sustain pedal (Space) pressed/released.
    Pedal(bool),
    /// Settings changed; apply all of them to the engine.
    Settings(Settings),
}

/// User-adjustable settings (Milestone 7 sliders).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Settings {
    /// Fixed note velocity 0..=1.
    pub velocity: f32,
    /// Master gain 0..=1.
    pub master: f32,
    /// Tuning stretch, cents per octave.
    pub stretch_cents: f32,
    /// Convolver return level 0..=1.
    pub reverb: f32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            velocity: 0.8,
            master: 0.9,
            stretch_cents: 0.0,
            reverb: 0.55,
        }
    }
}

/// Key label display mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LabelMode {
    /// Physical-key glyphs only.
    Glyphs,
    /// Note names only.
    NoteNames,
    /// C-note names plus glyphs (default).
    #[default]
    Both,
}

impl LabelMode {
    /// The next mode in the cycle.
    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::Glyphs => Self::NoteNames,
            Self::NoteNames => Self::Both,
            Self::Both => Self::Glyphs,
        }
    }

    /// Short display name for the chrome button.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Glyphs => "glyphs",
            Self::NoteNames => "notes",
            Self::Both => "both",
        }
    }
}

/// Label lines for a key under `mode` (`show` = wide enough to label).
#[must_use]
pub fn key_label_lines(
    mode: LabelMode,
    note: MidiNote,
    glyph: Option<&str>,
    show: bool,
) -> Vec<String> {
    if !show {
        return Vec::new();
    }
    match mode {
        LabelMode::Glyphs => glyph.map_or_else(Vec::new, |g| vec![g.to_string()]),
        LabelMode::NoteNames => {
            if note.pitch_class() == 0 {
                vec![note.name()]
            } else {
                vec![note.pitch_class_name().to_string()]
            }
        }
        LabelMode::Both => {
            let mut lines: Vec<String> = Vec::new();
            if note.pitch_class() == 0 {
                lines.push(note.name());
            }
            if let Some(g) = glyph {
                lines.push(g.to_string());
            }
            lines
        }
    }
}

/// Press animation duration in milliseconds (spec: ~30–50 ms).
pub const PRESS_MS: f64 = 40.0;
/// Release animation duration in milliseconds (spec: ~80–120 ms).
pub const RELEASE_MS: f64 = 100.0;
/// Window width at/above which all 88 keys are shown, in pixels.
pub const FULL_WIDTH_THRESHOLD: f32 = 720.0;
/// Number of semitones shown in narrow-window (windowed) mode.
pub const WINDOWED_NOTES: u8 = 36;

/// Depression depth (0 = up, 1 = fully down) after `elapsed_ms`.
#[must_use]
pub fn depression_progress(elapsed_ms: f64, pressing: bool) -> f32 {
    let dur = if pressing { PRESS_MS } else { RELEASE_MS };
    let elapsed = if elapsed_ms.is_finite() {
        elapsed_ms.max(0.0)
    } else {
        0.0
    };
    let ratio = (elapsed / dur).clamp(0.0, 1.0);
    let value = if pressing { ratio } else { 1.0 - ratio };
    f32_of(value)
}

fn f32_of(value: f64) -> f32 {
    #[allow(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        reason = "unit-interval animation/geometry values"
    )]
    let narrowed = value as f32;
    narrowed
}

fn f32_of_usize(value: usize) -> f32 {
    let wide = u32::try_from(value).unwrap_or(u32::MAX);
    f32_of(f64::from(wide))
}

/// Pixel layout of one piano key within the rendered keyboard area.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct KeyLayout {
    /// The piano note.
    pub note: MidiNote,
    /// Whether this is a black key.
    pub is_black: bool,
    /// Left edge in pixels from the keyboard's left edge.
    pub x: f32,
    /// Key width in pixels.
    pub width: f32,
    /// Key height in pixels (blacks are shorter).
    pub height: f32,
}

/// The visible note range for a window `width` px wide at `base`.
/// Wide windows show all 88 keys; narrow windows show a
/// [`WINDOWED_NOTES`]-semitone window that follows the mapped octave
/// (starting one octave below the base, clamped to the piano).
#[must_use]
pub fn visible_range(base: u8, width: f32) -> (u8, u8) {
    if width.is_finite() && width >= FULL_WIDTH_THRESHOLD {
        return (21, 108);
    }
    let span = i32::from(WINDOWED_NOTES).saturating_sub(1);
    let mut start = i32::from(base).saturating_sub(12);
    let max_start = 108i32.saturating_sub(span);
    if start < 21 {
        start = 21;
    }
    if start > max_start {
        start = max_start;
    }
    let start_u8 = u8::try_from(start).unwrap_or(21);
    let end_u8 = u8::try_from(start.saturating_add(span)).unwrap_or(108);
    (start_u8, end_u8)
}

/// Compute key layouts for notes `start..=end` across `width`×`height`.
/// Whites tile the full width evenly; each black key is centered on the
/// boundary preceding it, at 62% of the white width and height.
#[must_use]
pub fn key_layouts(start: u8, end: u8, width: f32, height: f32) -> Vec<KeyLayout> {
    let mut layouts: Vec<KeyLayout> = Vec::new();
    let mut white_count: usize = 0;
    for value in start..=end {
        if let Ok(note) = MidiNote::new(value)
            && note.is_white_key()
        {
            white_count = white_count.saturating_add(1);
        }
    }
    let whites = f32_of_usize(white_count.max(1));
    let white_w = width / whites;
    let black_w = white_w * 0.62;
    let mut white_index: usize = 0;
    for value in start..=end {
        let Ok(note) = MidiNote::new(value) else {
            continue;
        };
        if note.is_white_key() {
            layouts.push(KeyLayout {
                note,
                is_black: false,
                x: f32_of_usize(white_index) * white_w,
                width: white_w,
                height,
                // (white_index carried for debugging/tests)
            });
            white_index = white_index.saturating_add(1);
        } else {
            let boundary = f32_of_usize(white_index) * white_w;
            layouts.push(KeyLayout {
                note,
                is_black: true,
                x: boundary - black_w / 2.0,
                width: black_w,
                height: height * 0.62,
            });
        }
    }
    layouts
}

#[derive(Debug, Clone, Copy)]
struct Anim {
    note: MidiNote,
    pressing: bool,
    started: Instant,
}

impl Anim {
    fn duration_ms(self) -> f64 {
        if self.pressing { PRESS_MS } else { RELEASE_MS }
    }

    fn elapsed_ms(self, now: Instant) -> f64 {
        now.duration_since(self.started).as_secs_f64() * 1000.0
    }

    fn finished(self, now: Instant) -> bool {
        self.elapsed_ms(now) >= self.duration_ms()
    }
}

/// Piano view state: the core key mapping plus per-key depression
/// animation. Purely presentational — sound is driven by [`Effect`]s.
#[derive(Debug, Clone)]
pub struct PianoView {
    mapping: KeyMapping,
    anims: Vec<Anim>,
    now: Instant,
    pedal_down: bool,
    pointer_down: bool,
    mouse_note: Option<MidiNote>,
    labels: LabelMode,
    settings: Settings,
}

impl Default for PianoView {
    fn default() -> Self {
        Self::new()
    }
}

impl PianoView {
    /// A fresh view at the default base octave C4.
    #[must_use]
    pub fn new() -> Self {
        Self {
            mapping: KeyMapping::new(),
            anims: Vec::new(),
            now: Instant::now(),
            pedal_down: false,
            pointer_down: false,
            mouse_note: None,
            labels: LabelMode::Both,
            settings: Settings::default(),
        }
    }

    /// Whether the Space sustain pedal is currently held.
    #[must_use]
    pub const fn pedal_down(&self) -> bool {
        self.pedal_down
    }

    /// Current key-label mode.
    #[must_use]
    pub const fn label_mode(&self) -> LabelMode {
        self.labels
    }

    /// Current settings.
    #[must_use]
    pub const fn settings(&self) -> Settings {
        self.settings
    }

    /// Cycle the key-label mode (chrome button).
    pub fn cycle_labels(&mut self) {
        self.labels = self.labels.next();
    }

    fn keyboard_holds(&self, note: MidiNote) -> bool {
        self.mapping.held_notes().contains(&note)
    }

    /// Pointer press on a piano key (mouse/touch).
    pub fn mouse_down(&mut self, note: MidiNote, now: Instant) -> Vec<Effect> {
        self.now = now;
        self.pointer_down = true;
        if self.mouse_note == Some(note) {
            return Vec::new();
        }
        self.mouse_note = Some(note);
        if self.keyboard_holds(note) {
            return Vec::new();
        }
        self.start_anim(note, true, now);
        vec![Effect::NoteOn(note)]
    }

    /// Pointer entered a piano key: during a held drag this is a
    /// glissando step (old mouse note off, new note on).
    pub fn mouse_enter(&mut self, note: MidiNote, now: Instant) -> Vec<Effect> {
        self.now = now;
        if !self.pointer_down || self.mouse_note == Some(note) {
            return Vec::new();
        }
        let mut effects: Vec<Effect> = Vec::new();
        if let Some(old) = self.mouse_note.take()
            && !self.keyboard_holds(old)
        {
            self.start_anim(old, false, now);
            effects.push(Effect::NoteOff(old));
        }
        self.mouse_note = Some(note);
        if !self.keyboard_holds(note) {
            self.start_anim(note, true, now);
            effects.push(Effect::NoteOn(note));
        }
        effects
    }

    /// Pointer released on a piano key.
    pub fn mouse_up(&mut self, note: MidiNote, now: Instant) -> Vec<Effect> {
        self.now = now;
        self.pointer_down = false;
        if self.mouse_note != Some(note) {
            return Vec::new();
        }
        self.mouse_note = None;
        if self.keyboard_holds(note) {
            return Vec::new();
        }
        self.start_anim(note, false, now);
        vec![Effect::NoteOff(note)]
    }

    /// Pointer released anywhere (drag-off cleanup).
    pub fn pointer_released(&mut self, now: Instant) -> Vec<Effect> {
        self.now = now;
        self.pointer_down = false;
        let Some(note) = self.mouse_note.take() else {
            return Vec::new();
        };
        if self.keyboard_holds(note) {
            return Vec::new();
        }
        self.start_anim(note, false, now);
        vec![Effect::NoteOff(note)]
    }

    fn setting_effect(&mut self) -> Vec<Effect> {
        vec![Effect::Settings(self.settings)]
    }

    /// Velocity slider moved (0..=1).
    pub fn set_velocity(&mut self, value: f32) -> Vec<Effect> {
        if !value.is_finite() {
            return Vec::new();
        }
        self.settings.velocity = value.clamp(0.0, 1.0);
        self.setting_effect()
    }

    /// Master-volume slider moved (0..=1).
    pub fn set_master(&mut self, value: f32) -> Vec<Effect> {
        if !value.is_finite() {
            return Vec::new();
        }
        self.settings.master = value.clamp(0.0, 1.0);
        self.setting_effect()
    }

    /// Stretch slider moved (cents per octave, −10..=10 here;
    /// the core accepts −50..=50).
    pub fn set_stretch(&mut self, value: f32) -> Vec<Effect> {
        if !value.is_finite() {
            return Vec::new();
        }
        self.settings.stretch_cents = value.clamp(-10.0, 10.0);
        self.setting_effect()
    }

    /// Reverb-mix slider moved (0..=1).
    pub fn set_reverb(&mut self, value: f32) -> Vec<Effect> {
        if !value.is_finite() {
            return Vec::new();
        }
        self.settings.reverb = value.clamp(0.0, 1.0);
        self.setting_effect()
    }

    /// The underlying key mapping.
    #[must_use]
    pub const fn mapping(&self) -> &KeyMapping {
        &self.mapping
    }

    /// Base-octave C (MIDI).
    #[must_use]
    pub fn base_midi(&self) -> u8 {
        self.mapping.base_midi()
    }

    /// Notes currently held (visually pressed at rest).
    #[must_use]
    pub fn held_notes(&self) -> Vec<MidiNote> {
        self.mapping.held_notes()
    }

    /// Handle a physical key press; returns effects for the audio glue.
    pub fn on_key_down(&mut self, key: PhysicalKey, now: Instant) -> Vec<Effect> {
        self.now = now;
        if key == PhysicalKey::Space {
            if self.pedal_down {
                return Vec::new();
            }
            self.pedal_down = true;
            return vec![Effect::Pedal(true)];
        }
        if let Some(shift) = key.octave_shift() {
            self.mapping.shift_octave(shift);
            return Vec::new();
        }
        let Some(note) = self.mapping.press(key) else {
            return Vec::new();
        };
        self.start_anim(note, true, now);
        vec![Effect::NoteOn(note)]
    }

    /// Handle a physical key release.
    pub fn on_key_up(&mut self, key: PhysicalKey, now: Instant) -> Vec<Effect> {
        self.now = now;
        if key == PhysicalKey::Space {
            if !self.pedal_down {
                return Vec::new();
            }
            self.pedal_down = false;
            return vec![Effect::Pedal(false)];
        }
        let Some(note) = self.mapping.release(key) else {
            return Vec::new();
        };
        self.start_anim(note, false, now);
        vec![Effect::NoteOff(note)]
    }

    /// Handle window blur: every held key damps and rises.
    pub fn on_blur(&mut self, now: Instant) -> Vec<Effect> {
        self.now = now;
        let mut effects: Vec<Effect> = Vec::new();
        if self.pedal_down {
            self.pedal_down = false;
            effects.push(Effect::Pedal(false));
        }
        self.pointer_down = false;
        self.mouse_note = None;
        let notes = self.mapping.release_all();
        for note in &notes {
            self.start_anim(*note, false, now);
        }
        if !notes.is_empty() {
            effects.push(Effect::ReleaseAll(notes));
        }
        effects
    }

    /// Shift the base octave (on-screen buttons), clamped by the mapping.
    pub fn shift_octave(&mut self, delta: i32) -> bool {
        self.mapping.shift_octave(delta)
    }

    fn start_anim(&mut self, note: MidiNote, pressing: bool, now: Instant) {
        self.anims.retain(|a| a.note != note);
        self.anims.push(Anim {
            note,
            pressing,
            started: now,
        });
    }

    /// Advance animations to `now`, pruning finished ones.
    pub fn on_tick(&mut self, now: Instant) {
        self.now = now;
        self.anims.retain(|a| !a.finished(now));
    }

    /// Whether any key is mid-animation (drives the tick subscription).
    #[must_use]
    pub fn is_animating(&self) -> bool {
        self.anims.iter().any(|a| !a.finished(self.now))
    }

    /// Current depression depth (0..=1) of a key.
    #[must_use]
    pub fn depression_for(&self, note: MidiNote) -> f32 {
        if let Some(anim) = self.anims.iter().find(|a| a.note == note) {
            return depression_progress(anim.elapsed_ms(self.now), anim.pressing);
        }
        if self.mapping.held_notes().contains(&note) {
            1.0
        } else {
            0.0
        }
    }

    fn glyph_for_note(&self, note: MidiNote) -> Option<&'static str> {
        PhysicalKey::ALL
            .iter()
            .find(|k| self.mapping.note_for(**k) == Some(note))
            .and_then(|k| k.glyph())
    }

    /// Octave chrome plus settings sliders and the label-mode button.
    pub fn chrome(&self) -> Element<'_, Message> {
        let base_name =
            MidiNote::new(self.base_midi()).map_or_else(|_| "?".to_string(), |n| n.name());
        let octave_row: Row<'_, Message> = Row::new()
            .spacing(8)
            .push(text(format!("Octave: base {base_name}")).size(15))
            .push(button(text("−").size(15)).on_press(Message::OctaveDown))
            .push(button(text("+").size(15)).on_press(Message::OctaveUp))
            .push(text("([ ] keys also shift, Space = pedal)").size(12))
            .push(
                button(text(format!("Labels: {}", self.labels.display_name())).size(13))
                    .on_press(Message::CycleLabels),
            );
        let s = self.settings;
        let settings_row: Row<'_, Message> = Row::new()
            .spacing(16)
            .push(slider_item(
                format!("Velocity {:.2}", s.velocity),
                slider(0.1..=1.0, s.velocity, Message::VelocityChanged)
                    .width(90)
                    .into(),
            ))
            .push(slider_item(
                format!("Volume {:.2}", s.master),
                slider(0.0..=1.0, s.master, Message::MasterChanged)
                    .width(90)
                    .into(),
            ))
            .push(slider_item(
                format!("Stretch {:+.1}¢", s.stretch_cents),
                slider(-10.0..=10.0, s.stretch_cents, Message::StretchChanged)
                    .width(90)
                    .into(),
            ))
            .push(slider_item(
                format!("Reverb {:.2}", s.reverb),
                slider(0.0..=1.0, s.reverb, Message::ReverbChanged)
                    .width(90)
                    .into(),
            ));
        Column::new()
            .spacing(6)
            .push(octave_row)
            .push(settings_row)
            .into()
    }

    /// The full piano keyboard, sized by a responsive wrapper.
    pub fn view(&self) -> Element<'_, Message> {
        responsive(move |size| self.piano_element(size.width, size.height)).into()
    }

    fn piano_element(&self, width: f32, height: f32) -> Element<'_, Message> {
        let (start, end) = visible_range(self.base_midi(), width);
        let layouts = key_layouts(start, end, width, height);
        let mut whites: Row<'_, Message> = Row::new().spacing(0);
        let mut stack: Stack<'_, Message> = Stack::new().width(Length::Fill).height(Length::Fill);
        for layout in &layouts {
            if !layout.is_black {
                whites = whites.push(self.white_key_element(layout));
            }
        }
        stack = stack.push(whites.width(Length::Fill).height(Length::Fill));
        for layout in &layouts {
            if layout.is_black {
                stack = stack.push(self.black_key_element(layout));
            }
        }
        stack.into()
    }

    fn label_size(key_width: f32) -> f32 {
        if key_width < 20.0 {
            8.0
        } else if key_width < 34.0 {
            10.0
        } else {
            13.0
        }
    }

    fn white_key_element(&self, layout: &KeyLayout) -> Element<'_, Message> {
        let dep = self.depression_for(layout.note);
        let bg = mix_color(
            Color::from_rgb(0.96, 0.94, 0.90),
            Color::from_rgb(0.72, 0.68, 0.60),
            dep,
        );
        let size = Self::label_size(layout.width);
        let mut labels = Column::new()
            .align_x(alignment::Horizontal::Center)
            .spacing(2);
        let ink = Color::from_rgb(0.16, 0.15, 0.18);
        let show = layout.width >= 16.0;
        for line in key_label_lines(
            self.labels,
            layout.note,
            self.glyph_for_note(layout.note),
            show,
        ) {
            labels = labels.push(text(line).size(size).color(ink));
        }
        let key = container(labels)
            .width(Length::Fill)
            .height(Length::Fill)
            .align_y(alignment::Vertical::Bottom)
            .padding(Padding {
                top: dep * 7.0,
                bottom: 5.0,
                right: 0.0,
                left: 0.0,
            })
            .style(move |_theme: &Theme| container::Style {
                background: Some(Background::Color(bg)),
                border: Border {
                    color: Color::from_rgb(0.25, 0.25, 0.28),
                    width: 1.0,
                    radius: 0.0.into(),
                },
                ..container::Style::default()
            });
        mouse_area(key)
            .on_press(Message::MouseDown(layout.note))
            .on_release(Message::MouseUp(layout.note))
            .on_enter(Message::MouseEnter(layout.note))
            .into()
    }

    fn black_key_element(&self, layout: &KeyLayout) -> Element<'_, Message> {
        let dep = self.depression_for(layout.note);
        let bg = mix_color(
            Color::from_rgb(0.09, 0.09, 0.11),
            Color::from_rgb(0.35, 0.32, 0.27),
            dep,
        );
        let mut labels = Column::new().align_x(alignment::Horizontal::Center);
        let show_black = layout.width >= 9.0;
        for line in key_label_lines(
            self.labels,
            layout.note,
            self.glyph_for_note(layout.note),
            show_black,
        ) {
            labels = labels.push(
                text(line)
                    .size(Self::label_size(layout.width))
                    .color(Color::WHITE),
            );
        }
        let key = container(labels)
            .width(Length::Fixed(layout.width))
            .height(Length::Fixed(layout.height))
            .align_y(alignment::Vertical::Bottom)
            .padding(Padding {
                top: 0.0,
                bottom: 6.0,
                right: 0.0,
                left: 0.0,
            })
            .style(move |_theme: &Theme| container::Style {
                background: Some(Background::Color(bg)),
                border: Border {
                    color: Color::from_rgb(0.0, 0.0, 0.0),
                    width: 1.0,
                    radius: 4.0.into(),
                },
                ..container::Style::default()
            });
        // Hit area must be exactly the black key box: a full-area
        // wrapper would make every black MouseArea span the piano and
        // fire enter events for all of them on any press.
        let key_row: Row<'_, Message> = Row::new()
            .height(Length::Fixed(layout.height))
            .push(
                Space::new()
                    .width(Length::Fixed(layout.x.max(0.0)))
                    .height(Length::Fixed(layout.height)),
            )
            .push(
                mouse_area(key)
                    .on_press(Message::MouseDown(layout.note))
                    .on_release(Message::MouseUp(layout.note))
                    .on_enter(Message::MouseEnter(layout.note)),
            );
        container(key_row)
            .width(Length::Fill)
            .height(Length::Fill)
            .padding(Padding {
                top: dep * 5.0,
                bottom: 0.0,
                right: 0.0,
                left: 0.0,
            })
            .into()
    }
}

fn slider_item<'a>(label: String, el: Element<'a, Message>) -> Element<'a, Message> {
    Column::new()
        .spacing(2)
        .push(text(label).size(11))
        .push(el)
        .into()
}

fn mix_color(a: Color, b: Color, t: f32) -> Color {
    let t = t.clamp(0.0, 1.0);
    Color::from_rgb(
        a.r + (b.r - a.r) * t,
        a.g + (b.g - a.g) * t,
        a.b + (b.b - a.b) * t,
    )
}

/// Keyboard + animation subscription for the piano view: key events
/// always; a 16 ms tick only while a key is animating (no idle repaint).
pub fn subscription(view: &PianoView) -> Subscription<Message> {
    let keys: Subscription<Message> = event::listen_with(|event, _status, _window| match event {
        iced::Event::Keyboard(keyboard::Event::KeyPressed {
            physical_key: keyboard::key::Physical::Code(code),
            repeat,
            ..
        }) => {
            if repeat {
                None
            } else {
                physical_key_from_code(code).map(Message::KeyDown)
            }
        }
        iced::Event::Keyboard(keyboard::Event::KeyReleased {
            physical_key: keyboard::key::Physical::Code(code),
            ..
        }) => physical_key_from_code(code).map(Message::KeyUp),
        iced::Event::Window(iced::window::Event::Unfocused) => Some(Message::Blurred),
        _ => None,
    });
    let pointer: Subscription<Message> =
        event::listen_with(|event, _status, _window| match event {
            iced::Event::Mouse(iced::mouse::Event::ButtonReleased(iced::mouse::Button::Left)) => {
                Some(Message::PointerReleased)
            }
            _ => None,
        });
    let mut subs: Vec<Subscription<Message>> = vec![keys, pointer];
    if view.is_animating() {
        let tick = iced::time::every(core::time::Duration::from_millis(16)).map(|_| Message::Tick);
        subs.push(tick);
    }
    Subscription::batch(subs)
}

#[cfg(test)]
mod tests {
    use super::{PianoView, depression_progress, key_layouts, visible_range};
    use iced::keyboard::key::Code;
    use iced::time::{Duration, Instant};
    use piano_core::{MidiNote, PhysicalKey};

    fn note(value: u8) -> MidiNote {
        match MidiNote::new(value) {
            Ok(n) => n,
            Err(_) => MidiNote::A4,
        }
    }

    fn later(start: Instant, millis: u64) -> Instant {
        match start.checked_add(Duration::from_millis(millis)) {
            Some(t) => t,
            None => start,
        }
    }

    #[test]
    fn full_range_layout_has_52_white_36_black_centered() {
        let layouts = key_layouts(21, 108, 1040.0, 300.0);
        let whites = layouts.iter().filter(|l| !l.is_black).count();
        let blacks = layouts.iter().filter(|l| l.is_black).count();
        assert_eq!(whites, 52);
        assert_eq!(blacks, 36);
        // Every black key is centered on a white boundary and on-canvas.
        let ww = 1040.0 / 52.0;
        for layout in &layouts {
            assert!(layout.x >= -1.0 && layout.x + layout.width <= 1041.0);
            if layout.is_black {
                let center = layout.x + layout.width / 2.0;
                let steps = center / ww;
                let frac = steps - steps.floor();
                assert!(
                    frac < 0.01 || frac > 0.99,
                    "black {} center {center} not on a boundary",
                    layout.note
                );
                assert!((layout.height - 300.0 * 0.62).abs() < 0.01);
            }
        }
        // First black (A#0) sits on the A0|B0 boundary at x=ww-bw/2.
        let first_black = layouts.iter().find(|l| l.is_black);
        assert!(first_black.is_some());
        if let Some(b) = first_black {
            assert_eq!(b.note, note(22));
            assert!((b.x + b.width / 2.0 - ww).abs() < 0.01);
        }
    }

    #[test]
    fn visible_range_switches_and_clamps() {
        assert_eq!(visible_range(60, 720.0), (21, 108));
        assert_eq!(visible_range(60, 1400.0), (21, 108));
        // Narrow: one octave below base, 36 semitones.
        assert_eq!(visible_range(60, 400.0), (48, 83));
        assert_eq!(visible_range(24, 400.0), (21, 56));
        assert_eq!(visible_range(84, 400.0), (72, 107));
    }

    #[test]
    fn depression_progress_timing() {
        assert!((depression_progress(0.0, true) - 0.0).abs() < 1e-6);
        assert!((depression_progress(20.0, true) - 0.5).abs() < 1e-6);
        assert!((depression_progress(40.0, true) - 1.0).abs() < 1e-6);
        assert!((depression_progress(400.0, true) - 1.0).abs() < 1e-6);
        assert!((depression_progress(0.0, false) - 1.0).abs() < 1e-6);
        assert!((depression_progress(50.0, false) - 0.5).abs() < 1e-6);
        assert!((depression_progress(100.0, false) - 0.0).abs() < 1e-6);
        assert!((depression_progress(-5.0, true) - 0.0).abs() < 1e-6);
        assert!((depression_progress(f64::NAN, true) - 0.0).abs() < 1e-6);
    }

    #[test]
    fn press_release_blur_drive_effects_and_animation() {
        let mut view = PianoView::new();
        let t0 = Instant::now();
        let effects = view.on_key_down(PhysicalKey::KeyA, t0);
        assert_eq!(effects.len(), 1);
        if let Some(piano_core_effect) = effects.first() {
            assert_eq!(format!("{piano_core_effect:?}"), "NoteOn(MidiNote(60))");
        }
        // Repeat press: no second effect.
        assert!(view.on_key_down(PhysicalKey::KeyA, t0).is_empty());
        // Mid-press animation is half depressed; then fully down & held.
        view.on_tick(later(t0, 20));
        assert!((view.depression_for(note(60)) - 0.5).abs() < 0.06);
        view.on_tick(later(t0, 60));
        assert!((view.depression_for(note(60)) - 1.0).abs() < 1e-6);
        assert!(!view.is_animating());
        // Release rises over ~100 ms.
        let t1 = later(t0, 100);
        let off = view.on_key_up(PhysicalKey::KeyA, t1);
        assert_eq!(off.len(), 1);
        view.on_tick(later(t1, 50));
        assert!((view.depression_for(note(60)) - 0.5).abs() < 0.06);
        view.on_tick(later(t1, 150));
        assert!((view.depression_for(note(60)) - 0.0).abs() < 1e-6);
        assert!(!view.is_animating());
        // Blur releases everything held.
        let t2 = later(t0, 1_000);
        assert_eq!(view.on_key_down(PhysicalKey::KeyS, t2).len(), 1);
        assert_eq!(view.on_key_down(PhysicalKey::KeyD, t2).len(), 1);
        let blur = view.on_blur(later(t2, 10));
        assert_eq!(blur.len(), 1);
        if let Some(effect) = blur.first() {
            assert!(format!("{effect:?}").starts_with("ReleaseAll"));
        }
        assert!(view.held_notes().is_empty());
    }

    #[test]
    fn glyphs_follow_octave_shift() {
        let mut view = PianoView::new();
        assert_eq!(view.glyph_for_note(note(60)), Some("A"));
        assert_eq!(view.glyph_for_note(note(61)), Some("W"));
        assert_eq!(view.glyph_for_note(note(77)), Some("'"));
        assert!(view.shift_octave(1));
        assert_eq!(view.glyph_for_note(note(72)), Some("A"));
        assert_eq!(view.glyph_for_note(note(60)), None);
    }

    #[test]
    fn code_conversion_matches_mapping_positions() {
        assert_eq!(
            super::physical_key_from_code(Code::Semicolon),
            Some(PhysicalKey::Semicolon)
        );
        assert_eq!(super::physical_key_from_code(Code::Digit3), None);
        let _ = PhysicalKey::KeyA;
    }

    fn dbg_first(effects: &[super::Effect]) -> String {
        effects
            .first()
            .map_or_else(|| "?".to_string(), |e| format!("{e:?}"))
    }

    #[test]
    fn mouse_click_and_drag_glissando() {
        let mut view = PianoView::new();
        let t0 = Instant::now();
        // Hover without press does nothing.
        assert!(view.mouse_enter(note(64), t0).is_empty());
        // Click C4.
        let on = view.mouse_down(note(60), t0);
        assert_eq!(on.len(), 1);
        assert!(dbg_first(&on).contains("60"));
        // Drag to E4: C4 off, E4 on.
        let drag = view.mouse_enter(note(64), later(t0, 100));
        assert_eq!(drag.len(), 2);
        // Release on E4 damps it.
        let off = view.mouse_up(note(64), later(t0, 200));
        assert_eq!(off.len(), 1);
        assert!(dbg_first(&off).contains("64"));
        // Drag-off release: press, move, global release damps current.
        assert_eq!(view.mouse_down(note(67), later(t0, 300)).len(), 1);
        assert_eq!(view.mouse_enter(note(69), later(t0, 350)).len(), 2);
        let global = view.pointer_released(later(t0, 400));
        assert_eq!(global.len(), 1);
        assert!(dbg_first(&global).contains("69"));
        // Re-entering after release (no press) does not retrigger.
        assert!(view.mouse_enter(note(71), later(t0, 450)).is_empty());
    }

    #[test]
    fn mouse_does_not_retrigger_keyboard_held_note() {
        let mut view = PianoView::new();
        let t0 = Instant::now();
        assert_eq!(view.on_key_down(PhysicalKey::KeyA, t0).len(), 1);
        // Mouse press on the same note: no duplicate NoteOn.
        assert!(view.mouse_down(note(60), later(t0, 10)).is_empty());
        // Mouse release must not damp the keyboard-held note.
        assert!(view.mouse_up(note(60), later(t0, 20)).is_empty());
        assert_eq!(view.on_key_up(PhysicalKey::KeyA, later(t0, 30)).len(), 1);
    }

    #[test]
    fn space_is_sustain_pedal() {
        let mut view = PianoView::new();
        let t0 = Instant::now();
        let down = view.on_key_down(PhysicalKey::Space, t0);
        assert_eq!(down.len(), 1);
        assert!(dbg_first(&down).contains("Pedal(true)"));
        assert!(view.pedal_down());
        // Repeat space: no duplicate effect.
        assert!(view.on_key_down(PhysicalKey::Space, t0).is_empty());
        // Note on/off under pedal still emits NoteOff (the engine
        // defers the actual damping while its pedal is down).
        assert_eq!(view.on_key_down(PhysicalKey::KeyA, t0).len(), 1);
        assert_eq!(view.on_key_up(PhysicalKey::KeyA, later(t0, 50)).len(), 1);
        let up = view.on_key_up(PhysicalKey::Space, later(t0, 100));
        assert_eq!(up.len(), 1);
        assert!(dbg_first(&up).contains("Pedal(false)"));
        assert!(!view.pedal_down());
        // Blur clears a held pedal.
        assert_eq!(view.on_key_down(PhysicalKey::Space, t0).len(), 1);
        let blur = view.on_blur(later(t0, 10));
        assert!(!blur.is_empty());
        assert!(dbg_first(&blur).contains("Pedal(false)"));
        assert!(!view.pedal_down());
    }

    #[test]
    fn label_modes_produce_expected_lines() {
        use super::{LabelMode, key_label_lines};
        // Both: C keys get name+glyph, others glyph only.
        assert_eq!(
            key_label_lines(LabelMode::Both, note(60), Some("A"), true),
            vec!["C4".to_string(), "A".to_string()]
        );
        assert_eq!(
            key_label_lines(LabelMode::Both, note(62), Some("S"), true),
            vec!["S".to_string()]
        );
        // Glyphs only.
        assert_eq!(
            key_label_lines(LabelMode::Glyphs, note(60), Some("A"), true),
            vec!["A".to_string()]
        );
        assert!(key_label_lines(LabelMode::Glyphs, note(48), None, true).is_empty());
        // Note names only (all keys named; C carries its octave).
        assert_eq!(
            key_label_lines(LabelMode::NoteNames, note(61), Some("W"), true),
            vec!["C#".to_string()]
        );
        assert_eq!(
            key_label_lines(LabelMode::NoteNames, note(72), None, true),
            vec!["C5".to_string()]
        );
        // Hidden when narrow.
        assert!(key_label_lines(LabelMode::Both, note(60), Some("A"), false).is_empty());
        // Cycling order.
        assert_eq!(LabelMode::Both.next(), LabelMode::Glyphs);
        assert_eq!(LabelMode::Glyphs.next(), LabelMode::NoteNames);
        assert_eq!(LabelMode::NoteNames.next(), LabelMode::Both);
    }

    #[test]
    fn settings_setters_clamp_and_emit() {
        let mut view = PianoView::new();
        let t0 = Instant::now();
        let _ = t0;
        let fx = view.set_velocity(1.5);
        assert_eq!(fx.len(), 1);
        assert!((view.settings().velocity - 1.0).abs() < 1e-6);
        assert!(view.set_velocity(f32::NAN).is_empty());
        let fx = view.set_stretch(-25.0);
        assert_eq!(fx.len(), 1);
        assert!((view.settings().stretch_cents + 10.0).abs() < 1e-6);
        let fx = view.set_master(-0.5);
        assert_eq!(fx.len(), 1);
        assert!(view.settings().master.abs() < 1e-6);
        let fx = view.set_reverb(0.25);
        assert_eq!(fx.len(), 1);
        assert!((view.settings().reverb - 0.25).abs() < 1e-6);
    }
}
