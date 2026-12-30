//! The seam between your slots' connections and the room's [`Helper`]: what a connection knows goes
//! in, the slot's [`Report`]s come out.

use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tokio::sync::watch;

use crate::ap::session::{HandlerEvent, Session};
use crate::helper::{Helper, Report, SlotHandle, SlotInfo, State, Why, World};

/// What a room needs for logic. The default has no Archipelago.
pub struct Source {
    /// See [`Helper::new`].
    pub command: Box<dyn Fn() -> Result<Command, Why> + Send>,
    /// Holds each slot's YAML folder (see `slots::yaml_dir`).
    pub config_dir: PathBuf,
}

impl Default for Source {
    fn default() -> Source {
        Source {
            command: Box::new(|| Err(Why::NoArchipelago)),
            config_dir: PathBuf::new(),
        }
    }
}

/// What gave a slot's logic. Two logics compare only if it is the same. Saved (see
/// `notify::RoomBaseline`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct LogicId {
    /// The versions of Archipelago, of Universal Tracker and of the slot's apworld.
    pub archipelago: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tracker: Option<String>,
    pub world: String,
    /// The digest of the YAML the world was built from, if it needs one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub yaml: Option<String>,
}

impl From<&World> for LogicId {
    fn from(world: &World) -> LogicId {
        LogicId {
            archipelago: world.archipelago.clone(),
            tracker: world.tracker.clone(),
            world: world.version.clone(),
            yaml: world.yaml_digest.clone(),
        }
    }
}

/// One of your slots' side of the [`Helper`], for the task that runs its connection.
pub struct LogicHandle {
    slot: SlotHandle,
    yaml_dir: PathBuf,
    /// The last one sent.
    state: Option<State>,
}

impl LogicHandle {
    pub fn new(helper: &Helper, name: &str, yaml_dir: PathBuf) -> LogicHandle {
        LogicHandle {
            slot: helper.slot(name),
            yaml_dir,
            state: None,
        }
    }

    pub fn reports(&self) -> watch::Receiver<Report> {
        self.slot.reports()
    }

    /// Asks for new logic if `ev`, on connection `epoch`, changes it. `s` is the session after the
    /// packet that gave `ev`, so a packet's first item sends them all. A checked location changes
    /// nothing: the helper gets all of the slot's.
    pub fn feed(&mut self, epoch: u64, s: &Session, ev: &HandlerEvent) {
        let state = match (ev, s.slot(), &self.state) {
            (HandlerEvent::Clear(_), Some(slot), _) => State {
                info: Arc::new(SlotInfo {
                    game: slot.game.clone(),
                    number: slot.slot,
                    team: slot.team,
                    slot_data: slot.slot_data.clone(),
                    yaml_dir: self.yaml_dir.clone(),
                }),
                epoch,
                items: s.items().clone(),
                locations: Arc::new(slot.checked.union(&slot.missing).copied().collect()),
            },
            // The session can't change the list we hold, only replace it.
            (HandlerEvent::Item { .. }, _, Some(sent)) if !Arc::ptr_eq(&sent.items, s.items()) => {
                State {
                    items: s.items().clone(),
                    ..sent.clone()
                }
            }
            _ => return,
        };
        self.slot.send(state.clone());
        self.state = Some(state);
    }
}
