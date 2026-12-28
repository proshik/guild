use crate::{Failure, overlays::Overlays, terminals::Terminals};
use guild_session::{
    ProjectId, SessionId,
    overlay::Target,
    server::{
        client::{JobArchive, JobPage, JobView, NativeJobAction, TerminalId, TerminalProxy},
        receipts::OperationId,
        rpc,
    },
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

// Reserve a retained stream before spawn so completion never has to evict output.
const MAX_JOB_STREAMS: usize = 32;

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
    pub caller: Option<TerminalId>,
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
    pub proxy: Option<TerminalProxy>,
}

#[derive(Deserialize)]
pub(crate) struct Archive {
    pub attachment: Uuid,
    pub operation: OperationId,
    #[serde(flatten)]
    pub request: JobArchive,
}

#[derive(Deserialize)]
pub(crate) struct Access {
    pub attachment: Uuid,
    #[serde(flatten)]
    pub scope: Scope,
    pub job: JobId,
    pub target: Option<Target>,
}

#[derive(Deserialize)]
pub(crate) struct NativeAccess {
    pub attachment: Uuid,
    pub job: JobId,
    #[serde(flatten)]
    pub action: NativeJobAction,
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
    proxy: guild_session::network::Environment,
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
        let path = state.join("server-jobs.json");
        let book = match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice::<Stored>(&bytes)
                .ok()
                .and_then(|saved| Book::restore(saved.jobs).ok()),
            Err(error)
                if error.kind() == std::io::ErrorKind::NotFound
                    && matches!(state.join("server-jobs.json.bak").try_exists(), Ok(false)) =>
            {
                Some(Book::default())
            }
            Err(_) => None,
        };
        let store = Store::<Stored>::new(path);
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
        self.authorize_terminal(terminals, scope.caller.ok_or(REFUSED)?)
    }

    fn authorize_terminal(
        &self,
        terminals: &mut Terminals,
        caller: TerminalId,
    ) -> Result<(), Failure> {
        if self.streams.values().any(|terminal| *terminal == caller)
            || terminals.get(caller).is_err()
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
        self.reserve_spec(terminals, request)
    }

    pub fn archive(
        &mut self,
        terminals: &mut Terminals,
        overlays: &mut Overlays,
        request: Archive,
    ) -> Result<Launch, Failure> {
        let source = self
            .book
            .archive_source(&request.request.source)
            .ok_or(REFUSED)?;
        let scope = Scope {
            caller: request.request.cover,
            owner: source.owner,
            project: source.project,
        };
        self.authorize_presentation(terminals, scope.caller, &request.request.target)?;
        let prefix = format!("archive-view-{}-", source.id);
        if let Some(viewer) = self.book.receipt_snapshot().iter().find(|row| {
            scope.permits(row) && row.request_id.starts_with(&prefix) && !row.state.is_terminal()
        }) {
            let job = viewer.id;
            self.native(
                NativeAccess {
                    attachment: request.attachment,
                    job,
                    action: NativeJobAction::Show {
                        expected_target: viewer.target.clone(),
                        target: request.request.target,
                        cover: request.request.cover,
                    },
                },
                terminals,
                overlays,
            )?;
            return Ok(Launch::Existing(job));
        }
        let spec = source
            .archive_view(request.request.target)
            .map_err(|_| REFUSED)?;
        let mut context = source.launch_context.as_deref().cloned();
        if let Some(context) = &mut context {
            context.program_cwd = spec.cwd.clone();
        }
        self.reserve_spec(
            terminals,
            Start {
                attachment: request.attachment,
                operation: request.operation,
                scope,
                spec,
                context,
                proxy: request.request.proxy,
            },
        )
    }

    fn authorize_presentation(
        &self,
        terminals: &mut Terminals,
        caller: Option<TerminalId>,
        target: &Target,
    ) -> Result<(), Failure> {
        if let Some(caller) = caller {
            self.authorize_terminal(terminals, caller)?;
            if terminals.get(caller)?.exited {
                return Err(REFUSED);
            }
        }
        if matches!(target, Target::Session(session) if Some(*session) != caller.map(|caller| caller.session))
        {
            return Err(REFUSED);
        }
        Ok(())
    }

    fn reserve_spec(
        &mut self,
        terminals: &mut Terminals,
        request: Start,
    ) -> Result<Launch, Failure> {
        let scope = request.scope;
        self.authorize_presentation(terminals, scope.caller, &request.spec.target)?;
        request
            .spec
            .validate()
            .map_err(|_| (-32602, "invalid terminal job"))?;
        let cwd = request.spec.cwd.canonicalize().map_err(|_| REFUSED)?;
        let proxy = request
            .proxy
            .as_ref()
            .map(TerminalProxy::environment)
            .transpose()
            .map_err(|_| (-32602, "invalid terminal job proxy"))?;
        if !self.qualified {
            return Err(STORE);
        }
        if self.streams.len() >= MAX_JOB_STREAMS
            && !self
                .book
                .receipt_snapshot()
                .iter()
                .any(|row| row.owner == scope.owner && row.request_id == request.spec.request_id)
        {
            return Err((
                rpc::ADMISSION_REFUSED,
                "terminal job output capacity reached; release saved output first",
            ));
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
        terminals.revision += 1;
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
            proxy: proxy.unwrap_or_default(),
            saved,
        })))
    }

    pub fn settle_launch(
        &mut self,
        terminals: &mut Terminals,
        overlays: &mut Overlays,
        hostname: &str,
        reserved: Reserved,
        saved: bool,
        admitted: bool,
    ) -> Result<JobId, Failure> {
        let Reserved {
            id,
            scope,
            spec,
            proxy,
            ..
        } = reserved;
        terminals.revision += 1;
        if !saved || !self.qualified {
            self.qualified = false;
            self.failed(id, STORE.1);
            return Err(STORE);
        }
        if !admitted
            || self
                .authorize_presentation(terminals, scope.caller, &spec.target)
                .is_err()
        {
            self.failed(id, REFUSED.1);
            return Err(REFUSED);
        }
        match terminals.open_job(&spec, proxy, hostname) {
            Ok(terminal) => {
                self.streams.insert(id, terminal);
                self.book
                    .transition(&id, JobState::Running)
                    .expect("reserved job");
                let receipt = self.book.get(&id).expect("reserved job");
                let shown = if !spec.foreground && overlays.terminal_visible(&spec.target) {
                    Presentation::Hidden
                } else {
                    Presentation::Shown
                };
                if overlays
                    .present_job(
                        receipt,
                        scope.caller.map(|caller| caller.session),
                        shown,
                        terminals,
                    )
                    .is_ok()
                {
                    self.sync_presentation(overlays);
                }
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

    pub(super) fn owned(&self, id: JobId, owner: SessionId) -> Option<JobReceipt> {
        self.book
            .get(&id)
            .filter(|receipt| receipt.owner == owner)
            .cloned()
    }

    pub fn status(&self, id: JobId, scope: Scope) -> Result<Value, Failure> {
        self.receipt(id, scope)?;
        self.view(id)
    }

    pub fn view(&self, id: JobId) -> Result<Value, Failure> {
        Ok(json!(JobView {
            revision: self.book.revision(),
            receipt: self.book.get(&id).ok_or(REFUSED)?.clone(),
            terminal: self.streams.get(&id).copied()
        }))
    }

    pub fn page(&self, since: Option<u64>, offset: usize) -> JobPage {
        let revision = self.book.revision();
        if offset == 0 && since == Some(revision) {
            return JobPage {
                revision,
                jobs: Vec::new(),
                next: None,
            };
        }
        let rows = self.book.receipt_snapshot();
        let jobs: Vec<_> = rows
            .iter()
            .skip(offset)
            .take(24)
            .map(|receipt| JobView {
                revision,
                receipt: receipt.clone(),
                terminal: self.streams.get(&receipt.id).copied(),
            })
            .collect();
        let end = offset + jobs.len();
        JobPage {
            revision,
            jobs,
            next: (end < rows.len()).then_some(end),
        }
    }

    pub fn sync_presentation(&mut self, overlays: &Overlays) {
        let rows = self.book.receipt_snapshot();
        for row in rows.iter() {
            let presentation = overlays.job_presentation(row.id);
            if row.presentation != presentation {
                self.book
                    .get_mut(&row.id)
                    .expect("retained job")
                    .presentation = presentation;
            }
        }
    }

    pub fn access(
        &mut self,
        method: &str,
        request: Access,
        terminals: &mut Terminals,
        overlays: &mut Overlays,
    ) -> Result<Value, Failure> {
        let Access {
            scope, job, target, ..
        } = request;
        self.authorize(terminals, scope)?;
        let receipt = self.receipt(job, scope)?;
        if method == "job.show" && target.as_ref() != receipt.target.as_ref() {
            return Err(REFUSED);
        }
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
                overlays.present_job(
                    receipt,
                    scope.caller.map(|caller| caller.session),
                    presentation,
                    terminals,
                )?;
                self.sync_presentation(overlays);
            }
            "job.cancel" => self.cancel(job, terminals, "Caller cancellation")?,
            _ => unreachable!(),
        }
        self.persist();
        self.status(job, scope)
    }

    pub fn native(
        &mut self,
        access: NativeAccess,
        terminals: &mut Terminals,
        overlays: &mut Overlays,
    ) -> Result<Value, Failure> {
        let NativeAccess { job, action, .. } = access;
        let receipt = self.book.get(&job).ok_or(REFUSED)?;
        match action {
            NativeJobAction::Show {
                expected_target,
                target,
                cover,
            } => {
                if !self.streams.contains_key(&job) || receipt.target != expected_target {
                    return Err(REFUSED);
                }
                self.authorize_presentation(terminals, cover, &target)?;
                let session = cover.map(|terminal| terminal.session);
                let mut presentation = receipt.clone();
                if receipt.target.as_ref() != Some(&target) {
                    overlays.present_job(receipt, None, Presentation::Closed, terminals)?;
                }
                presentation.target = Some(target);
                overlays.present_job(&presentation, session, Presentation::Shown, terminals)?;
                self.book.get_mut(&job).expect("retained job").target = presentation.target;
            }
            NativeJobAction::Hide | NativeJobAction::Close => {
                if overlays.job_presentation(job) != Presentation::Closed {
                    let mode = if matches!(action, NativeJobAction::Hide) {
                        Presentation::Hidden
                    } else {
                        Presentation::Closed
                    };
                    overlays.present_job(receipt, None, mode, terminals)?;
                }
            }
            NativeJobAction::Cancel => self.cancel(job, terminals, "User cancellation")?,
            NativeJobAction::Release => {
                if !receipt.state.is_terminal() {
                    return Err(REFUSED);
                }
                if let Some(terminal) = self.streams.get(&job).copied() {
                    terminals.release_job(terminal)?;
                    self.streams.remove(&job);
                }
                overlays.present_job(receipt, None, Presentation::Closed, terminals)?;
                let receipt = self.book.get_mut(&job).expect("retained job");
                receipt.output_deleted = true;
                receipt.target = None;
            }
        }
        self.sync_presentation(overlays);
        self.persist();
        self.view(job)
    }

    fn cancel(
        &mut self,
        job: JobId,
        terminals: &mut Terminals,
        reason: &str,
    ) -> Result<(), Failure> {
        let receipt = self.book.get(&job).ok_or(REFUSED)?;
        if receipt.state.is_terminal() || receipt.state == JobState::Cancelling {
            return Ok(());
        }
        let terminal = self.streams.get(&job).ok_or(REFUSED)?;
        terminals.get(*terminal)?.emulator.kill();
        let row = self.book.get_mut(&job).expect("retained job");
        terminals.revision += 1;
        row.state = JobState::Cancelling;
        row.cancellation = Some(reason.into());
        Ok(())
    }

    pub(super) fn append_work(&self, rows: &mut Vec<guild_session::server::client::Work>) {
        use guild_session::server::client::{Work, WorkKind, WorkState};
        for job in self.book.receipt_snapshot().iter() {
            let state = match job.state {
                JobState::Starting => WorkState::Starting,
                JobState::Running => WorkState::Running,
                JobState::Cancelling => WorkState::Closing,
                _ => continue,
            };
            let name = job.title.chars().filter(|c| !c.is_control()).collect();
            rows.push(Work {
                id: job.id,
                session: None,
                kind: WorkKind::Job,
                name,
                state,
            });
        }
    }

    pub(super) fn shutdown(&mut self, terminals: &mut Terminals) -> std::io::Result<()> {
        let completions = self
            .streams
            .iter()
            .filter_map(|(&id, &terminal)| {
                let receipt = self.book.get(&id)?;
                if receipt.state.is_terminal() {
                    return None;
                }
                Some((
                    id,
                    terminals
                        .get(terminal)
                        .ok()?
                        .emulator
                        .job_completion_handle()?,
                ))
            })
            .collect::<Vec<_>>();
        let cleanup = terminals.stop();
        for (id, done) in completions {
            let row = self.book.get_mut(&id).expect("running job");
            if let Some(Ok(status)) = done.lock().unwrap().as_ref() {
                row.state = JobState::Exited;
                row.exit_code = Some(status.exit_code());
                row.signal = status.signal().map(str::to_owned);
            } else {
                row.state = JobState::Interrupted;
            }
        }
        for job in self
            .book
            .receipt_snapshot()
            .iter()
            .filter(|row| !row.state.is_terminal())
        {
            self.book.get_mut(&job.id).unwrap().state = JobState::Interrupted;
        }
        if self.qualified && (self.saving.is_some() || self.book.revision() != self.queued_revision)
        {
            let saved = self
                .queue_save()
                .map_err(|_| std::io::Error::other(STORE.1))?;
            saved
                .recv_timeout(crate::peer::IO_TIMEOUT)
                .map_err(|_| std::io::Error::other(STORE.1))?
                .map_err(std::io::Error::other)?;
        } else if !self.qualified && self.queued_revision != 0 {
            return Err(std::io::Error::other(STORE.1));
        }
        cleanup
    }

    pub fn tick(&mut self, terminals: &mut Terminals, overlays: &mut Overlays) {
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
                terminals.revision += 1;
                let row = self.book.get_mut(&id).unwrap();
                match result {
                    Ok(status) => {
                        row.state = JobState::Exited;
                        row.exit_code = Some(status.exit_code());
                        row.signal = status.signal().map(str::to_owned);
                        if row.is_archive_view()
                            && row.signal.is_none()
                            && row.cancellation.is_none()
                        {
                            let _ =
                                overlays.present_job(row, None, Presentation::Closed, terminals);
                            row.presentation = overlays.job_presentation(id);
                        }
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
