//! Milestone 0 re-spike (stable toolchain): Sauron 0.70 on wasm.
//! Proves: renders via Trunk in Chrome, on_keydown/on_keyup handlers see
//! `KeyboardEvent.code` (physical position) + repeat, blur handling via
//! web-sys window listener, AudioContext unlock from the key handler,
//! DOM text rendering. Diagnostics mirror the Iced spike for comparison.

#![forbid(unsafe_code)]

use std::cell::RefCell;

use sauron::html::attributes::{attr, class, id, tabindex};
use sauron::html::events::{on_keydown, on_keyup, on_mount};
use sauron::html::{div, text};
use sauron::{Application, Cmd, Node, Program};

#[derive(Default)]
struct Spike {
    held: Vec<String>,
    log: Vec<String>,
    audio_line: String,
}

enum Msg {
    KeyDown { code: String, key: String, repeat: bool },
    KeyUp { code: String },
    Mounted,
    WindowBlur,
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

impl Application for Spike {
    type MSG = Msg;

    fn view(&self) -> Node<Msg> {
        let depressed = !self.held.is_empty();
        let label = if depressed {
            self.held.join(" + ")
        } else {
            "press a key".to_string()
        };
        let box_style = if depressed {
            "width:320px;height:110px;border-radius:8px;background:#38784a;color:#14141c;\
             display:flex;align-items:center;justify-content:center;font-size:22px;\
             margin-top:6px"
        } else {
            "width:320px;height:110px;border-radius:8px;background:#23232e;color:#f9e2af;\
             display:flex;align-items:center;justify-content:center;font-size:22px"
        };
        let mut log_children: Vec<Node<Msg>> = Vec::new();
        for line in &self.log {
            log_children.push(div([], [text(line.clone())]));
        }
        div(
            [
                id("spike-root"),
                class("spike-root"),
                tabindex(0),
                attr("data-spike-root", "1"),
                attr(
                    "style",
                    "font-family:system-ui,sans-serif;background:#14141c;color:#e8e8f0;\
                     min-height:100vh;padding:16px;box-sizing:border-box;outline:none",
                ),
                on_keydown(|ev| {
                    ev.prevent_default();
                    Msg::KeyDown {
                        code: ev.code(),
                        key: ev.key(),
                        repeat: ev.repeat(),
                    }
                }),
                on_keyup(|ev| {
                    ev.prevent_default();
                    Msg::KeyUp { code: ev.code() }
                }),
                on_mount(|_| Msg::Mounted),
            ],
            [
                div([], [text("kbd Milestone 0 re-spike — Sauron 0.70 (stable)")]),
                div([], [text("Click the window if keys do not register. C4 label test: A4 = 440 Hz.")]),
                div([attr("style", box_style)], [text(label)]),
                div(
                    [attr("style", "color:#f9e2af;margin-top:12px")],
                    [text(if self.audio_line.is_empty() {
                        "audio: not yet unlocked (press a key)".to_string()
                    } else {
                        self.audio_line.clone()
                    })],
                ),
                div([attr("style", "margin-top:12px")], log_children),
            ],
        )
    }

    fn update(&mut self, msg: Msg) -> Cmd<Msg> {
        match msg {
            Msg::KeyDown { code, key, repeat } => {
                let line =
                    format!("SAU down code={code} key={key} repeat={repeat}");
                if !repeat && !self.held.iter().any(|k| k == &code) {
                    self.held.push(code.clone());
                }
                self.push_log(line.clone());
                dom_log(&line);
                self.audio_line = ensure_audio();
            }
            Msg::KeyUp { code } => {
                let line = format!("SAU up   code={code}");
                self.held.retain(|k| k != &code);
                self.push_log(line.clone());
                dom_log(&line);
            }
            Msg::Mounted => {
                focus_root();
                install_blur_listener();
                let line = "SAU mounted: root focused, window blur listener installed".to_string();
                self.push_log(line.clone());
                dom_log(&line);
            }
            Msg::WindowBlur => {
                let n = self.held.len();
                self.held.clear();
                let line = format!("SAU window blur: released {n} held key(s) (app-side)");
                self.push_log(line.clone());
                dom_log(&line);
            }
        }
        Cmd::none()
    }
}

thread_local! {
    /// The mounted program, kept so out-of-band DOM listeners (window
    /// blur) can dispatch messages into `update` via `Program::dispatch`.
    /// Single-threaded wasm: `RefCell` borrowing is sound and safe-only.
    static PROGRAM: RefCell<Option<std::mem::ManuallyDrop<Program<Spike>>>> =
        const { RefCell::new(None) };
}

#[wasm_bindgen::prelude::wasm_bindgen(start)]
pub fn start() {
    console_error_panic_hook::set_once();
    let program = Program::mount_to_body(Spike::default());
    PROGRAM.with(|slot| *slot.borrow_mut() = Some(program));
}

fn main() {}

// ---------------------------------------------------------------------------
// web-sys side (wasm only): focus, blur listener, DOM log, audio probe.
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

#[cfg(not(target_family = "wasm"))]
fn dom_log(_line: &str) {}

#[cfg(target_family = "wasm")]
fn focus_root() {
    use wasm_bindgen::JsCast;
    let Some(doc) = web_sys::window().and_then(|w| w.document()) else { return };
    if let Some(el) = doc.query_selector("[data-spike-root]").ok().flatten() {
        if let Ok(html_el) = el.dyn_into::<web_sys::HtmlElement>() {
            let _ = html_el.focus();
            dom_log("SAU focus_root: root div focused");
        }
    }
}

#[cfg(not(target_family = "wasm"))]
fn focus_root() {}

// Sauron has no built-in window-blur subscription, so the blur listener
// dispatches `Msg::WindowBlur` through the thread-local Program handle
// (Program::dispatch). No synthetic keyup is ever produced by the
// framework; release-all on blur is app responsibility either way.
#[cfg(target_family = "wasm")]
thread_local! {
    static BLUR_CLOSURE: RefCell<Option<wasm_bindgen::closure::Closure<dyn FnMut(wasm_bindgen::JsValue)>>> =
        const { RefCell::new(None) };
}

#[cfg(target_family = "wasm")]
fn install_blur_listener() {
    use wasm_bindgen::{JsCast, closure::Closure};
    let closure = Closure::wrap(Box::new(move |_event: wasm_bindgen::JsValue| {
        dom_log("SAU web-sys window blur observed (no synthetic keyup from framework)");
        PROGRAM.with(|slot| {
            if let Some(program) = slot.borrow_mut().as_mut() {
                program.dispatch(Msg::WindowBlur);
            }
        });
    }) as Box<dyn FnMut(wasm_bindgen::JsValue)>);
    if let Some(window) = web_sys::window() {
        let _ = window.add_event_listener_with_callback("blur", closure.as_ref().unchecked_ref());
    }
    BLUR_CLOSURE.with(|slot| *slot.borrow_mut() = Some(closure));
}

#[cfg(not(target_family = "wasm"))]
fn install_blur_listener() {}

#[cfg(target_family = "wasm")]
thread_local! {
    static AUDIO_CTX: RefCell<Option<web_sys::AudioContext>> = const { RefCell::new(None) };
}

#[cfg(not(target_family = "wasm"))]
fn ensure_audio() -> String {
    "audio: unavailable (non-wasm)".into()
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
