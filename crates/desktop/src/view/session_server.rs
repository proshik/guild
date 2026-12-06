use super::menu::{Anchor, Deed, Entry, Label, Target};
use super::tooltip::Hint as _;
use crate::{
    Body, Root,
    i18n::{Text, Ui},
    root::server::{self, Connection, Restarted},
    theme,
};
use gpui::{AnyElement, Context, FocusHandle, MouseButton, Window, div, prelude::*, rgb};
use gpui_component::{
    Disableable,
    button::{Button, ButtonCustomVariant, ButtonVariants},
};
use guild_session::server::{client::Inventory, local::Mode};

pub(crate) fn mode_label(mode: Option<Mode>, ui: Ui) -> &'static str {
    ui.text(match mode {
        Some(Mode::Standalone) => Text::TerminalModeStandalone,
        Some(Mode::ExperimentalServer) => Text::TerminalModeServer,
        None => Text::TerminalModeUnknown,
    })
}

fn status_label(status: &Connection) -> Text {
    match status {
        Connection::Connecting => Text::ServerConnecting,
        Connection::Running { .. } => Text::ServerRunning,
        Connection::Unverified(_) => Text::ServerUnverified,
    }
}

pub(crate) struct Prompt {
    phase: Phase,
    focus: [FocusHandle; 2],
    previous: Option<FocusHandle>,
    changed: bool,
}

enum Phase {
    Checking(Option<Mode>),
    Mode(Mode, Vec<String>),
    Restart(Inventory),
    Restarting,
}

impl Root {
    pub(crate) fn terminal_mode_hint(&self, cx: &gpui::App) -> String {
        let (active, next) = server::modes(cx);
        let ui = self.ui();
        let mut hint = if active == next {
            ui.text(Text::TerminalModeHint).to_owned()
        } else {
            format!(
                "{}: {}. {}: {}.",
                ui.text(Text::TerminalModeActive),
                mode_label(active, ui),
                ui.text(Text::TerminalModeNext),
                mode_label(next, ui)
            )
        };
        if [active, next].contains(&Some(Mode::ExperimentalServer)) {
            hint.push('\n');
            hint.push_str(ui.text(Text::TerminalModeLimit));
        }
        hint
    }

    pub(crate) fn render_session_server_trigger(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let status = server::connection(cx)?;
        let theme = self.theme;
        let ui = self.ui();
        let title = format!(
            "{}: {}",
            ui.text(Text::SessionServer),
            ui.text(status_label(&status))
        );
        let open = self.menu_over(|target| *target == Target::SessionServer);
        let at = std::rc::Rc::new(std::cell::Cell::new(gpui::Bounds::default()));
        let measured = at.clone();
        Some(
            div()
                .id("titlebar-session-server")
                .debug_selector(|| "titlebar-session-server".into())
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .size(theme::space::STATUS_BUTTON)
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .relative()
                .rounded_full()
                .border_1()
                .border_color(theme::card_outline(theme))
                .bg(rgb(theme.surface.card))
                .cursor_pointer()
                .hover(|button| button.bg(theme::control_hover(theme, theme.surface.card)))
                .role(gpui::Role::Button)
                .aria_label(title.clone())
                .when(!open, |button| {
                    button.hint_delay().tooltip(move |_, app| {
                        app.new(|_| super::tooltip::Tooltip::text(title.clone(), theme))
                            .into()
                    })
                })
                .child(
                    crate::icons::toolbar("ui/workspace-monitor.svg").text_color(rgb(
                        match status {
                            Connection::Unverified(_) => theme.accent.brass,
                            Connection::Connecting => theme.text.tertiary,
                            Connection::Running { .. } => theme.text.secondary,
                        },
                    )),
                )
                .child(
                    gpui::canvas(move |bounds, _, _| measured.set(bounds), |_, _, _, _| {})
                        .absolute()
                        .size_full(),
                )
                .on_click(cx.listener(move |root, _, window, cx| {
                    if root.menu_over(|target| *target == Target::SessionServer) {
                        root.close_context_menu(window, cx);
                    } else {
                        root.open_menu(Target::SessionServer, Anchor::Below(at.get()), window, cx);
                    }
                }))
                .into_any_element(),
        )
    }

    pub(crate) fn session_server_menu(&self, cx: &gpui::App) -> Vec<Entry> {
        let Some(status) = server::connection(cx) else {
            return Vec::new();
        };
        let ui = self.ui();
        let mut rows = vec![
            Entry::Heading(Label::Text(Text::SessionServer)),
            Entry::Note(Label::Named(ui.text(status_label(&status)).to_owned())),
        ];
        match status {
            Connection::Running { .. } => rows.push(Entry::Item(
                Text::ServerRestartMenu,
                Deed::SessionServerRestart,
            )),
            Connection::Unverified(_) => rows.push(Entry::Item(
                Text::ServerOpenRecovery,
                Deed::SessionServerRecovery,
            )),
            Connection::Connecting => (),
        }
        rows
    }

    pub(crate) fn open_session_server_recovery(&mut self, cx: &mut Context<Self>) {
        if matches!(server::connection(cx), Some(Connection::Unverified(_))) {
            self.session_server_recovery = true;
            cx.notify();
        }
    }

    pub(crate) fn choose_terminal_mode(
        &mut self,
        mode: Mode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (active, next) = server::modes(cx);
        if next == Some(mode) {
            return;
        }
        if active == Some(Mode::ExperimentalServer)
            && mode == Mode::Standalone
            && matches!(server::connection(cx), Some(Connection::Running { .. }))
        {
            self.ask_server_inventory(Some(mode), window, cx);
        } else if active == Some(Mode::Standalone) && mode == Mode::ExperimentalServer {
            let names = self.embedded_session_names(cx);
            if names.is_empty() {
                self.save_next_terminal_mode(mode, cx);
            } else {
                self.show_server_prompt(Phase::Mode(mode, names), window, cx);
            }
        } else {
            self.save_next_terminal_mode(mode, cx);
        }
    }

    fn affected(
        &self,
        inventory: &Inventory,
        include_unverified: bool,
        cx: &Context<Self>,
    ) -> Vec<String> {
        inventory
            .sessions
            .iter()
            .filter(|entry| include_unverified || entry.running || entry.closing)
            .map(|entry| {
                self.terminal_work_name(entry.terminal.session, cx)
                    .unwrap_or_else(|| entry.name.clone())
            })
            .collect()
    }

    fn terminal_work_name(
        &self,
        session: guild_session::SessionId,
        cx: &Context<Self>,
    ) -> Option<String> {
        self.tabs.iter().find_map(|tab| {
            let body = tab.bodies().find(|body| body.session() == Some(session))?;
            self.session_body_name(body)
                .or_else(|| self.column_tab_face(tab, cx).map(|(_, _, title)| title))
        })
    }

    fn embedded_session_names(&self, cx: &Context<Self>) -> Vec<String> {
        let mut names: Vec<_> = self
            .tabs
            .iter()
            .flat_map(|tab| tab.bodies())
            .filter_map(|body| {
                let live = match body {
                    Body::Terminal { facts, .. } => !facts.exited(),
                    Body::PendingPi { .. } => true,
                    _ => false,
                };
                live.then(|| {
                    body.session()
                        .and_then(|session| self.terminal_work_name(session, cx))
                        .unwrap_or_else(|| self.ui().text(Text::Terminal).into())
                })
            })
            .collect();
        names.extend(
            self.terminal_jobs
                .receipts()
                .into_iter()
                .filter(|job| !job.state.is_terminal())
                .map(|job| job.title),
        );
        names.extend(
            self.runs
                .values()
                .flat_map(|tabs| tabs.entries())
                .filter(|run| !run.value.state.is_over())
                .map(|run| run.invocation.title()),
        );
        names.extend(
            self.panel_terminals
                .values()
                .flat_map(|tabs| tabs.entries())
                .filter(|entry| !entry.value.read(cx).exited())
                .map(|entry| format!("{} {}", self.ui().text(Text::PanelTerminal), entry.id)),
        );
        names
    }

    pub(crate) fn ask_session_server_restart(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if matches!(server::connection(cx), Some(Connection::Running { .. })) {
            self.ask_server_inventory(None, window, cx);
        }
    }

    fn ask_server_inventory(
        &mut self,
        mode: Option<Mode>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let reply = match server::request_inventory(cx) {
            Ok(reply) => reply,
            Err(error) => {
                self.fail(error);
                cx.notify();
                return;
            }
        };
        let focus = self.show_server_prompt(Phase::Checking(mode), window, cx);
        cx.spawn_in(window, async move |root, cx| {
            let result = reply.await;
            let _ = root.update_in(cx, |root, window, cx| {
                if !root
                    .session_server_prompt
                    .as_ref()
                    .is_some_and(|prompt| prompt.focus[0] == focus)
                {
                    return;
                }
                match result {
                    Ok(Ok(inventory)) => {
                        let phase = if let Some(mode) = mode {
                            let names = root.affected(&inventory, false, cx);
                            if names.is_empty() {
                                root.close_server_prompt(window, cx);
                                root.save_next_terminal_mode(mode, cx);
                                return;
                            }
                            Phase::Mode(mode, names)
                        } else {
                            Phase::Restart(inventory)
                        };
                        root.session_server_prompt.as_mut().unwrap().phase = phase;
                    }
                    other => {
                        root.close_server_prompt(window, cx);
                        root.fail(
                            other
                                .ok()
                                .and_then(Result::err)
                                .unwrap_or_else(|| server::UNAVAILABLE.into()),
                        );
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn show_server_prompt(
        &mut self,
        phase: Phase,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> FocusHandle {
        self.put_fields_away();
        let previous = window.focused(cx);
        let focus = [cx.focus_handle(), cx.focus_handle()];
        window.focus(&focus[0], cx);
        let cancel = focus[0].clone();
        self.session_server_prompt = Some(Prompt {
            phase,
            focus,
            previous,
            changed: false,
        });
        cx.notify();
        cancel
    }

    fn close_server_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(prompt) = self.session_server_prompt.take() {
            if let Some(previous) = prompt.previous {
                window.focus(&previous, cx);
            } else {
                self.refocus(window, cx);
            }
            cx.notify();
        }
    }

    fn confirm_server_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(prompt) = self.session_server_prompt.as_mut() else {
            return;
        };
        match &prompt.phase {
            Phase::Mode(mode, _) => {
                let mode = *mode;
                self.close_server_prompt(window, cx);
                self.save_next_terminal_mode(mode, cx);
            }
            Phase::Restart(inventory)
                if matches!(server::connection(cx), Some(Connection::Running { .. })) =>
            {
                let reply = match server::request_restart(cx, inventory) {
                    Ok(reply) => reply,
                    Err(error) => {
                        self.fail(error);
                        cx.notify();
                        return;
                    }
                };
                prompt.phase = Phase::Restarting;
                let focus = prompt.focus[0].clone();
                window.focus(&focus, cx);
                cx.notify();
                cx.spawn_in(window, async move |root, cx| {
                    let result = reply.await;
                    let _ = root.update_in(cx, |root, window, cx| {
                        let Some(prompt) = root
                            .session_server_prompt
                            .as_mut()
                            .filter(|prompt| prompt.focus[0] == focus)
                        else {
                            return;
                        };
                        match result {
                            Ok(Ok(Restarted::Changed(inventory))) => {
                                prompt.phase = Phase::Restart(inventory);
                                prompt.changed = true;
                                window.focus(&prompt.focus[0], cx);
                            }
                            Ok(Ok(Restarted::Replacing)) => root.close_server_prompt(window, cx),
                            other => {
                                root.close_server_prompt(window, cx);
                                root.fail(
                                    other
                                        .ok()
                                        .and_then(Result::err)
                                        .unwrap_or_else(|| server::UNAVAILABLE.into()),
                                );
                            }
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
            _ => (),
        }
    }

    pub(crate) fn settle_session_server_prompt(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(prompt) = &self.session_server_prompt
            && !prompt.focus.iter().any(|focus| focus.is_focused(window))
        {
            window.focus(&prompt.focus[0], cx);
        }
    }

    pub(crate) fn session_server_prompt_key(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(prompt) = self.session_server_prompt.as_ref() else {
            return false;
        };
        if matches!(prompt.phase, Phase::Restarting) {
            return true;
        }
        let can_confirm = match prompt.phase {
            Phase::Mode(..) => true,
            Phase::Restart(_) => matches!(server::connection(cx), Some(Connection::Running { .. })),
            _ => false,
        };
        let at_confirm = prompt.focus[1].is_focused(window);
        match event.keystroke.key.as_str() {
            "escape" => self.close_server_prompt(window, cx),
            "tab" if can_confirm => window.focus(&prompt.focus[usize::from(!at_confirm)], cx),
            "enter" | "space"
                if !event.is_held
                    && !event.keystroke.modifiers.platform
                    && !event.keystroke.modifiers.control
                    && !event.keystroke.modifiers.alt =>
            {
                if at_confirm && can_confirm {
                    self.confirm_server_prompt(window, cx);
                } else if !at_confirm {
                    self.close_server_prompt(window, cx);
                }
            }
            _ => (),
        }
        true
    }

    pub(crate) fn render_session_server_prompt(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        use theme::worktree_confirmation as measure;
        let prompt = self.session_server_prompt.as_ref()?;
        let palette = self.theme;
        let ui = self.ui();
        let mode_title = |mode| {
            if mode == Mode::Standalone {
                Text::TerminalSwitchStandalone
            } else {
                Text::TerminalSwitchServer
            }
        };
        let (title, description, names, action) = match &prompt.phase {
            Phase::Checking(mode) => (
                mode.map_or(Text::ServerRestartTitle, mode_title),
                Text::ServerCheckingInventory,
                Vec::new(),
                None,
            ),
            Phase::Mode(mode, names) => (
                mode_title(*mode),
                if *mode == Mode::Standalone {
                    Text::TerminalSwitchServerHint
                } else {
                    Text::TerminalSwitchEmbeddedHint
                },
                names.clone(),
                Some((Text::TerminalSwitchNext, palette.accent.patina)),
            ),
            Phase::Restart(inventory) => (
                Text::ServerRestartTitle,
                Text::ServerRestartHint,
                self.affected(inventory, true, cx),
                matches!(server::connection(cx), Some(Connection::Running { .. }))
                    .then_some((Text::ServerRestart, palette.accent.rust)),
            ),
            Phase::Restarting => (
                Text::ServerRestartTitle,
                Text::ServerRestarting,
                Vec::new(),
                None,
            ),
        };
        let button = |id: &'static str, label: Text, focus: &FocusHandle| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .track_focus(focus)
                .role(gpui::Role::Button)
                .aria_label(ui.text(label))
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .h(measure::BUTTON)
                .px(measure::GAP)
                .rounded_full()
                .border_1()
                .border_color(theme::card_outline(palette))
                .cursor_pointer()
                .hover(|b| b.opacity(measure::HOVER))
                .focus(|b| b.border_color(rgb(palette.accent.patina)))
                .child(ui.text(label))
        };
        let card =
            super::popup::card_look(palette)
                .id("session-server-prompt")
                .debug_selector(|| "session-server-prompt".into())
                .role(gpui::Role::Dialog)
                .aria_label(ui.text(title))
                .occlude()
                .flex()
                .flex_col()
                .rounded(theme::radius::CARD)
                .w(measure::WIDTH)
                .max_w(self.viewport().width - gpui::px(self.rem_px(measure::WINDOW_INSET) * 2.))
                .p(measure::PADDING)
                .gap(theme::space::CARD_GAP)
                .text_size(theme::size::BODY)
                .line_height(measure::LINE)
                .text_color(rgb(palette.text.primary))
                .child(
                    div()
                        .text_size(theme::size::CARD_TITLE)
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(ui.text(title)),
                )
                .child(
                    div()
                        .text_color(rgb(palette.text.secondary))
                        .child(ui.text(description)),
                )
                .when(prompt.changed, |card| {
                    card.child(
                        div()
                            .text_color(rgb(palette.accent.brass))
                            .child(ui.text(Text::ServerInventoryChanged)),
                    )
                })
                .when(!names.is_empty(), |card| {
                    card.child(
                        div()
                            .id("session-server-affected")
                            .flex()
                            .flex_col()
                            .gap(measure::GAP)
                            .max_h(self.viewport().height / 3.)
                            .overflow_y_scroll()
                            .children(names.into_iter().map(|name| {
                                div()
                                    .flex()
                                    .flex_none()
                                    .items_center()
                                    .gap(theme::space::CARD_GAP)
                                    .h(measure::CONTEXT)
                                    .px(theme::space::CARD_GAP)
                                    .rounded(theme::radius::ROW)
                                    .bg(rgb(palette.surface.raised))
                                    .border_1()
                                    .border_color(theme::card_outline(palette))
                                    .child(
                                        crate::icons::toolbar("ui/workspace-terminal.svg")
                                            .text_color(rgb(palette.text.secondary)),
                                    )
                                    .child(div().min_w_0().truncate().child(name))
                            })),
                    )
                })
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap(theme::space::CARD_GAP)
                        .mt(theme::space::CARD_GAP)
                        .child(
                            button("session-server-cancel", Text::Cancel, &prompt.focus[0])
                                .when(matches!(prompt.phase, Phase::Restarting), |button| {
                                    button.opacity(0.5)
                                })
                                .on_click(cx.listener(|root, _, window, cx| {
                                    if !root.session_server_prompt.as_ref().is_some_and(|prompt| {
                                        matches!(prompt.phase, Phase::Restarting)
                                    }) {
                                        root.close_server_prompt(window, cx);
                                    }
                                })),
                        )
                        .when_some(action, |row, (label, ink)| {
                            row.child(
                                button("session-server-confirm", label, &prompt.focus[1])
                                    .bg(rgb(ink))
                                    .border_color(rgb(ink))
                                    .text_color(rgb(palette.surface.app))
                                    .focus(|button| button.border_color(rgb(palette.text.primary)))
                                    .on_click(cx.listener(|root, _, window, cx| {
                                        root.confirm_server_prompt(window, cx)
                                    })),
                            )
                        }),
                );
        let card = crate::actions::keymap::Named::ALL
            .iter()
            .fold(card, |card, action| {
                card.on_boxed_action(&*action.action(), |_, _, cx| cx.stop_propagation())
            });
        Some(
            gpui::deferred(
                gpui::anchored().position(gpui::Point::default()).child(
                    div()
                        .id("session-server-scrim")
                        .w(self.viewport().width)
                        .h(self.viewport().height)
                        .flex()
                        .items_center()
                        .justify_center()
                        .occlude()
                        .bg(gpui::black().opacity(measure::DIM))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                        .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
                        .child(card),
                ),
            )
            .priority(2)
            .into_any_element(),
        )
    }

    pub(crate) fn render_server_recovery(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let ui = self.ui();
        let palette = self.theme;
        let (title, description, detail, action) = if server::restore_blocked(cx) {
            (
                Text::TerminalRestoreBlocked,
                Some(Text::TerminalRestoreBlockedHint),
                None,
                Some((Text::TerminalRestoreCheck, true)),
            )
        } else {
            match server::connection(cx)? {
                Connection::Connecting => (Text::ServerConnecting, None, None, None),
                Connection::Unverified(detail) => {
                    let saved = server::modes(cx).1 == Some(Mode::Standalone);
                    (
                        Text::ServerRecoveryTitle,
                        Some(if saved {
                            Text::TerminalModeHint
                        } else {
                            Text::ServerRecoveryHint
                        }),
                        Some(detail),
                        (!saved).then_some((Text::TerminalUseStandalone, false)),
                    )
                }
                Connection::Running { .. } => return None,
            }
        };
        Some(
            div()
                .id("session-server-recovery")
                .debug_selector(|| "session-server-recovery".into())
                .size_full()
                .flex()
                .flex_1()
                .min_h_0()
                .min_w_0()
                .items_center()
                .justify_center()
                .p(theme::space::CARD_PADDING)
                .child(
                    super::popup::card_look(palette)
                        .w(theme::session_server::RECOVERY_WIDTH)
                        .max_w_full()
                        .flex()
                        .flex_col()
                        .gap(theme::space::CARD_GAP)
                        .p(theme::space::CARD_PADDING)
                        .rounded(theme::radius::CARD)
                        .text_size(theme::size::BODY)
                        .text_color(rgb(palette.text.primary))
                        .child(
                            div()
                                .text_size(theme::size::CARD_TITLE)
                                .child(ui.text(title)),
                        )
                        .when_some(description, |card, text| {
                            card.child(
                                div()
                                    .text_size(theme::size::META)
                                    .text_color(rgb(palette.text.tertiary))
                                    .child(ui.text(text)),
                            )
                        })
                        .when_some(detail, |card, detail| {
                            card.child(
                                div()
                                    .truncate()
                                    .text_size(theme::size::META)
                                    .text_color(rgb(palette.text.tertiary))
                                    .child(detail),
                            )
                        })
                        .when_some(action, |card, (label, check)| {
                            card.child(
                                div().flex().justify_end().child(
                                    Button::new("session-server-recovery-action")
                                        .custom(
                                            ButtonCustomVariant::new(cx)
                                                .color(rgb(palette.surface.raised).into())
                                                .foreground(rgb(palette.accent.patina).into())
                                                .hover(
                                                    theme::control_hover(
                                                        palette,
                                                        palette.surface.raised,
                                                    )
                                                    .into(),
                                                )
                                                .active(rgb(palette.surface.raised).into()),
                                        )
                                        .border_1()
                                        .border_color(theme::card_outline(palette))
                                        .label(ui.text(label))
                                        .disabled(server::changing_backend(cx))
                                        .on_click(cx.listener(move |root, _, _, cx| {
                                            if check {
                                                root.check_terminal_restore(cx);
                                            } else {
                                                root.save_next_terminal_mode(Mode::Standalone, cx);
                                            }
                                        })),
                                ),
                            )
                        }),
                )
                .into_any_element(),
        )
    }
}
