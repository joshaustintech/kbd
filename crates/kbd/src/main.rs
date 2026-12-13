#![forbid(unsafe_code)]
//! `kbd` binary: a single Iced `main` for wasm (via Trunk) and native.
//! The `PianoView` (piano-ui) owns key state, mapping, and animation;
//! this glue forwards its effects to the web-audio engine and composes
//! the title/status chrome around the keyboard.

use iced::time::Instant;
use iced::widget::{column, container, text};
use iced::{Color, Element, Length, Theme};
use piano_audio_web::AudioEngine;
use piano_core::MidiNote;
use piano_ui::{Effect, PianoView};

#[derive(Debug)]
struct App {
    view: PianoView,
    engine: AudioEngine,
    error: Option<String>,
}

impl Default for App {
    fn default() -> Self {
        Self {
            view: PianoView::new(),
            engine: AudioEngine::new(),
            error: None,
        }
    }
}

impl App {
    fn status_line(&self) -> String {
        let sr = self
            .engine
            .sample_rate()
            .map_or_else(|| "n/a".to_string(), |v| v.to_string());
        format!(
            "audio unlocked={} sr={} state={} active={} osc_started={} osc_ended={} base={} pedal={}",
            self.engine.is_unlocked(),
            sr,
            self.engine.context_state_name().unwrap_or("none"),
            self.engine.active_voice_count(),
            self.engine.oscillators_started(),
            self.engine.oscillators_ended(),
            MidiNote::new(self.view.base_midi()).map_or_else(|_| "?".to_string(), |n| n.name()),
            self.view.pedal_down(),
        )
    }

    fn dom(&self, line: &str) {
        #[cfg(target_family = "wasm")]
        dom_log(line);
        let _ = line;
    }

    fn apply(&mut self, effect: Effect) {
        match effect {
            Effect::NoteOn(note) => match self.engine.note_on(note) {
                Ok(stolen) => {
                    self.error = None;
                    self.dom(&format!(
                        "down -> {note} stolen={stolen:?} | {}",
                        self.status_line()
                    ));
                }
                Err(err) => {
                    self.error = Some(err.to_string());
                    self.dom(&format!("down -> {note} AUDIO ERROR {err}"));
                }
            },
            Effect::NoteOff(note) => match self.engine.note_off(note) {
                Ok(()) => {
                    self.dom(&format!("up -> {note} | {}", self.status_line()));
                }
                Err(err) => {
                    self.error = Some(err.to_string());
                    self.dom(&format!("up -> {note} AUDIO ERROR {err}"));
                }
            },
            Effect::Pedal(down) => match self.engine.set_pedal(down) {
                Ok(released) => {
                    self.dom(&format!(
                        "pedal={down} released={} | {}",
                        released.len(),
                        self.status_line()
                    ));
                }
                Err(err) => {
                    self.error = Some(err.to_string());
                    self.dom(&format!("pedal={down} AUDIO ERROR {err}"));
                }
            },
            Effect::Settings(settings) => {
                let mut failure: Option<String> = None;
                if let Err(err) = self.engine.set_velocity(f64::from(settings.velocity)) {
                    failure = Some(err.to_string());
                }
                if let Err(err) = self.engine.set_master_gain(f64::from(settings.master)) {
                    failure = Some(err.to_string());
                }
                if let Err(err) = self.engine.set_stretch(f64::from(settings.stretch_cents)) {
                    failure = Some(err.to_string());
                }
                if let Err(err) = self.engine.set_reverb_mix(f64::from(settings.reverb)) {
                    failure = Some(err.to_string());
                }
                match failure {
                    Some(msg) => {
                        self.error = Some(msg.clone());
                        self.dom(&format!("settings AUDIO ERROR {msg}"));
                    }
                    None => {
                        self.error = None;
                        self.dom(&format!(
                            "settings vel={} vol={} stretch={} rev={}",
                            settings.velocity,
                            settings.master,
                            settings.stretch_cents,
                            settings.reverb
                        ));
                    }
                }
            }
            Effect::ReleaseAll(_) => match self.engine.release_all() {
                Ok(released) => {
                    self.dom(&format!(
                        "blur: released={} | {}",
                        released.len(),
                        self.status_line()
                    ));
                }
                Err(err) => {
                    self.error = Some(err.to_string());
                    self.dom(&format!("blur AUDIO ERROR {err}"));
                }
            },
        }
    }
}

fn update(app: &mut App, message: piano_ui::Message) {
    use piano_ui::Message;
    let now = Instant::now();
    match message {
        Message::KeyDown(key) => {
            // First-gesture audio unlock (any key, mapped or not).
            match app.engine.unlock() {
                Ok(()) => {}
                Err(err) => app.error = Some(err.to_string()),
            }
            for effect in app.view.on_key_down(key, now) {
                app.apply(effect);
            }
        }
        Message::KeyUp(key) => {
            for effect in app.view.on_key_up(key, now) {
                app.apply(effect);
            }
        }
        Message::Blurred => {
            let effects = app.view.on_blur(now);
            if effects.is_empty()
                && let Err(err) = app.engine.release_all()
            {
                app.error = Some(err.to_string());
            }
            for effect in effects {
                app.apply(effect);
            }
        }
        Message::OctaveDown => {
            app.view.shift_octave(-1);
            app.dom(&format!("octave down | {}", app.status_line()));
        }
        Message::OctaveUp => {
            app.view.shift_octave(1);
            app.dom(&format!("octave up | {}", app.status_line()));
        }
        Message::MouseDown(note) => {
            match app.engine.unlock() {
                Ok(()) => {}
                Err(err) => app.error = Some(err.to_string()),
            }
            for effect in app.view.mouse_down(note, now) {
                app.apply(effect);
            }
        }
        Message::MouseUp(note) => {
            for effect in app.view.mouse_up(note, now) {
                app.apply(effect);
            }
        }
        Message::MouseEnter(note) => {
            for effect in app.view.mouse_enter(note, now) {
                app.apply(effect);
            }
        }
        Message::PointerReleased => {
            for effect in app.view.pointer_released(now) {
                app.apply(effect);
            }
        }
        Message::CycleLabels => {
            app.view.cycle_labels();
            app.dom(&format!(
                "labels={} | {}",
                app.view.label_mode().display_name(),
                app.status_line()
            ));
        }
        Message::VelocityChanged(value) => {
            for effect in app.view.set_velocity(value) {
                app.apply(effect);
            }
        }
        Message::MasterChanged(value) => {
            for effect in app.view.set_master(value) {
                app.apply(effect);
            }
        }
        Message::StretchChanged(value) => {
            for effect in app.view.set_stretch(value) {
                app.apply(effect);
            }
        }
        Message::ReverbChanged(value) => {
            for effect in app.view.set_reverb(value) {
                app.apply(effect);
            }
        }
        Message::Tick => {
            app.view.on_tick(Instant::now());
            if let Err(err) = app.engine.tick() {
                app.error = Some(err.to_string());
            }
        }
    }
}

fn subscription(app: &App) -> iced::Subscription<piano_ui::Message> {
    piano_ui::subscription(&app.view)
}

fn view(app: &App) -> Element<'_, piano_ui::Message> {
    let mut col = column![
        text("kbd — player piano").size(22),
        text("Home row = whites, W E · T Y U · O P = blacks, [ ] octave. Press any key to enable sound.").size(13),
        text(app.status_line()).size(12),
    ]
    .spacing(8)
    .padding(12);
    if let Some(err) = &app.error {
        col = col.push(
            text(format!("audio unavailable: {err}"))
                .size(14)
                .color(Color::from_rgb(1.0, 0.45, 0.4)),
        );
    } else if !app.engine.is_unlocked() {
        col = col.push(text("press any key to enable sound").size(14));
    }
    col = col.push(app.view.chrome());
    col = col.push(
        container(app.view.view())
            .width(Length::Fill)
            .height(Length::Fill),
    );
    col.into()
}

pub fn main() -> iced::Result {
    #[cfg(target_family = "wasm")]
    console_error_panic_hook::set_once();
    iced::application(App::default, update, view)
        .theme(Theme::Dark)
        .subscription(subscription)
        .window_size(iced::Size::new(1100.0, 750.0))
        .run()
}

#[cfg(target_family = "wasm")]
fn dom_log(line: &str) {
    let Some(window) = web_sys::window() else {
        return;
    };
    let Some(doc) = window.document() else { return };
    let Some(el) = doc.get_element_by_id("m4-log") else {
        return;
    };
    let prev = el.text_content().unwrap_or_default();
    let mut text = format!("{prev}\n{line}");
    const MAX_CHARS: usize = 8000;
    let count = text.chars().count();
    if count > MAX_CHARS {
        text = text.chars().skip(count.saturating_sub(MAX_CHARS)).collect();
    }
    el.set_text_content(Some(&text));
}
