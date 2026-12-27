use super::Store;
use std::{io, path::PathBuf};
use tokio::sync::{mpsc, oneshot};

type Job = Box<dyn FnOnce(io::Result<&mut Store>) + Send>;

#[derive(Clone)]
pub(crate) struct Queue(mpsc::UnboundedSender<Request>);
enum Request {
    Job(Job),
    Stop(oneshot::Sender<()>),
}

impl Queue {
    pub fn new(path: PathBuf, cx: &gpui::App) -> Self {
        let (tx, mut rx) = mpsc::unbounded_channel::<Request>();
        cx.background_executor()
            .spawn(async move {
                let mut store = None;
                while let Some(request) = rx.recv().await {
                    let job = match request {
                        Request::Job(job) => job,
                        Request::Stop(tx) => {
                            drop(store);
                            let _ = tx.send(());
                            return;
                        }
                    };
                    if store.is_none() {
                        match Store::open(&path) {
                            Ok(open) => store = Some(open),
                            Err(e) => {
                                job(Err(e));
                                continue;
                            }
                        }
                    }
                    job(Ok(store.as_mut().expect("opened store")));
                }
            })
            .detach();
        Self(tx)
    }
    pub fn shutdown(self) -> oneshot::Receiver<()> {
        let (tx, rx) = oneshot::channel();
        let _ = self.0.send(Request::Stop(tx));
        rx
    }
    pub fn submit<T: Send + 'static, F: FnOnce(&mut Store) -> io::Result<T> + Send + 'static>(
        &self,
        work: F,
    ) -> impl Future<Output = io::Result<T>> + use<T, F> {
        let (tx, rx) = oneshot::channel();
        let _ = self.0.send(Request::Job(Box::new(move |store| {
            let _ = tx.send(store.and_then(work));
        })));
        async move {
            rx.await
                .map_err(|_| io::Error::from(io::ErrorKind::BrokenPipe))?
        }
    }
}
