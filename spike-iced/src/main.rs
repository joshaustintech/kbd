//! Milestone 0 re-spike (stable toolchain): Iced 0.14 on wasm.
//! Proves: renders via Trunk in Chrome, keyboard subscription reports
//! *physical* key codes + repeat, window blur event, AudioContext
//! unlock from the key handler, text rendering (embedded Fira Sans).
//! Diagnostics go to a DOM overlay (`#spike-log`) for headless capture.

#![forbid(unsafe_code)]

use std::cell::RefCell;

use iced::event;
use iced::keyboard;
use iced::widget::{Column, column, container, text};
use iced::{Color, Element, Subscription, Theme};

#[derive(Debug, Default)]
struct Spike {
    held: Vec<String>,
    log: Vec<String>,
    audio_line: String,
}

#[derive(Debug, Clone)]
enum Message {
    KeyDown { physical: String, logical: String, repeat: bool },
    KeyUp { physical: String },
    Blurred,
}

impl Spike {
    fn push_log(&mut self, line: String) {
        self.log.push(line);
        const MAX: usize = 14;
        if self.log.len() > MAX {
            let drop = self.log.len() - MAX;
            self.log.drain(0..drop);
        }
    }
}

fn update(state: &mut Spike, message: Message) {
    match message {
        Message::KeyDown { physical, logical, repeat } => {
            let line = format!("ICE down physical={physical} logical={logical} repeat={repeat}");
            if !repeat && !state.held.iter().any(|k| k == &physical) {
                state.held.push(physical.clone());
            }
            state.push_log(line.clone());
            #[cfg(target_family = "wasm")]
            {
                dom_log(&line);
                state.audio_line = ensure_audio();
            }
        }
        Message::KeyUp { physical } => {
            let line = format!("ICE up   physical={physical}");
            state.held.retain(|k| k != &physical);
            state.push_log(line.clone());
            #[cfg(target_family = "wasm")]
            dom_log(&line);
        }
        Message::Blurred => {
            let n = state.held.len();
            state.held.clear();
            let line = format!("ICE window Unfocused: released {n} held key(s) (app-side)");
            state.push_log(line.clone());
            #[cfg(target_family = "wasm")]
            dom_log(&line);
        }
    }
}

fn subscription(_state: &Spike) -> Subscription<Message> {
    event::listen_with(|event, _status, _window| match event {
        iced::Event::Keyboard(keyboard::Event::KeyPressed {
            key,
            physical_key,
            repeat,
            ..
        }) => Some(Message::KeyDown {
            physical: format!("{physical_key:?}"),
            logical: format!("{key:?}"),
            repeat,
        }),
        iced::Event::Keyboard(keyboard::Event::KeyReleased { physical_key, .. }) => {
            Some(Message::KeyUp { physical: format!("{physical_key:?}") })
        }
        iced::Event::Window(iced::window::Event::Unfocused) => Some(Message::Blurred),
        _ => None,
    })
}

fn view(state: &Spike) -> Element<'_, Message> {
    let depressed = !state.held.is_empty();
    let label = if depressed {
        state.held.join(" + ")
    } else {
        "press a key".to_string()
    };
    let box_bg = if depressed {
        Color::from_rgb(0.22, 0.47, 0.29)
    } else {
        Color::from_rgb(0.14, 0.14, 0.18)
    };
    let mut log_col: Column<'_, Message> = column![];
    for line in &state.log {
        log_col = log_col.push(text(line.clone()).size(13));
    }
    column![
        text("kbd Milestone 0 re-spike — Iced 0.14 (stable)").size(24),
        text("Click the window if keys do not register. C4 label test: A4 = 440 Hz.").size(13),
        container(text(label).size(20))
            .width(320)
            .height(110)
            .center_x(320)
            .center_y(110)
            .style(move |_theme: &Theme| container::Style {
                background: Some(iced::Background::Color(box_bg)),
                ..container::Style::default()
            }),
        text(if state.audio_line.is_empty() {
            "audio: not yet unlocked (press a key)".to_string()
        } else {
            state.audio_line.clone()
        })
        .size(13),
        log_col,
    ]
    .spacing(12)
    .padding(16)
    .into()
}

pub fn main() -> iced::Result {
    iced::application(Spike::default, update, view)
        .theme(Theme::Dark)
        .subscription(subscription)
        .window_size(iced::Size::new(900.0, 640.0))
        .run()
}

// ---------------------------------------------------------------------------
// web-sys side (wasm only): DOM log + AudioContext unlock probe.
// ---------------------------------------------------------------------------

#[cfg(target_family = "wasm")]
fn dom_log(line: &str) {
    web_sys::console::log_1(&format!("[spike] {line}").into());
    let Some(window) = web_sys::window() else { return };
    let Some(doc) = window.document() else { return };
    let Some(el) = doc.get_element_by_id("spike-log") else { return };
    let prev = el.text_content().unwrap_or_default();
    let mut text = format!("{prev}\n{line}");
    const MAX_CHARS: usize = 6000;
    let count = text.chars().count();
    if count > MAX_CHARS {
        text = text.chars().skip(count - MAX_CHARS).collect();
    }
    el.set_text_content(Some(&text));
}

#[cfg(target_family = "wasm")]
thread_local! {
    static AUDIO_CTX: RefCell<Option<web_sys::AudioContext>> = const { RefCell::new(None) };
}

#[cfg(target_family = "wasm")]
fn ensure_audio() -> String {
    AUDIO_CTX.with(|slot| {
        let mut slot = slot.borrow_mut();
        if slot.is_none() {
            match web_sys::AudioContext::new() {
                Ok(ctx) => *slot = Some(ctx),
                Err(e) => {
                    let msg = format!(
                        "audio: AudioContext::new failed: {:?}",
                        e.as_string().unwrap_or_else(|| "unknown".into())
                    );
                    dom_log(&msg);
                    return msg;
                }
            }
        }
        let Some(ctx) = slot.as_ref() else {
            return "audio: unavailable".into();
        };
        let sr = ctx.sample_rate();
        let state_before = match ctx.state() {
            web_sys::AudioContextState::Running => "running",
            web_sys::AudioContextState::Suspended => "suspended",
            web_sys::AudioContextState::Closed => "closed",
            _ => "other",
        };
        let line = format!("audio: sample_rate={sr} state_before_resume={state_before}");
        match ctx.resume() {
            Ok(promise) => {
                wasm_bindgen_futures::spawn_local(async move {
                    let _ = wasm_bindgen_futures::JsFuture::from(promise).await;
                    AUDIO_CTX.with(|slot| {
                        if let Some(ctx) = slot.borrow().as_ref() {
                            let st = match ctx.state() {
                                web_sys::AudioContextState::Running => "running",
                                web_sys::AudioContextState::Suspended => "suspended",
                                web_sys::AudioContextState::Closed => "closed",
                                _ => "other",
                            };
                            dom_log(&format!(
                                "audio: after resume() state={st} sample_rate={}",
                                ctx.sample_rate()
                            ));
                            beep(ctx);
                        }
                    });
                });
            }
            Err(e) => {
                let msg = format!(
                    "audio: resume() failed: {:?}",
                    e.as_string().unwrap_or_else(|| "unknown".into())
                );
                dom_log(&msg);
                return format!("{line}; {msg}");
            }
        }
        line
    })
}

#[cfg(target_family = "wasm")]
fn beep(ctx: &web_sys::AudioContext) {
    use wasm_bindgen::JsValue;
    let _ = (|| -> Result<(), JsValue> {
        let osc = ctx.create_oscillator()?;
        osc.frequency().set_value(440.0);
        let gain = ctx.create_gain()?;
        gain.gain().set_value(0.12);
        osc.connect_with_audio_node(&gain)?;
        gain.connect_with_audio_node(&ctx.destination())?;
        osc.start()?;
        osc.stop_with_when(ctx.current_time() + 0.35)?;
        dom_log("audio: played 440 Hz beep (osc -> gain -> destination)");
        Ok(())
    })();
}
