//! Traduce los toques de Android a eventos de egui (incluye varios dedos para el pellizco).

use android_activity::input::{MotionAction, MotionEvent};
use egui::{Event, PointerButton, Pos2, TouchDeviceId, TouchId, TouchPhase};

#[derive(Default)]
pub struct TouchInput {
    primary: Option<i32>,
    pub events: Vec<Event>,
}

impl TouchInput {
    pub fn motion(&mut self, ev: &MotionEvent, ppp: f32) {
        let to_pos = |x: f32, y: f32| Pos2::new(x / ppp, y / ppp);
        let touch = |id: i32, phase: TouchPhase, pos: Pos2| Event::Touch {
            device_id: TouchDeviceId(0),
            id: TouchId(id as u64),
            phase,
            pos,
            force: None,
        };
        match ev.action() {
            MotionAction::Down | MotionAction::PointerDown => {
                let p = ev.pointer_at_index(ev.pointer_index());
                let id = p.pointer_id();
                let pos = to_pos(p.x(), p.y());
                self.events.push(touch(id, TouchPhase::Start, pos));
                if self.primary.is_none() {
                    self.primary = Some(id);
                    self.events.push(Event::PointerMoved(pos));
                    self.events.push(Event::PointerButton {
                        pos,
                        button: PointerButton::Primary,
                        pressed: true,
                        modifiers: Default::default(),
                    });
                }
            }
            MotionAction::Move => {
                for p in ev.pointers() {
                    let pos = to_pos(p.x(), p.y());
                    self.events.push(touch(p.pointer_id(), TouchPhase::Move, pos));
                    if Some(p.pointer_id()) == self.primary {
                        self.events.push(Event::PointerMoved(pos));
                    }
                }
            }
            MotionAction::Up | MotionAction::PointerUp => {
                let p = ev.pointer_at_index(ev.pointer_index());
                let id = p.pointer_id();
                let pos = to_pos(p.x(), p.y());
                self.events.push(touch(id, TouchPhase::End, pos));
                if Some(id) == self.primary {
                    self.events.push(Event::PointerButton {
                        pos,
                        button: PointerButton::Primary,
                        pressed: false,
                        modifiers: Default::default(),
                    });
                    self.events.push(Event::PointerGone);
                    self.primary = None;
                }
            }
            MotionAction::Cancel => {
                for p in ev.pointers() {
                    let pos = to_pos(p.x(), p.y());
                    self.events.push(touch(p.pointer_id(), TouchPhase::Cancel, pos));
                }
                if self.primary.take().is_some() {
                    self.events.push(Event::PointerGone);
                }
            }
            _ => {}
        }
    }
}
