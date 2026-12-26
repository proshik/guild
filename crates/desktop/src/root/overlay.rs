//! Generic presentation control. Its producer owns cancellation and persistence.
use crate::Root;
use gpui::{Context, Window};
use guild_session::{
    SessionId,
    command::Answer,
    overlay::{Content, Target},
};

pub(crate) struct Focus {
    pub(crate) terminal_geometry_set: bool,
    pub(crate) handle: gpui::FocusHandle,
    pub(crate) previous: Option<gpui::FocusHandle>,
    pub(crate) pending_show: Option<(std::sync::mpsc::Receiver<Answer>, Option<gpui::FocusHandle>)>,
    pub(crate) presentation: crate::observer::Presentation,
    pub(crate) viewport: std::rc::Rc<std::cell::Cell<[f32; 2]>>,
}

impl Root {
    /// Commands arrive without a Window; restore hidden presentation focus on paint.
    pub(crate) fn settle_overlay_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let live: Vec<_> = self.tabs.iter().flat_map(|t| t.sessions()).collect();
        self.overlays.prune_sessions(&live);
        let mut error = None;
        self.overlay_focus.borrow_mut().retain(|id, focus| {
            let entry = self.overlays.get(id);
            if let Some((answer, previous)) = focus.pending_show.take() {
                match answer.try_recv() {
                    Ok(Answer::Overlays { .. })
                        if entry.is_some_and(|entry| entry.visible)
                            && window.focused(cx) == previous =>
                    {
                        focus.previous = previous;
                        focus.handle.focus(window, cx);
                    }
                    Ok(Answer::Refused { because }) => error = Some(because),
                    Err(std::sync::mpsc::TryRecvError::Empty) => {
                        focus.pending_show = Some((answer, previous))
                    }
                    _ => {}
                }
            }
            if !entry.is_some_and(|entry| entry.visible) {
                focus.presentation.gesture = None;
            }
            if !entry.is_some_and(|entry| entry.visible)
                && focus.handle.contains_focused(window, cx)
            {
                if let Some(previous) = focus.previous.take() {
                    previous.focus(window, cx);
                } else {
                    self.focusing_front = true;
                }
            }
            entry.is_some()
        });
        if let Some(error) = error {
            self.warn(error);
        }
    }

    pub(crate) fn show_server_text_overlay(
        &mut self,
        id: &str,
        owner: &str,
        target: &Target,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if super::server::embedded(cx) || !matches!(target, Target::Session(_)) {
            return false;
        }
        let (answer, result) = std::sync::mpsc::channel();
        if let Some(focus) = self.overlay_focus.get_mut().get_mut(id) {
            focus.pending_show = Some((result, window.focused(cx)));
        }
        self.request_server_overlay(("show", id, "", ""), Some(owner), answer, cx);
        cx.notify();
        true
    }

    fn overlay_caller(&self, caller: Option<&str>, operation: &str) -> Result<SessionId, String> {
        let caller = caller.ok_or("Run overlay commands inside a Guild session")?;
        let session: SessionId = caller.parse().map_err(|_| "Invalid calling session")?;
        let record = self
            .desk
            .session(session)
            .ok_or("Calling session is not in this window")?;
        if !record.open {
            return Err("Calling session is closed".into());
        }
        if matches!(operation, "open" | "show") && !self.overlay_may_open(&Target::Session(session))
        {
            return Err("The terminal is delivering a managed prompt".into());
        }
        Ok(session)
    }

    pub(super) fn request_server_overlay(
        &mut self,
        action: (&str, &str, &str, &str),
        caller: Option<&str>,
        answer: std::sync::mpsc::Sender<Answer>,
        cx: &mut Context<Self>,
    ) {
        let (operation, id, title, text) = action;
        let request = self.overlay_caller(caller, operation).and_then(|session| {
            super::server::text_overlay(
                cx,
                super::server::TextOverlay {
                    session,
                    operation: operation.into(),
                    id: id.into(),
                    title: title.into(),
                    text: text.into(),
                },
                answer.clone(),
            )
        });
        if let Err(because) = request {
            let _ = answer.send(Answer::Refused { because });
        }
    }

    pub(super) fn project_server_overlays(&mut self, cx: &mut Context<Self>) {
        let mut changed = false;
        for body in self.tabs.iter().flat_map(|tab| tab.bodies()) {
            if let crate::Body::Terminal { session, view, .. } = body
                && let Some(overlays) = view
                    .read(cx)
                    .server_view()
                    .and_then(|view| view.take_overlays())
            {
                self.overlays.project_text(*session, overlays);
                changed = true;
            }
        }
        if changed {
            cx.notify();
        }
    }

    pub(crate) fn command_overlay(
        &mut self,
        operation: &str,
        id: &str,
        title: &str,
        text: &str,
        caller: Option<&str>,
        cx: &mut Context<Self>,
    ) -> Answer {
        let result = (|| {
            let session = self.overlay_caller(caller, operation)?;
            let caller = caller.expect("validated overlay caller");
            match operation {
                "open" => self.overlays.open(
                    id,
                    caller,
                    Target::Session(session),
                    title,
                    Content::Text {
                        text: text.to_owned(),
                    },
                )?,
                "show" => self.overlays.show(id, caller)?,
                "hide" => self.overlays.hide(id, caller)?,
                "close" => self.overlays.close(id, caller)?,
                "list" => {}
                _ => return Err("Unknown overlay operation".into()),
            }
            Ok(self.overlays.list(caller))
        })();
        cx.notify();
        match result {
            Ok(overlays) => Answer::Overlays { overlays },
            Err(because) => Answer::Refused { because },
        }
    }
    pub(crate) fn dismiss_overlay(
        &mut self,
        id: &str,
        owner: &str,
        close: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !super::server::embedded(cx)
            && let Some(entry) = self.overlays.get(id)
            && matches!(entry.target, Target::Session(_))
            && matches!(entry.content, Content::Text { .. })
        {
            let (answer, _) = std::sync::mpsc::channel();
            self.request_server_overlay(
                (if close { "close" } else { "hide" }, id, "", ""),
                Some(owner),
                answer,
                cx,
            );
            return;
        }
        if let Some(entry) = self.overlays.get(id)
            && let Content::Terminal { job } = entry.content
            && self.terminal_jobs.server_job(&job).is_some()
        {
            use guild_session::server::client::NativeJobAction;
            if let Err(error) = self.request_native_terminal(
                job,
                if close {
                    NativeJobAction::Close
                } else {
                    NativeJobAction::Hide
                },
                cx,
            ) {
                self.warn(error);
            }
            return;
        }
        if let Some(entry) = self.overlays.get(id)
            && let Content::Terminal { job } = entry.content
        {
            let _ = self.terminal_jobs.present(
                &job,
                Some(entry.target.clone()),
                if close {
                    guild_session::terminal_job::Presentation::Closed
                } else {
                    guild_session::terminal_job::Presentation::Hidden
                },
            );
        }
        if close {
            let _ = self.overlays.close(id, owner);
        } else {
            let _ = self.overlays.hide(id, owner);
        }
        let mut handles = self.overlay_focus.borrow_mut();
        if let Some(focus) = handles.get_mut(id) {
            focus.presentation.gesture = None;
        }
        if let Some(focus) = handles.get_mut(id)
            && focus.handle.contains_focused(window, cx)
        {
            if let Some(previous) = focus.previous.take() {
                previous.focus(window, cx);
            } else {
                self.focusing_front = true;
            }
        }
        if close {
            handles.remove(id);
        }
        cx.notify();
    }
}

impl Focus {
    pub(crate) fn new(
        handle: gpui::FocusHandle,
        width: f32,
        height: f32,
        large_width: f32,
        large_height: f32,
        minimum: [[f32; 2]; 2],
    ) -> Self {
        Self {
            terminal_geometry_set: false,
            handle,
            previous: None,
            pending_show: None,
            presentation: crate::observer::Presentation::new(
                crate::observer::Geometry {
                    x: f32::MAX,
                    y: 0.,
                    width,
                    height,
                },
                crate::observer::Geometry {
                    x: f32::MAX,
                    y: 0.,
                    width: large_width,
                    height: large_height,
                },
                minimum,
            ),
            viewport: Default::default(),
        }
    }
}
