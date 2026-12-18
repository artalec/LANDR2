//! Инъекция ввода на принимающей стороне.
//!
//! Все события применяются в отдельном потоке: во-первых, системные вызовы
//! не блокируют tokio-рантайм, во-вторых, объект `Enigo` не обязан быть Send.

use std::sync::mpsc::{sync_channel, Receiver, SyncSender};
use std::thread;

use log::debug;

use crate::protocol::InputEvent;

/// Дешёвая обёртка: `send` не блокирует вызывающий поток.
#[derive(Clone)]
pub struct Injector {
    tx: SyncSender<InputEvent>,
}

impl Injector {
    /// `screen` — размер экрана в пикселях (как его видит захват),
    /// `input_scale` — поправка на HiDPI (0.5 при масштабе 200%, как у Retina).
    pub fn spawn(screen: (u32, u32), input_scale: f32) -> Self {
        let (tx, rx) = sync_channel::<InputEvent>(64);
        thread::Builder::new()
            .name("input-injector".into())
            .spawn(move || run(rx, screen, input_scale))
            .ok();
        Self { tx }
    }

    /// Отправить событие на исполнение. Никогда не блокирует.
    pub fn send(&self, ev: InputEvent) {
        if self.tx.try_send(ev).is_err() {
            debug!("injector thread is gone");
        }
    }
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
fn run(rx: Receiver<InputEvent>, screen: (u32, u32), input_scale: f32) {
    use enigo::{Enigo, Settings};
    let sw = (screen.0 as f32 * input_scale).max(1.0);
    let sh = (screen.1 as f32 * input_scale).max(1.0);
    let mut enigo: Option<Enigo> = None;
    while let Ok(ev) = rx.recv() {
        if enigo.is_none() {
            match Enigo::new(&Settings::default()) {
                Ok(e) => enigo = Some(e),
                Err(e) => {
                    log::warn!("cannot init input backend: {e:?}");
                    continue;
                }
            }
        }
        if let Some(e) = enigo.as_mut() {
            if let Err(err) = apply(e, &ev, sw, sh) {
                debug!("input event failed: {err}");
            }
        }
    }
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn run(rx: Receiver<InputEvent>, _screen: (u32, u32), _input_scale: f32) {
    while rx.recv().is_ok() {}
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
fn ok<E: std::fmt::Debug>(r: Result<(), E>) -> anyhow::Result<()> {
    r.map_err(|e| anyhow::anyhow!("{e:?}"))
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
fn apply(enigo: &mut enigo::Enigo, ev: &InputEvent, sw: f32, sh: f32) -> anyhow::Result<()> {
    use crate::protocol::MouseButton;
    use enigo::{Axis, Button, Coordinate, Direction, Keyboard, Mouse};

    match ev {
        InputEvent::PointerMove { x, y } => {
            let px = (x.clamp(0.0, 1.0) * (sw - 1.)).round() as i32;
            let py = (y.clamp(0.0, 1.0) * (sh - 1.)).round() as i32;
            ok(enigo.move_mouse(px, py, Coordinate::Abs))?;
        }
        InputEvent::Button { button, pressed } => {
            let b = match button {
                MouseButton::Left => Button::Left,
                MouseButton::Right => Button::Right,
                MouseButton::Middle => Button::Middle,
            };
            let d = if *pressed {
                Direction::Press
            } else {
                Direction::Release
            };
            ok(enigo.button(b, d))?;
        }
        InputEvent::Wheel { dx, dy } => {
            if *dy != 0 {
                ok(enigo.scroll(*dy, Axis::Vertical))?;
            }
            if *dx != 0 {
                ok(enigo.scroll(*dx, Axis::Horizontal))?;
            }
        }
        InputEvent::Text(text) => {
            if !text.is_empty() {
                ok(enigo.text(text))?;
            }
        }
        InputEvent::Key { key, pressed, mods } => {
            if !*pressed {
                // Отпускание: снимаем модификаторы, чтобы ничего не «залипло».
                for m in mods_to_keys(*mods) {
                    let _ = enigo.key(m, Direction::Release);
                }
                return Ok(());
            }
            let Some(k) = map_key(*key) else {
                return Ok(());
            };
            let held = mods_to_keys(*mods);
            for m in held.iter() {
                ok(enigo.key(*m, Direction::Press))?;
            }
            ok(enigo.key(k, Direction::Click))?;
            for m in held.iter().rev() {
                ok(enigo.key(*m, Direction::Release))?;
            }
        }
    }
    Ok(())
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
fn mods_to_keys(mods: crate::protocol::Mods) -> Vec<enigo::Key> {
    use enigo::Key;
    let mut v = Vec::new();
    if mods.ctrl {
        v.push(Key::Control);
    }
    if mods.alt {
        v.push(Key::Alt);
    }
    if mods.shift {
        v.push(Key::Shift);
    }
    if mods.meta {
        v.push(Key::Meta);
    }
    v
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
fn map_key(k: crate::protocol::KeyCode) -> Option<enigo::Key> {
    use crate::protocol::KeyCode;
    use enigo::Key;
    Some(match k {
        KeyCode::Enter => Key::Return,
        KeyCode::Escape => Key::Escape,
        KeyCode::Tab => Key::Tab,
        KeyCode::Backspace => Key::Backspace,
        KeyCode::Delete => Key::Delete,
        // Insert в enigo есть не на всех платформах — клавиша не транслируется.
        KeyCode::Insert => return None,
        KeyCode::Home => Key::Home,
        KeyCode::End => Key::End,
        KeyCode::PageUp => Key::PageUp,
        KeyCode::PageDown => Key::PageDown,
        KeyCode::ArrowUp => Key::UpArrow,
        KeyCode::ArrowDown => Key::DownArrow,
        KeyCode::ArrowLeft => Key::LeftArrow,
        KeyCode::ArrowRight => Key::RightArrow,
        KeyCode::F(1) => Key::F1,
        KeyCode::F(2) => Key::F2,
        KeyCode::F(3) => Key::F3,
        KeyCode::F(4) => Key::F4,
        KeyCode::F(5) => Key::F5,
        KeyCode::F(6) => Key::F6,
        KeyCode::F(7) => Key::F7,
        KeyCode::F(8) => Key::F8,
        KeyCode::F(9) => Key::F9,
        KeyCode::F(10) => Key::F10,
        KeyCode::F(11) => Key::F11,
        KeyCode::F(12) => Key::F12,
        KeyCode::F(_) => return None,
        KeyCode::Char(c) => return char_key(c),
    })
}

/// Символ с зажатым модификатором (Ctrl+C, Alt+1 …).
///
/// На Windows отправляем настоящий виртуальный код клавиши — тогда сочетания
/// работают так же, как при обычной работе с системой. На macOS `Key::Unicode`
/// сам переводится в keycode текущей раскладки, чего для шорткатов достаточно.
#[cfg(target_os = "windows")]
fn char_key(c: char) -> Option<enigo::Key> {
    use enigo::Key;
    let vk = match c {
        'a'..='z' => 0x41 + (c as u32 - 'a' as u32),
        'A'..='Z' => 0x41 + (c as u32 - 'A' as u32),
        '0'..='9' => 0x30 + (c as u32 - '0' as u32),
        _ => return Some(Key::Unicode(c)),
    };
    Some(Key::Other(vk))
}

#[cfg(target_os = "macos")]
fn char_key(c: char) -> Option<enigo::Key> {
    Some(enigo::Key::Unicode(c))
}
