//! The cursor windows one renderer owns, one cursor and at most one caret per
//! (session, agent). Every window has its own X connection, so a renderer
//! that dies, by any signal, leaves none behind.
use std::collections::HashMap;
use std::os::fd::{AsFd, BorrowedFd};

use agent_desktop_core::{AdapterError, CursorOverlayControl, CursorPhase, Point, Rect};
use x11rb::connection::Connection;
use x11rb::rust_connection::RustConnection;

use crate::system::overlay::cursor_overlay::{Overlay, Shape, connect, error};

const MAX_CARET_HEIGHT: f64 = 512.0;
const MIN_CARET_HEIGHT: f64 = 4.0;

type Key = (String, Option<String>);

struct Agent {
    cursor: Overlay,
    caret: Option<Overlay>,
    shown: bool,
}

pub(crate) struct Stage {
    display: String,
    agents: HashMap<Key, Agent>,
    link: RustConnection,
}

fn key(control: &CursorOverlayControl) -> Key {
    (
        control.session_id().to_owned(),
        control.agent_id().map(str::to_owned),
    )
}

fn owner(key: &Key) -> Result<Vec<u8>, AdapterError> {
    serde_json::to_vec(key).map_err(error)
}

fn caret_height(rect: &Rect) -> u16 {
    rect.height
        .clamp(MIN_CARET_HEIGHT, MAX_CARET_HEIGHT)
        .round() as u16
}

impl Agent {
    fn set_shown(&mut self, shown: bool) -> Result<(), AdapterError> {
        self.shown = shown;
        self.cursor.set_mapped(shown)?;
        self.caret
            .as_ref()
            .map_or(Ok(()), |caret| caret.set_mapped(shown))
    }

    fn clear_caret(&mut self) -> Result<(), AdapterError> {
        self.caret.take().map_or(Ok(()), Overlay::destroy)
    }
}

impl Stage {
    /// Connects the link that tells the renderer the display is gone.
    pub(crate) fn open(display: &str) -> Result<Self, AdapterError> {
        let (link, _) = connect(display)?;
        Ok(Self {
            display: display.to_owned(),
            agents: HashMap::new(),
            link,
        })
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.agents.is_empty()
    }

    pub(crate) fn sessions(&self) -> Vec<String> {
        let mut sessions: Vec<String> = self.agents.keys().map(|(id, _)| id.clone()).collect();
        sessions.sort_unstable();
        sessions.dedup();
        sessions
    }

    pub(crate) fn link(&self) -> BorrowedFd<'_> {
        self.link.stream().as_fd()
    }

    /// Whether the X server has closed the link. Drains what it sent.
    pub(crate) fn display_lost(&self) -> bool {
        loop {
            match self.link.poll_for_event() {
                Ok(Some(_)) => {}
                Ok(None) => return false,
                Err(_) => return true,
            }
        }
    }

    /// Destroys every window of `session`, or of every session when `None`.
    pub(crate) fn remove(&mut self, session: Option<&str>) -> Result<(), AdapterError> {
        let gone: Vec<Key> = self
            .agents
            .keys()
            .filter(|(id, _)| session.is_none_or(|session| session == id))
            .cloned()
            .collect();
        let mut result = Ok(());
        for key in gone {
            if let Some(mut agent) = self.agents.remove(&key) {
                let caret = agent.clear_caret();
                result = result.and(caret).and(agent.cursor.destroy());
            }
        }
        result
    }

    /// Plays `control` on the windows and returns once the server has the
    /// result on screen.
    pub(crate) fn apply(&mut self, control: &CursorOverlayControl) -> Result<(), AdapterError> {
        if let CursorOverlayControl::Disable { session_id } = control {
            return self.remove(Some(session_id));
        }
        if control.is_transient() {
            return self.reveal(control);
        }
        let Some(instruction) = control.instruction() else {
            return self.cursor(control, None);
        };
        match instruction.phase() {
            CursorPhase::Travel | CursorPhase::Drag => {
                let destination = instruction
                    .drag_from()
                    .filter(|_| instruction.phase() == CursorPhase::Drag);
                self.cursor(
                    control,
                    Some(destination.unwrap_or(instruction.destination())),
                )
            }
            CursorPhase::Effect => self.cursor(control, Some(instruction.destination())),
            CursorPhase::Caret => self.caret(control, instruction.target(), true),
            CursorPhase::CaretFollow => self.caret(control, instruction.target(), false),
        }
    }

    fn reveal(&mut self, control: &CursorOverlayControl) -> Result<(), AdapterError> {
        let shown = control.is_show();
        let wanted = key(control);
        for (key, agent) in &mut self.agents {
            if key.0 == wanted.0 && (wanted.1.is_none() || key.1 == wanted.1) {
                agent.set_shown(shown)?;
            }
        }
        Ok(())
    }

    fn agent(&mut self, control: &CursorOverlayControl) -> Result<&mut Agent, AdapterError> {
        let key = key(control);
        if !self.agents.contains_key(&key) {
            let cursor = Overlay::open(&self.display, &owner(&key)?)?;
            self.agents.insert(
                key.clone(),
                Agent {
                    cursor,
                    caret: None,
                    shown: true,
                },
            );
        }
        self.agents
            .get_mut(&key)
            .ok_or_else(|| error("The cursor was not kept"))
    }

    fn cursor(
        &mut self,
        control: &CursorOverlayControl,
        destination: Option<&Point>,
    ) -> Result<(), AdapterError> {
        let agent = self.agent(control)?;
        if let Some(style) = control.style() {
            agent.cursor.paint(&Shape::arrow(style))?;
        }
        if let Some(instruction) = control.instruction() {
            if instruction.departs_from(Some(&agent.cursor.point)) {
                agent.clear_caret()?;
            }
        }
        let point = destination.unwrap_or(&agent.cursor.point).clone();
        agent.cursor.place(point)?;
        agent.shown = true;
        Ok(())
    }

    fn caret(
        &mut self,
        control: &CursorOverlayControl,
        target: Option<&Rect>,
        create: bool,
    ) -> Result<(), AdapterError> {
        let wanted = key(control);
        let display = self.display.clone();
        let agent = if create {
            self.agent(control)?
        } else {
            let Some(agent) = self.agents.get_mut(&wanted) else {
                return Ok(());
            };
            agent
        };
        let Some(rect) = target else {
            return agent.clear_caret();
        };
        if !create && agent.caret.is_none() {
            return Ok(());
        }
        let style = control.style().cloned().unwrap_or_default();
        let mut caret = match agent.caret.take() {
            Some(caret) => caret,
            None => Overlay::open(&display, &owner(&wanted)?)?,
        };
        caret.paint(&Shape::caret(&style, caret_height(rect)))?;
        caret.place(Point {
            x: rect.x,
            y: rect.y,
        })?;
        caret.set_mapped(agent.shown)?;
        agent.caret = Some(caret);
        Ok(())
    }
}

#[cfg(test)]
#[path = "stage_tests.rs"]
mod tests;
