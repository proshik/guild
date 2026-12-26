//! Local IDE adapter messages scoped to the issuing Desktop attachment.

#![allow(missing_docs)] // Private transport fields.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Event {
    Connected {
        connection: u64,
        pid: Option<u32>,
    },
    Ask {
        connection: u64,
        id: Value,
        tool: String,
        arguments: Value,
    },
    Gone {
        connection: u64,
    },
}

#[derive(Serialize, Deserialize)]
pub struct RoutedEvent {
    pub(crate) attachment: Option<Uuid>,
    pub event: Event,
}

impl RoutedEvent {
    pub fn new(attachment: Option<Uuid>, event: Event) -> Self {
        Self { attachment, event }
    }

    pub fn attachment(&self) -> Option<Uuid> {
        self.attachment
    }
}

#[derive(Serialize, Deserialize)]
pub struct Answer {
    pub attachment: Uuid,
    pub connection: u64,
    pub id: Value,
    pub result: Value,
}

#[derive(Serialize, Deserialize)]
pub struct Exchange {
    pub boot: Uuid,
    pub port: u16,
    pub applied: Option<Uuid>,
    pub event: Option<RoutedEvent>,
}

#[derive(Serialize, Deserialize)]
pub struct Reply {
    pub routed: bool,
    pub attachment: Option<Uuid>,
    pub answer: Option<Answer>,
}
