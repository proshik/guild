use super::Store;
use std::{io, path::PathBuf};
use tokio::sync::{mpsc, oneshot};

type Job = Box<dyn FnOnce(io::Result<&mut Store>) + Send>;

#[derive(Clone)]
pub(crate) struct Queue(mpsc::UnboundedSender<Job>);

impl Queue {
    pub fn new(path: PathBuf, cx: &gpui::App) -> Self {
        let (tx, mut rx) = mpsc::unbounded_channel::<Job>();
        cx.background_executor()
            .spawn(async move {
                let mut store = None;
                while let Some(job) = rx.recv().await {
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
    pub fn submit<T: Send + 'static, F: FnOnce(&mut Store) -> io::Result<T> + Send + 'static>(
        &self,
        work: F,
    ) -> impl Future<Output = io::Result<T>> + use<T, F> {
        let (tx, rx) = oneshot::channel();
        let _ = self.0.send(Box::new(move |store| {
            let _ = tx.send(store.and_then(work));
        }));
        async move {
            rx.await
                .map_err(|_| io::Error::from(io::ErrorKind::BrokenPipe))?
        }
    }
}
