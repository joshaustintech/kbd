//! Milestone 0 spike: prove GPUI-web + Trunk, key-event fidelity, and
//! AudioContext unlock in a real browser. Throwaway diagnostics app:
//! GPUI `on_key_down`/`on_key_up` state is rendered in the window, and a
//! parallel `web-sys` window listener logs `KeyboardEvent.code` (physical
//! position) to a DOM element so headless-browser runs can be captured
//! with `--dump-dom`.

#![forbid(unsafe_code)]

use std::borrow::Cow;
use std::cell::RefCell;

use gpui::prelude::*;
use gpui::{
    App, Bounds, Context, FocusHandle, Focusable, KeyDownEvent, KeyUpEvent, Window, WindowBounds,
    WindowOptions, div, px, rgb, size,
};

const BG: u32 = 0x14141c;
const PANEL: u32 = 0x23232e;
const TEXT: u32 = 0xe8e8f0;
const DIM: u32 = 0x9a9ab0;
const ACCENT: u32 = 0xf9e2af;
const PRESSED: u32 = 0x38784a;

struct Spike {
    focus_handle: FocusHandle,
    /// Keys currently held, per GPUI events only.
    held: Vec<String>,
    log: Vec<String>,
    audio_line: String,
}

impl Spike {
    fn new(cx: &mut Context<Self>) -> Self {
        Self {
            focus_handle: cx.focus_handle(),
            held: Vec::new(),
            log: Vec::new(),
            audio_line: "audio: not yet unlocked (press a key)".into(),
        }
    }

    fn push_log(&mut self, line: String) {
        self.log.push(line);
        const MAX: usize = 14;
        if self.log.len() > MAX {
            let drop = self.log.len() - MAX;
            self.log.drain(0..drop);
        }
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let ks = &event.keystroke;
        let line = format!(
            "GPUI down key={} char={:?} is_held={} shift={} ctrl={} alt={} platform={}",
            ks.key,
            ks.key_char,
            event.is_held,
            ks.modifiers.shift,
            ks.modifiers.control,
            ks.modifiers.alt,
            ks.modifiers.platform,
        );
        if !event.is_held && !self.held.iter().any(|k| k == &ks.key) {
            self.held.push(ks.key.clone());
        }
        self.push_log(line.clone());
        #[cfg(target_family = "wasm")]
        {
            dom_log(&line);
            self.audio_line = ensure_audio();
        }
        cx.notify();
    }

    fn on_key_up(&mut self, event: &KeyUpEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let ks = &event.keystroke;
        let line = format!(
            "GPUI up   key={} char={:?}",
            ks.key, ks.key_char
        );
        self.held.retain(|k| k != &ks.key);
        self.push_log(line.clone());
        #[cfg(target_family = "wasm")]
        dom_log(&line);
        cx.notify();
    }
}

impl Focusable for Spike {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for Spike {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let depressed = !self.held.is_empty();
        let key_label = if depressed {
            self.held.join(" + ")
        } else {
            "press a key".to_string()
        };
        let mut log_col = div().flex().flex_col().gap_1();
        for line in &self.log {
            log_col = log_col.child(
                div()
                    .text_sm()
                    .text_color(rgb(TEXT))
                    .child(line.clone()),
            );
        }
        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(rgb(BG))
            .p_4()
            .gap_3()
            .track_focus(&self.focus_handle(cx))
            .on_key_down(cx.listener(Self::on_key_down))
            .on_key_up(cx.listener(Self::on_key_up))
            .child(
                div()
                    .text_xl()
                    .text_color(rgb(TEXT))
                    .child("kbd Milestone 0 spike — GPUI web"),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(rgb(DIM))
                    .child("Click the window if keys do not register. Font: embedded IBM Plex Sans (OFL). C4 label test: A4 = 440 Hz."),
            )
            .child(
                div()
                    .id("spike-key-box")
                    .w(px(320.))
                    .h(px(110.))
                    .rounded_md()
                    .bg(rgb(if depressed { PRESSED } else { PANEL }))
                    .mt(if depressed { px(6.) } else { px(0.) })
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .text_xl()
                            .text_color(rgb(if depressed { BG } else { ACCENT }))
                            .child(key_label),
                    ),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(rgb(ACCENT))
                    .child(self.audio_line.clone()),
            )
            .child(log_col)
    }
}

// ---------------------------------------------------------------------------
// web-sys side: DOM log, AudioContext unlock, physical-code listener.
// ---------------------------------------------------------------------------

#[cfg(target_family = "wasm")]
fn dom_log(line: &str) {
    web_sys::console::log_1(&format!("[spike] {line}").into());
    let Some(window) = web_sys::window() else { return };
    let Some(doc) = window.document() else { return };
    let Some(el) = doc.get_element_by_id("spike-log") else {
        return;
    };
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
    static LISTENERS: RefCell<Vec<wasm_bindgen::closure::Closure<dyn FnMut(wasm_bindgen::JsValue)>>> =
        const { RefCell::new(Vec::new()) };
}

/// Lazily create + resume the AudioContext (must be called from a user
/// gesture handler in a real browser). Returns a diagnostic line and
/// appends the post-resume state to the DOM log asynchronously.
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

#[cfg(target_family = "wasm")]
fn install_web_sys_listeners() {
    use wasm_bindgen::{JsCast, closure::Closure};
    let Some(window) = web_sys::window() else { return };
    // Bubble-phase window listeners: receive events targeted at GPUI's
    // hidden IME-mirror input too, since they bubble to window.
    for (kind, name) in [("keydown", "down"), ("keyup", "up")] {
        let is_down = kind == "keydown";
        let closure = Closure::wrap(Box::new(move |event: wasm_bindgen::JsValue| {
            let ev: web_sys::KeyboardEvent = event.unchecked_into();
            let line = format!(
                "WEB-SYS {name} code={} key={} repeat={} location={}",
                ev.code(),
                ev.key(),
                ev.repeat(),
                ev.location()
            );
            dom_log(&line);
            if is_down {
                let audio = ensure_audio();
                dom_log(&format!("WEB-SYS -> {audio}"));
                // Piano-mapped codes must not trigger browser defaults
                // (scroll on Space, quick-find, etc.).
                let code = ev.code();
                if code.starts_with("Key") || code.starts_with("Digit") || code.starts_with("Bracket") {
                    ev.prevent_default();
                }
            } else {
                let code = ev.code();
                if code.starts_with("Key") || code.starts_with("Digit") || code.starts_with("Bracket") {
                    ev.prevent_default();
                }
            }
        }) as Box<dyn FnMut(wasm_bindgen::JsValue)>);
        let _ = window.add_event_listener_with_callback(kind, closure.as_ref().unchecked_ref());
        LISTENERS.with(|ls| ls.borrow_mut().push(closure));
    }
    for kind in ["blur", "visibilitychange"] {
        let is_blur = kind == "blur";
        let closure = Closure::wrap(Box::new(move |_event: wasm_bindgen::JsValue| {
            if is_blur {
                dom_log("WEB-SYS blur on window (GPUI register_blur only refreshes active status; no synthetic keyup)");
            } else if let Some(doc) = web_sys::window().and_then(|w| w.document()) {
                dom_log(&format!("WEB-SYS visibilitychange hidden={}", doc.hidden()));
            }
        }) as Box<dyn FnMut(wasm_bindgen::JsValue)>);
        // blur is a window event; visibilitychange lives on Document.
        if is_blur {
            let _ = window.add_event_listener_with_callback(kind, closure.as_ref().unchecked_ref());
        } else if let Some(doc) = window.document() {
            let _ = doc.add_event_listener_with_callback(kind, closure.as_ref().unchecked_ref());
        }
        LISTENERS.with(|ls| ls.borrow_mut().push(closure));
    }
}

#[cfg(target_family = "wasm")]
fn requested_backend() -> gpui_platform_web::WebBackendPreference {
    use gpui_platform_web::WebBackendPreference;
    let search = web_sys::window()
        .and_then(|w| w.location().search().ok())
        .unwrap_or_default();
    let params: Vec<&str> = search.trim_start_matches('?').split('&').collect();
    if params.iter().any(|p| *p == "backend=webgpu") {
        WebBackendPreference::WebGpu
    } else if params.iter().any(|p| *p == "backend=webgl") {
        WebBackendPreference::WebGl
    } else {
        WebBackendPreference::Auto
    }
}

#[cfg(target_family = "wasm")]
fn want_font() -> bool {
    let search = web_sys::window()
        .and_then(|w| w.location().search().ok())
        .unwrap_or_default();
    !search.trim_start_matches('?').split('&').any(|p| p == "nofont=1")
}

#[cfg(target_family = "wasm")]
thread_local! {
    static APPLICATION: RefCell<Option<gpui::ApplicationHandle>> = const { RefCell::new(None) };
}

#[cfg(target_family = "wasm")]
fn main() {
    use std::rc::Rc;
    gpui_platform::web_init();
    install_web_sys_listeners();
    let backend = requested_backend();
    // Single-threaded: allow_multi_threading=false (same construction as
    // gpui_platform::single_threaded_web(), with explicit backend choice).
    let platform = Rc::new(gpui_platform_web::WebPlatform::new_with_backend(false, backend));
    let handle = gpui::Application::with_platform(platform).run_embedded(|cx: &mut App| {
        if want_font() {
            if let Err(error) = cx.text_system().add_fonts(vec![Cow::Borrowed(include_bytes!(
                "../assets/IBMPlexSans-Regular.ttf"
            ))]) {
                web_sys::console::error_1(&format!("failed to load embedded font: {error:#}").into());
                dom_log("font: add_fonts FAILED (see console)");
                return;
            }
            dom_log("font: embedded IBM Plex Sans added via add_fonts");
        } else {
            dom_log("font: SKIPPED via ?nofont=1");
        }
        let bounds = Bounds::centered(None, size(px(760.), px(540.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |window, cx| {
                let view = cx.new(Spike::new);
                view.read(cx).focus_handle(cx).focus(window, cx);
                view
            },
        )
        .detach_and_log_err(cx);
        cx.activate(true);
        dom_log("gpui: window opened, root view focused");
    });
    APPLICATION.with(|cell| *cell.borrow_mut() = Some(handle));
}

#[cfg(not(target_family = "wasm"))]
fn main() {
    eprintln!("kbd-spike-m0 is a wasm-only spike; build with --target wasm32-unknown-unknown and serve via Trunk");
}
