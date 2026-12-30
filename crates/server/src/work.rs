use crate::{Failure, Open, Owner, peer};
use guild_session::server::{
    client::{Work, WorkKind, WorkSnapshot, WorkState},
    receipts::OperationId,
    rpc::{self, RequestId},
};
use serde_json::json;
use std::time::Instant;
use uuid::Uuid;

pub(super) struct Preparing {
    operation: OperationId,
    request: RequestId,
    row: Work,
}

impl Owner<'_> {
    pub(super) fn prepare(&mut self, open: &Open, id: &RequestId) {
        // Only the one attached Desktop may open, with one request in flight.
        let agent = open
            .agent
            .as_ref()
            .expect("only managed opens need preparation");
        self.preparing = Some(Preparing {
            operation: open.operation,
            request: id.clone(),
            row: Work {
                id: Uuid::new_v4(),
                session: open.command.session,
                kind: WorkKind::Agent(agent.harness),
                name: open.command.name.clone(),
                state: WorkState::Starting,
            },
        });
        self.terminals.revision += 1;
    }
    pub(super) fn preparing(&self, operation: OperationId) -> bool {
        self.preparing
            .as_ref()
            .is_some_and(|p| p.operation == operation)
    }

    pub(super) fn finish_preparation(&mut self, operation: OperationId) -> bool {
        if self.preparing(operation) {
            self.preparing = None;
            self.terminals.revision += 1;
            true
        } else {
            false
        }
    }
    pub(super) fn cancel_preparation(&mut self) {
        if let Some(preparing) = self.preparing.take() {
            self.terminals.cancel_staged();
            self.terminals.revision += 1;
            self.finish_mutation(
                preparing.request,
                preparing.operation,
                Err((rpc::ADMISSION_REFUSED, "launch cancelled before spawn")),
            );
        }
    }
    pub(super) fn observe_work(&mut self) {
        self.lifecycle.capture(&self.terminals, self.endpoint.boot);
        self.terminals.tick(
            |session| {
                self.overlays.close_session(session);
                self.jobs.sync_presentation(&self.overlays);
            },
            |terminals| self.lifecycle.capture(terminals, self.endpoint.boot),
        );
        self.jobs.tick(&mut self.terminals, &mut self.overlays);
    }
    pub(super) fn work(&mut self) -> Result<WorkSnapshot, Failure> {
        self.observe_work();
        let mut rows = self.terminals.work()?;
        if let Some(preparing) = &self.preparing {
            rows.push(preparing.row.clone());
        }
        self.jobs.append_work(&mut rows);
        rows.sort_by_key(|row| (row.state != WorkState::Working, row.id));
        let inventory = WorkSnapshot {
            boot: self.endpoint.boot,
            inventory_revision: self.terminals.revision,
            affected_work: rows,
        };
        if !inventory.valid() {
            return Err((rpc::ADMISSION_REFUSED, "cannot verify running work"));
        }
        Ok(inventory)
    }
    pub(super) fn begin_stop(
        &mut self,
        peer: Uuid,
        boot: Uuid,
        revision: u64,
    ) -> Result<serde_json::Value, Failure> {
        let current = self.work()?;
        let incomplete = !peer.is_nil()
            && !self
                .interactive
                .is_some_and(|a| a.peer == peer && a.work_revision == Some(revision));
        if incomplete
            || self.commands.busy()
            || boot != current.boot
            || revision != current.inventory_revision
        {
            return Err((
                rpc::INVENTORY_CHANGED,
                "session server or work inventory changed",
            ));
        }
        self.stopping = Some((peer, Instant::now() + peer::IO_TIMEOUT));
        self.paste = None;
        self.cancel_preparation();
        self.terminals.clear_views();
        Ok(json!({"stopping":true}))
    }
}
