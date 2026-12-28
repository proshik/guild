//! Evidence for the selected source, independent of which history row is open.
use super::{
    control::{Identity, Ticket},
    runtime::{Stage, View},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Phase {
    Blocked,
    Checking,
    Restoring,
    Available,
    Preparing,
    Waiting,
    Downloading,
    Verifying,
    Ready,
    Unsaved,
    Installing,
    Cancelled(Stage),
    Failed(Stage),
    Installed,
    NoNewer,
    Empty,
    Unverified,
    MissingChoice,
    Replacement,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Action {
    None,
    Check,
    Download,
    Install,
    Cancel,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Target {
    pub epoch: Option<uuid::Uuid>,
    pub ticket: Option<Ticket>,
    pub identity: Option<Identity>,
    pub phase: Phase,
    pub action: Action,
}
impl Target {
    // GPUI retains a pending mouse/key press by element ID, but calls the
    // latest handler on release. A Local poll can change bytes on one ticket.
    pub(crate) fn control_id(&self, name: &str) -> String {
        let operation = self
            .ticket
            .as_ref()
            .map(Ticket::operation)
            .or(self.epoch)
            .unwrap_or_default();
        let seal = match self.identity.as_ref().map(|id| &id.origin) {
            Some(super::control::Origin::Local { seal, .. }) => seal.as_str(),
            _ => "",
        };
        format!("{name}-{operation}-{seal}-{:?}", self.phase)
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Status {
    pub target: Target,
    pub transfer: Option<Transfer>,
    pub show_title: bool,
}
use guild_session::update::{BuildInfo, Comparison, compare};

pub(crate) fn no_newer(
    running: Option<&BuildInfo>,
    candidates: &[View],
    unverified: usize,
) -> bool {
    unverified == 0 && !candidates.is_empty() && running.is_some_and(|running| {
        candidates.iter().all(|candidate| candidate.info.as_ref().is_some_and(|info| {
            match compare(Some(running), info, false) {
                Ok(Comparison::Installed) => true,
                Ok(Comparison::Replacement) => running.commit == info.commit
                    || matches!((running.revision_order, info.revision_order), (Some(a), Some(b)) if b < a),
                _ => false,
            }
        }))
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Transfer {
    pub bytes: u64,
    pub total: u64,
    pub percent: u8,
}

pub(crate) fn transfer(bytes: u64, total: u64) -> Option<Transfer> {
    (bytes > 0 && bytes <= total).then(|| Transfer {
        bytes,
        total,
        percent: (u128::from(bytes) * 100 / u128::from(total)) as u8,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_last_signed_byte_completes_the_meter() {
        let total = 38_904_951;
        assert_eq!(transfer(0, total), None);
        assert_eq!(transfer(1, total).unwrap().percent, 0);
        assert_eq!(transfer(24_956_109, total).unwrap().percent, 64);
        assert_eq!(transfer(total - 1, total).unwrap().percent, 99);
        assert_eq!(transfer(total, total).unwrap().percent, 100);
        assert_eq!(transfer(total + 1, total), None);
        assert_eq!(transfer(0, 0), None);
    }
}
