//! Development builds only: plays a list of clicks and key presses into the window, so behaviour
//! can be tested where a real keyboard and mouse aren't available. Set WAYPOINT_EVENTS to steps
//! separated by `;`, for example `ctrl+shift+N;wait;text:Reports;Enter;click:300,145;copy;paste`.

use std::collections::VecDeque;

use eframe::egui::{Event, Key, Modifiers, PointerButton, Pos2, RawInput};

const FRAMES_BETWEEN_STEPS: u32 = 3;
const FRAMES_PER_WAIT: u32 = 25;

pub struct TestDrive {
    steps: VecDeque<String>,
    frame: u32,
    resume_at: u32,
    pointer: Pos2,
}

impl TestDrive {
    pub fn from_env() -> Option<TestDrive> {
        let script = std::env::var("WAYPOINT_EVENTS").ok()?;
        let mut steps = VecDeque::new();
        for step in script.split(';').filter(|s| !s.is_empty()) {
            // A click is three separate moments: arrive, press, let go.
            if let Some(at) = step.strip_prefix("click:") {
                steps.extend([format!("move:{at}"), "press".to_owned(), "release".to_owned()]);
            } else if let Some(at) = step.strip_prefix("rclick:") {
                steps.extend([format!("move:{at}"), "rpress".to_owned(), "rrelease".to_owned()]);
            } else if let Some(at) = step.strip_prefix("dblclick:") {
                steps.extend([format!("move:{at}"), "press".to_owned(), "release".to_owned(), "press".to_owned(), "release".to_owned()]);
            } else {
                steps.push_back(step.to_owned());
            }
        }
        Some(TestDrive { steps, frame: 0, resume_at: 20, pointer: Pos2::ZERO })
    }

    pub fn finished(&self) -> bool {
        self.steps.is_empty()
    }

    pub fn feed(&mut self, raw: &mut RawInput) {
        self.frame += 1;
        if self.frame < self.resume_at {
            return;
        }
        let Some(step) = self.steps.pop_front() else { return };
        self.resume_at = self.frame + FRAMES_BETWEEN_STEPS;
        let modifiers = Modifiers::NONE;
        match step.as_str() {
            "wait" => self.resume_at = self.frame + FRAMES_PER_WAIT,
            "press" => raw.events.push(self.button(PointerButton::Primary, true, modifiers)),
            "release" => raw.events.push(self.button(PointerButton::Primary, false, modifiers)),
            "rpress" => raw.events.push(self.button(PointerButton::Secondary, true, modifiers)),
            "rrelease" => raw.events.push(self.button(PointerButton::Secondary, false, modifiers)),
            "unmodified" => raw.events.push(Event::ModifiersChanged(Modifiers::NONE)),
            "wheelup" => raw.events.push(Event::MouseWheel { unit: eframe::egui::MouseWheelUnit::Line, delta: eframe::egui::vec2(0.0, 1.0), phase: eframe::egui::TouchPhase::Move, source: eframe::egui::MouseWheelSource::Unknown, modifiers }),
            "copy" => raw.events.push(Event::Copy),
            "cut" => raw.events.push(Event::Cut),
            "paste" => raw.events.push(Event::Paste("from clipboard".to_owned())),
            // Windows delivers Shift+Delete as "cut" with Shift held.
            "shiftcut" => {
                raw.events.push(Event::ModifiersChanged(Modifiers::SHIFT));
                raw.events.push(Event::Cut);
                self.steps.push_front("unmodified".to_owned());
            }
            other => {
                if let Some(at) = other.strip_prefix("move:") {
                    if let Some((x, y)) = at.split_once(',') {
                        self.pointer = Pos2::new(x.parse().unwrap_or(0.0), y.parse().unwrap_or(0.0));
                        raw.events.push(Event::PointerMoved(self.pointer));
                    }
                } else if let Some(text) = other.strip_prefix("text:") {
                    raw.events.push(Event::Text(text.to_owned()));
                } else {
                    press_key(other, raw);
                    self.steps.push_front("unmodified".to_owned());
                }
            }
        }
    }

    fn button(&self, button: PointerButton, pressed: bool, modifiers: Modifiers) -> Event {
        Event::PointerButton { pos: self.pointer, button, pressed, modifiers }
    }
}

/// `ctrl+shift+N` becomes the N key with those modifiers held.
fn press_key(combo: &str, raw: &mut RawInput) {
    let mut modifiers = Modifiers::NONE;
    let mut name = combo;
    while let Some((modifier, rest)) = name.split_once('+') {
        match modifier {
            "ctrl" => modifiers |= Modifiers::COMMAND,
            "shift" => modifiers |= Modifiers::SHIFT,
            "alt" => modifiers |= Modifiers::ALT,
            _ => {}
        }
        name = rest;
    }
    let Some(key) = Key::from_name(name) else {
        eprintln!("Unknown key in test script: {name}");
        return;
    };
    raw.events.push(Event::ModifiersChanged(modifiers));
    raw.events.push(Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers });
    raw.events.push(Event::Key { key, physical_key: None, pressed: false, repeat: false, modifiers });
}
