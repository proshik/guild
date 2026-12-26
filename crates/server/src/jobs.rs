use crate::{Failure, overlays::Overlays, terminals::Terminals};
use guild_session::{
    ProjectId, SessionId,
    overlay::Target,
    server::{client::TerminalId, receipts::OperationId, rpc},
    store::{Normalise, Store, StoreError},
    terminal_job::{
        Book, JobId, JobReceipt, JobState, LaunchContext, LaunchSpec, Presentation, Reservation,
    },
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::Path,
    sync::mpsc::{Receiver, TryRecvError},
};
use uuid::Uuid;

const REFUSED: Failure = (
    rpc::ADMISSION_REFUSED,
    "terminal job is not available to this caller",
);
const STORE: Failure = (
    rpc::ADMISSION_REFUSED,
    "terminal job receipts are not writable",
);

#[derive(Clone, Copy, Deserialize, Serialize)]
pub(crate) struct Scope {
    pub caller: TerminalId,
    pub owner: SessionId,
    pub project: ProjectId,
}

impl Scope {
    fn permits(self, receipt: &JobReceipt) -> bool {
        self.owner == receipt.owner && self.project == receipt.project
    }
}

#[derive(Deserialize)]
pub(crate) struct Start {
    pub attachment: Uuid,
    pub operation: OperationId,
    #[serde(flatten)]
    pub scope: Scope,
    pub spec: LaunchSpec,
    pub context: Option<LaunchContext>,
}

#[derive(Deserialize)]
pub(crate) struct Access {
    pub attachment: Uuid,
    #[serde(flatten)]
    pub scope: Scope,
    pub job: JobId,
}

#[derive(Default, Deserialize, Serialize)]
struct Stored {
    jobs: Vec<JobReceipt>,
}

impl Normalise for Stored {}

pub(crate) enum Launch {
    Existing(JobId),
    Reserved(Box<Reserved>),
}

pub(crate) struct Reserved {
    pub id: JobId,
    pub scope: Scope,
    spec: LaunchSpec,
    pub saved: Receiver<Result<(), StoreError>>,
}

pub(crate) struct Jobs {
    book: Book,
    streams: HashMap<JobId, TerminalId>,
    store: Store<Stored>,
    qualified: bool,
    queued_revision: u64,
    saving: Option<Receiver<Result<(), StoreError>>>,
}

impl Jobs {
    pub fn load(state: &Path) -> Self {
        let store = Store::<Stored>::new(state.join("server-jobs.json"));
        let book = store.load_reporting().ok().and_then(|(saved, unreadable)| {
            unreadable
                .is_none()
                .then(|| Book::restore(saved.jobs).ok())
                .flatten()
        });
        Self {
            qualified: book.is_some(),
            book: book.unwrap_or_default(),
            streams: HashMap::new(),
            store,
            queued_revision: 0,
            saving: None,
        }
    }

    fn queue_save(&mut self) -> Result<Receiver<Result<(), StoreError>>, Failure> {
        if !self.qualified {
            return Err(STORE);
        }
        match self.store.save_confirmation(&Stored {
            jobs: self.book.receipts(),
        }) {
            Ok(saved) => {
                self.queued_revision = self.book.revision();
                Ok(saved)
            }
            Err(_) => {
                self.qualified = false;
                Err(STORE)
            }
        }
    }

    fn persist(&mut self) {
        if let Some(saving) = &self.saving {
            match saving.try_recv() {
                Err(TryRecvError::Empty) => return,
                Ok(Ok(())) => {}
                _ => self.qualified = false,
            }
            self.saving = None;
        }
        if self.qualified && self.queued_revision != self.book.revision() {
            self.saving = self.queue_save().ok();
        }
    }

    fn authorize(&self, terminals: &mut Terminals, scope: Scope) -> Result<(), Failure> {
        if self
            .streams
            .values()
            .any(|terminal| *terminal == scope.caller)
            || terminals.get(scope.caller).is_err()
        {
            return Err(REFUSED);
        }
        Ok(())
    }

    pub fn reserve(
        &mut self,
        terminals: &mut Terminals,
        request: Start,
    ) -> Result<Launch, Failure> {
        self.authorize(terminals, request.scope)?;
        let caller = terminals.get(request.scope.caller)?;
        let scope = request.scope;
        let target = &request.spec.target;
        if caller.exited
            || matches!(target, Target::Session(session) if *session != caller.id.session)
        {
            return Err(REFUSED);
        }
        request
            .spec
            .validate()
            .map_err(|_| (-32602, "invalid terminal job"))?;
        let cwd = request.spec.cwd.canonicalize().map_err(|_| REFUSED)?;
        if !cwd.starts_with(caller.cwd.canonicalize().map_err(|_| REFUSED)?) {
            return Err(REFUSED);
        }
        if !self.qualified {
            return Err(STORE);
        }
        let reservation = self
            .book
            .reserve_in(scope.owner, scope.project, &request.spec, request.context)
            .map_err(|_| {
                (
                    rpc::OPERATION_CONFLICT,
                    "terminal job descriptor conflicts with an existing receipt",
                )
            })?;
        let id = *reservation.job_id();
        if reservation == Reservation::Existing(id) {
            return Ok(Launch::Existing(id));
        }
        let saved = match self.queue_save() {
            Ok(saved) => saved,
            Err(error) => {
                self.failed(id, error.1);
                return Err(error);
            }
        };
        let mut spec = request.spec;
        spec.cwd = cwd;
        Ok(Launch::Reserved(Box::new(Reserved {
            id,
            scope,
            spec,
            saved,
        })))
    }

    pub fn settle_launch(
        &mut self,
        terminals: &mut Terminals,
        hostname: &str,
        reserved: Reserved,
        saved: bool,
        admitted: bool,
    ) -> Result<JobId, Failure> {
        let Reserved {
            id, scope, spec, ..
        } = reserved;
        if !saved || !self.qualified {
            self.qualified = false;
            self.failed(id, STORE.1);
            return Err(STORE);
        }
        if !admitted || self.authorize(terminals, scope).is_err() {
            self.failed(id, REFUSED.1);
            return Err(REFUSED);
        }
        match terminals.open_job(&spec, hostname) {
            Ok(terminal) => {
                self.streams.insert(id, terminal);
                self.book
                    .transition(&id, JobState::Running)
                    .expect("reserved job");
            }
            Err(_) => self.failed(id, "Terminal program could not be started"),
        }
        self.persist();
        Ok(id)
    }

    fn failed(&mut self, id: JobId, reason: &str) {
        self.book
            .transition(&id, JobState::FailedToStart)
            .expect("reserved job");
        self.book.get_mut(&id).expect("reserved job").error = Some(reason.into());
    }

    fn receipt(&self, id: JobId, scope: Scope) -> Result<&JobReceipt, Failure> {
        self.book
            .get(&id)
            .filter(|receipt| scope.permits(receipt))
            .ok_or(REFUSED)
    }

    pub fn status(&self, id: JobId, scope: Scope) -> Result<Value, Failure> {
        Ok(json!({"receipt": self.receipt(id, scope)?, "terminal":self.streams.get(&id)}))
    }

    pub fn access(
        &mut self,
        method: &str,
        request: Access,
        terminals: &mut Terminals,
        overlays: &mut Overlays,
    ) -> Result<Value, Failure> {
        let Access { scope, job, .. } = request;
        self.authorize(terminals, scope)?;
        let receipt = self.receipt(job, scope)?;
        match method {
            "job.status" => return self.status(job, scope),
            "job.show" | "job.hide" | "job.close" => {
                if !self.streams.contains_key(&job) {
                    return Err(REFUSED);
                }
                let presentation = match method {
                    "job.show" => Presentation::Shown,
                    "job.hide" => Presentation::Hidden,
                    _ => Presentation::Closed,
                };
                overlays.present_job(receipt, scope.caller.session, presentation, terminals)?;
                let affected: Vec<_> = self
                    .book
                    .receipt_snapshot()
                    .iter()
                    .filter_map(|row| {
                        let presentation = overlays.job_presentation(row.id);
                        (row.presentation != presentation).then_some((row.id, presentation))
                    })
                    .collect();
                for (id, presentation) in affected {
                    self.book.get_mut(&id).unwrap().presentation = presentation;
                }
            }
            "job.cancel" => {
                if receipt.state.is_terminal() || receipt.state == JobState::Cancelling {
                    return self.status(job, scope);
                }
                if let Some(terminal) = self.streams.get(&job) {
                    terminals.get(*terminal)?.emulator.kill();
                }
                let row = self.book.get_mut(&job).unwrap();
                row.state = JobState::Cancelling;
                row.cancellation = Some("Caller cancellation".into());
            }
            _ => unreachable!(),
        }
        self.persist();
        self.status(job, scope)
    }

    pub fn tick(&mut self, terminals: &mut Terminals) {
        for (&id, &terminal) in &self.streams {
            if self
                .book
                .get(&id)
                .is_none_or(|receipt| receipt.state.is_terminal())
            {
                continue;
            }
            if let Ok(terminal) = terminals.get(terminal)
                && let Some(result) = terminal.emulator.job_completion()
            {
                let row = self.book.get_mut(&id).unwrap();
                match result {
                    Ok(status) => {
                        row.state = JobState::Exited;
                        row.exit_code = Some(status.exit_code());
                        row.signal = status.signal().map(str::to_owned);
                    }
                    Err(_) => {
                        row.state = JobState::Interrupted;
                        row.error = Some("Terminal process cleanup failed".into());
                    }
                }
            }
        }
        self.persist();
    }
}
