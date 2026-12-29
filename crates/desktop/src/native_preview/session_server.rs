use crate::{Body, DesktopStartup, Root, root, system::window_probe::Observer};
use anyhow::{Context as _, ensure};
use gpui::{
    App, AppContext, Bounds, Entity, Keystroke, Window, WindowBounds, WindowOptions, px, size,
};
use guild_session::{
    Desk, Runs,
    server::local::{Mode, StateDirectory},
};
use std::time::{Duration, Instant};

pub fn run(from_menu: bool) -> anyhow::Result<()> {
    let state = crate::paths::state_dir();
    let fixture = state.join("fixture");
    ensure!(
        state.is_absolute()
            && state.canonicalize()? == state
            && fixture.canonicalize()? == fixture
            && std::env::current_dir()? == fixture
            && std::env::var("GUILD_NO_GLOBAL_HOOKS").as_deref() == Ok("1")
            && std::env::var("SHELL").as_deref() == Ok("/bin/sh")
            && std::env::var_os("HOME").as_deref() == Some(state.join("home").as_os_str())
            && std::fs::read_to_string(state.join(".owned-session-server-preview"))?
                == "Guild isolated session server preview\n",
        "Use a marked disposable state, project, home and shell"
    );
    let manual = state.join("manual-menu").is_file();
    ensure!(!from_menu || manual, "Open requires the manual menu trial");
    let commands = manual && state.join("api-trial").is_file();
    if commands {
        use std::os::unix::fs::PermissionsExt as _;
        ensure!(
            state.starts_with("/private/tmp")
                && state.join("bin").canonicalize()? == state.join("bin")
                && fixture.join(".owned-gld-012-fixture").is_file()
                && std::env::var_os("PATH").is_some_and(
                    |path| std::env::split_paths(&path).next() == Some(state.join("bin"))
                )
                && guild_session::HarnessKind::ALL.iter().all(|h| {
                    state
                        .join("bin")
                        .join(h.program())
                        .symlink_metadata()
                        .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o100 != 0)
                }),
            "API trial requires a private directory and all four stand-ins"
        );
    }
    let launch_settings = if commands {
        Some(
            guild_session::Store::<guild_session::Settings>::new(state.join("settings.json"))
                .load()?,
        )
    } else {
        None
    };
    let survey = state.join("survey").is_file();
    if !commands && !survey && !from_menu {
        let writer = StateDirectory::open(&state)?.writer()?;
        ensure!(
            writer.mode()? == Mode::ExperimentalServer,
            "Choose experimental server for the trial"
        );
    }
    ensure!(
        manual || crate::system::window_probe::permissions() == (true, true),
        "Screen Recording and Accessibility are required"
    );
    let updater = if !manual && state.join("probe-update").is_file() {
        let executable = std::env::current_exe()?;
        let app = crate::update::running_bundle(&executable)
            .context("updater preview requires a bundle")?;
        ensure!(
            app.starts_with(&state),
            "updater preview must own the bundle"
        );
        Some(guild_session::update::bundle::info(&app).map_err(anyhow::Error::msg)?)
    } else {
        None
    };
    let startup = if from_menu {
        DesktopStartup::from_menu(&state)
    } else {
        DesktopStartup::qualify(&state)
    }
    .map_err(|error| anyhow::anyhow!(error))?;
    let restore_layout = state.join("restore-layout").is_file()
        || manual && crate::paths::workspace_file().is_file();
    let (desk, project) = if restore_layout {
        let desk = crate::load_desk();
        let project = desk.active_project().context("saved active project")?;
        ensure!(
            desk.project(project)
                .is_some_and(|project| project.path == fixture),
            "saved project must be the owned fixture"
        );
        (desk, project)
    } else {
        let mut desk = Desk::default();
        let project = desk.open_in(desk.active_workspace(), &fixture);
        desk.look_at(Some(project), None);
        (desk, project)
    };
    crate::logging::start();
    gpui_kit::application()
        .with_assets(crate::icons::Icons)
        .run(move |cx: &mut App| {
            startup.install(cx);
            crate::system::install_should_terminate();
            crate::fonts::register(cx);
            crate::editor::init(cx);
            crate::actions::install(cx);
            let root = cx.new(|cx| {
                let mut root = Root::diagnostic(desk, state.clone(), cx);
                if manual {
                    crate::menu::install(crate::i18n::Ui(root.settings.language), &[], cx);
                }
                root.settings.copy_on_select = false;
                if let Some(settings) = launch_settings.as_ref() {
                    root.settings.launch_prefixes = settings.launch_prefixes.clone();
                    root.settings.launch_arguments = settings.launch_arguments.clone();
                    root.settings.development_workflows = true;
                    root.attach_test_hooks(&state.join("trial-hooks"));
                    root.resolve_project_identity(project, false, cx);
                }
                if restore_layout {
                    root.restore_tabs(cx);
                }
                if let Some(info) = updater.clone() {
                    root.enable_updater().expect("owned update worker");
                    root.set_running_update_info(Some(info));
                }
                root
            });
            let display = cx
                .displays()
                .into_iter()
                .min_by_key(|d| d.bounds().size.width);
            let mut bounds = display
                .as_ref()
                .map(|d| d.visible_bounds())
                .unwrap_or_else(|| Bounds::centered(None, size(px(1000.), px(640.)), cx));
            bounds.size = size(px(1000.), px(640.));
            let handle = cx
                .open_window(
                    WindowOptions {
                        window_bounds: Some(WindowBounds::Windowed(bounds)),
                        display_id: display.map(|d| d.id()),
                        focus: false,
                        titlebar: Some(gpui::TitlebarOptions {
                            title: Some("Guild Session Server Trial".into()),
                            appears_transparent: true,
                            ..Default::default()
                        }),
                        ..Default::default()
                    },
                    |window, cx| {
                        if manual {
                            root.update(cx, |root, cx| root.watch_manual_server(window, cx));
                            let asking = root.clone();
                            window.on_window_should_close(cx, move |window, cx| {
                                asking.update(cx, |root, cx| root.may_close_window(window, cx))
                            });
                        }
                        cx.new(|cx| gpui_component::Root::new(root.clone(), window, cx))
                    },
                )
                .unwrap();
            if commands {
                let trial = root.clone();
                let finish = state.join(format!("finish-{}", std::process::id()));
                let ide = state.join("home/.claude/ide");
                let mut announced = restore_layout || root::server::embedded(cx);
                cx.spawn(async move |cx| {
                    let mut opened = restore_layout;
                    let deadline = Instant::now() + Duration::from_secs(150);
                    loop {
                        let marker = finish.clone();
                        let directory = ide.clone();
                        let (stop, ready) = cx
                            .background_executor()
                            .spawn(async move {
                                (
                                    marker.is_file(),
                                    announced
                                        || std::fs::read_dir(directory).is_ok_and(|entries| {
                                            entries.flatten().any(|entry| {
                                                entry
                                                    .path()
                                                    .extension()
                                                    .is_some_and(|ext| ext == "lock")
                                            })
                                        }),
                                )
                            })
                            .await;
                        if stop || Instant::now() >= deadline {
                            break;
                        }
                        announced = ready;
                        trial.update(cx, |root, cx| {
                            root.poll_git(cx);
                            root.poll_status(cx);
                            root.sync_from_views(cx);
                            if !opened
                                && announced
                                && root.repository_identity(project).is_some()
                                && (root::server::embedded(cx)
                                    || matches!(
                                        root::server::connection(cx),
                                        Some(root::server::Connection::Running { .. })
                                    ))
                            {
                                opened = true;
                                root.open_tab(project, Runs::Shell, cx);
                                root.open_tab(
                                    project,
                                    Runs::Claude(guild_session::SessionMode::Terminal),
                                    cx,
                                );
                            }
                        });
                        cx.background_executor()
                            .timer(Duration::from_millis(50))
                            .await;
                    }
                    cx.update(crate::quit);
                })
                .detach();
            }
            if manual {
                let quitting = root.clone();
                cx.on_action(move |_: &crate::actions::Quit, cx: &mut App| {
                    let quitting = quitting.clone();
                    cx.defer(move |cx| {
                        if handle
                            .update(cx, |_, window, cx| {
                                quitting.update(cx, |root, cx| root.may_close_window(window, cx))
                            })
                            .unwrap_or(true)
                        {
                            crate::quit(cx);
                        }
                    });
                });
                cx.on_window_closed(move |cx, _| {
                    if cx.windows().is_empty() {
                        crate::quit(cx);
                    }
                })
                .detach();
                return;
            }
            let handle = gpui::AnyWindowHandle::from(handle);
            let observer = handle
                .update(cx, |_, window, _| Observer::new(window).unwrap())
                .unwrap();
            println!("window process {}", std::process::id());
            cx.spawn(async move |cx| {
                let result: anyhow::Result<()> = async {
                    wait_for(
                        cx,
                        || Ok(state.join("drive").is_file()),
                        Duration::from_secs(90),
                    )
                    .await
                    .context("waiting for owned window capture")?;
                    if survey {
                        return inspect_ui(cx, handle, &observer, &root, project, &state).await;
                    }
                    handle.update(cx, |_, _, cx| {
                        visible(&observer)?;
                        root.update(cx, |root, cx| root.open_tab(project, Runs::Shell, cx));
                        Ok::<(), anyhow::Error>(())
                    })??;
                    let first = wait_geometry(cx, &root, None).await?;
                    handle.update(cx, |_, window, cx| {
                        visible(&observer)?;
                        let focus = root
                            .read(cx)
                            .active_body()
                            .and_then(|body| body.focus_handle(cx))
                            .context("terminal focus")?;
                        focus.focus(window, cx);
                        Ok::<(), anyhow::Error>(())
                    })??;
                    cx.background_executor()
                        .timer(Duration::from_millis(150))
                        .await;
                    handle.update(cx, |_, window, cx| drive(&observer, window, cx, "before"))??;
                    wait_for(
                        cx,
                        || Ok(fixture.join("before").is_file()),
                        Duration::from_secs(6),
                    )
                    .await
                    .context("shell did not execute the first command")?;
                    handle.update(cx, |_, window, _| {
                        visible(&observer)?;
                        window.resize(size(px(800.), px(500.)));
                        Ok::<(), anyhow::Error>(())
                    })??;
                    let resized = wait_geometry(cx, &root, Some(first)).await?;
                    handle
                        .update(cx, |_, window, cx| drive(&observer, window, cx, "resized"))??;
                    wait_for(
                        cx,
                        || Ok(fixture.join("resized").is_file()),
                        Duration::from_secs(6),
                    )
                    .await
                    .context("shell did not answer after resize")?;
                    handle.update(cx, |_, _, cx| {
                        visible(&observer)?;
                        root::server::interrupt_preview_connection(cx);
                        Ok::<(), anyhow::Error>(())
                    })??;
                    wait_for(
                        cx,
                        || Ok(cx.update(|cx| geometry(&root, cx).is_none())),
                        Duration::from_secs(6),
                    )
                    .await
                    .context("connection did not become stale")?;
                    let reconnected = wait_geometry(cx, &root, None).await?;
                    ensure!(resized == reconnected, "reattach changed the geometry");
                    handle.update(cx, |_, window, cx| {
                        drive(&observer, window, cx, "reattached")
                    })??;
                    wait_for(
                        cx,
                        || Ok(fixture.join("reattached").is_file()),
                        Duration::from_secs(6),
                    )
                    .await
                    .context("shell did not answer after reattach")?;
                    for (label, grid) in [
                        ("before", first),
                        ("resized", resized),
                        ("reattached", reconnected),
                    ] {
                        let evidence = std::fs::read_to_string(fixture.join(label))?;
                        let mut values = evidence.split_whitespace();
                        let pid = values.next().context("PTY pid")?;
                        let rows = values.next().context("PTY rows")?.parse::<u16>()?;
                        let cols = values.next().context("PTY columns")?.parse::<u16>()?;
                        ensure!(
                            [cols, rows] == grid,
                            "PTY size and Desktop grid differ at {label}"
                        );
                        let first_pid = std::fs::read_to_string(fixture.join("before"))?;
                        ensure!(
                            first_pid.split_whitespace().next() == Some(pid),
                            "shell PID changed at {label}"
                        );
                        println!("{label}: shell {pid}, {cols} columns by {rows} rows");
                    }
                    Ok(())
                }
                .await;
                println!("session server native trial: {result:?}");
                let _ = wait_for(
                    cx,
                    || Ok(state.join("finish").is_file()),
                    Duration::from_secs(60),
                )
                .await;
                cx.update(crate::quit);
            })
            .detach();
        });
    Ok(())
}

async fn inspect_ui(
    cx: &mut gpui::AsyncApp,
    handle: gpui::AnyWindowHandle,
    observer: &Observer,
    root: &Entity<Root>,
    project: guild_session::ProjectId,
    state: &std::path::Path,
) -> anyhow::Result<()> {
    for sequence in 0..128 {
        let request = state.join(format!("event.{sequence}"));
        wait_for(
            cx,
            || Ok(request.is_file() || state.join("finish").is_file()),
            Duration::from_secs(120),
        )
        .await?;
        if state.join("finish").is_file() {
            return Ok(());
        }
        let event = std::fs::read_to_string(request)?;
        let result = handle.update(cx, |_, window, cx| {
            use gpui::{MouseButton::{Left, Right}, PlatformInput};
            visible(observer)?;
            let mut words = event.split_whitespace();
            let verb = words.next().context("empty gesture")?;
            match verb {
                "down" | "up" | "move" | "drag" | "wheel" => {
                    let mut coord = || -> anyhow::Result<gpui::Pixels> {
                        let value: f32 = words.next().context("missing coordinate")?.parse()?;
                        ensure!(value.is_finite() && value >= 0., "invalid coordinate");
                        Ok(px(value))
                    };
                    let position = gpui::point(coord()?, coord()?);
                    ensure!(position.x < window.viewport_size().width && position.y < window.viewport_size().height, "gesture outside owned view");
                    let detail = words.next();
                    let modifiers = gpui::Modifiers { platform: detail == Some("cmd"), ..Default::default() };
                    let button = if detail == Some("right") { Right } else { Left };
                    let input = match verb {
                        "down" => PlatformInput::MouseDown(gpui::MouseDownEvent { button, position, click_count: 1, modifiers, ..Default::default() }),
                        "up" => PlatformInput::MouseUp(gpui::MouseUpEvent { button, position, click_count: 1, modifiers }),
                        "wheel" => {
                            let lines: f32 = detail.context("missing scroll delta")?.parse()?;
                            ensure!(lines.is_finite() && lines.abs() <= 100., "invalid scroll delta");
                            PlatformInput::ScrollWheel(gpui::ScrollWheelEvent { position, delta: gpui::ScrollDelta::Lines(gpui::point(0., lines)), ..Default::default() })
                        }
                        _ => PlatformInput::MouseMove(gpui::MouseMoveEvent { position, pressed_button: (verb == "drag").then_some(Left), modifiers }),
                    };
                    window.dispatch_event(input, cx);
                }
                "key" => {
                    let key = Keystroke::parse(words.next().context("missing key")?).map_err(|error| anyhow::anyhow!("{error:?}"))?;
                    window.dispatch_keystroke(key, cx);
                }
                "shell" => { root.update(cx, |root, cx| root.open_tab(project, Runs::Shell, cx)); }
                "settings" => {
                    let section = match words.next() {
                        Some("appearance") => crate::view::settings::Section::Appearance,
                        Some("terminal") => crate::view::settings::Section::Terminal,
                        Some("updates") if state.join("probe-update").is_file() => crate::view::settings::Section::Updates,
                        _ => anyhow::bail!("unknown settings section"),
                    };
                    root.update(cx, |root, cx| root.open_settings_at(section, cx));
                }
                "update" if state.join("probe-update").is_file() => {
                    let expected = words.next().context("expected fixture build")?.parse()?;
                    let outcome = root.update(cx, |root, cx| root.approve_updater_fixture(expected, cx)).map_err(anyhow::Error::msg)?;
                    return Ok(format!("submitted={outcome}"));
                }
                "update-status" if state.join("probe-update").is_file() => {
                    root.update(cx, |root, cx| root.poll_update(cx));
                    let current = root.read(cx);
                    return Ok(format!("ready={} installing={} failure={:?}", current.update_download_ready(), current.update_installing(), current.update_failure()));
                }
                "poll-link" => root.update(cx, |root, cx| root.poll_links(window, cx)),
                "fixture" => {
                    let command = match words.next() {
                        Some("quiet") => "stty -echo; PS1='$ '; printf 'ready\\n' > quiet",
                        Some("agent") => "/bin/sh ./stand-in.sh",
                        Some("stale") => "printf 'unexpected\\n' > stale-input",
                        Some("input-probe") => "/usr/bin/python3 -I ./input-probe.py",
                        _ => anyhow::bail!("unknown fixture command"),
                    };
                    type_text(window, cx, command, true)?;
                }
                "paste-probe" => {
                    use gpui::Focusable;
                    let text = match words.next() {
                        Some("before") => "GLD011-live-before".into(),
                        Some("stale") => "GLD011-rejected-stale".into(),
                        Some("after") => "GLD011-live-after".into(),
                        Some("large") => "x".repeat(20 * 1024),
                        _ => anyhow::bail!("unknown paste fixture"),
                    };
                    let Some(Body::Terminal { view, .. }) = root.read(cx).active_body() else { anyhow::bail!("no terminal"); };
                    let view = view.clone();
                    ensure!(view.read(cx).focus_handle(cx).is_focused(window), "Paste fixture requires terminal focus");
                    view.update(cx, |view, _| view.probe_clipboard = Some((text, false)));
                    let found = window.dispatch_keystroke(Keystroke::parse("cmd-v").unwrap(), cx);
                    let read = view.update(cx, |view, _| view.probe_clipboard.take().is_some_and(|(_, read)| read));
                    ensure!(found && read, "terminal Paste did not read the fixture clipboard");
                    return Ok("fixture clipboard read by Paste".into());
                }
                "find-needle" => type_text(window, cx, "GLD011_NEEDLE", false)?,
                "paint" => {
                    let sample = match words.next() {
                        Some("cat") => (1, "cat"),
                        Some("build") => (2, "build"),
                        _ => anyhow::bail!("unknown paint stream"),
                    };
                    ensure!(state.join("fixture").join(sample.1).is_file(), "missing paint stream");
                    crate::native_preview::resource_probe::arm_paint_latency(sample.0);
                    type_text(window, cx, &format!("/bin/cat {}; printf 'ACK %06d\\n' {}", sample.1, sample.0), true)?;
                }
                "stamp" => {
                    let label = match words.next() {
                        Some("first-before") => "first-before",
                        Some("second-before") => "second-before",
                        Some("first-after") => "first-after",
                        Some("second-after") => "second-after",
                        _ => anyhow::bail!("unknown shell stamp"),
                    };
                    drive(observer, window, cx, label)?;
                }
                "wait-shell" => {
                    let mut text = Keystroke::parse("a").unwrap();
                    text.key_char = Some("printf '%s\\n' \"$$\" > waiter; while [ ! -f release-waiter ]; do /bin/sleep .1; done; exit".into());
                    ensure!(window.dispatch_keystroke(text, cx), "shell did not receive text");
                    ensure!(window.dispatch_keystroke(Keystroke::parse("enter").unwrap(), cx), "shell did not receive Enter");
                }
                "layout" => {
                    let current = root.read(cx);
                    let tab = current.tabs.iter().find(|tab| Some(tab.id) == current.active_tab).context("no active tab")?;
                    let pane = tab.panes.focused();
                    let kind = match tab.panes.body_of(pane) {
                        Some(Body::Broken { .. }) => "blocked",
                        Some(Body::Terminal { view, .. }) if view.read(cx).process_id().is_some() => "embedded",
                        Some(Body::Terminal { .. }) => "remote",
                        _ => "other",
                    };
                    return Ok(format!("tab={:?} pane={pane:?} kind={kind}", tab.id));
                }
                "selection" => {
                    let Some(Body::Terminal { view, .. }) = root.read(cx).active_body() else { anyhow::bail!("no terminal"); };
                    let (scroll, selection) = view.read(cx).probe_interaction_state();
                    return Ok(format!("selection={selection} scroll={scroll}"));
                }
                "disconnect" => root::server::interrupt_preview_connection(cx),
                "native-quit" => {
                    let current = root.read(cx);
                    ensure!(current.tabs.is_empty() && current.panel_terminals.is_empty(), "native Quit fixture requires an empty window");
                    cx.quit();
                }
                "status" => (),
                _ => anyhow::bail!("unknown gesture"),
            }
            Ok::<_, anyhow::Error>(format!("mode={:?} status={:?} grid={:?}", root::server::modes(cx), root::server::connection(cx), geometry(root, cx)))
        })?;
        std::fs::write(
            state.join(format!("reply.{sequence}")),
            format!("{result:?}\n"),
        )?;
        result?;
        if event.trim() == "native-quit" {
            let deadline = Instant::now() + Duration::from_secs(5);
            while Instant::now() < deadline {
                cx.background_executor()
                    .timer(Duration::from_millis(20))
                    .await;
                handle.update(cx, |_, window, cx| {
                    root.update(cx, |root, cx| root.settle_quit(window, cx));
                })?;
            }
            anyhow::bail!("native Quit did not terminate the fixture");
        }
    }
    anyhow::bail!("too many preview gestures")
}

fn visible(observer: &Observer) -> anyhow::Result<()> {
    let native = observer.sample();
    ensure!(
        native.visible && !native.occluded && !native.key,
        "the owned window is not safe to drive: {native:?}"
    );
    Ok(())
}

fn drive(
    observer: &Observer,
    window: &mut Window,
    cx: &mut App,
    label: &'static str,
) -> anyhow::Result<()> {
    visible(observer)?;
    let command = format!(
        "{{ printf '%s ' \"$$\"; /bin/stty size; }} > {label}.tmp && /bin/mv {label}.tmp {label} && printf 'GLD011 %s\\n' {label}"
    );
    type_text(window, cx, &command, true)
}

fn type_text(window: &mut Window, cx: &mut App, text: &str, enter: bool) -> anyhow::Result<()> {
    let mut key = Keystroke::parse("a").unwrap();
    key.key_char = Some(text.into());
    ensure!(
        window.dispatch_keystroke(key, cx),
        "the fixture did not accept text"
    );
    if enter {
        ensure!(
            window.dispatch_keystroke(Keystroke::parse("enter").unwrap(), cx),
            "the fixture did not accept Return"
        );
    }
    Ok(())
}

fn geometry(root: &Entity<Root>, cx: &App) -> Option<[u16; 2]> {
    let Body::Terminal { view, .. } = root.read(cx).active_body()? else {
        return None;
    };
    view.read(cx).live_server_geometry()
}

async fn wait_geometry(
    cx: &gpui::AsyncApp,
    root: &Entity<Root>,
    before: Option<[u16; 2]>,
) -> anyhow::Result<[u16; 2]> {
    let mut size = None;
    wait_for(
        cx,
        || {
            size = cx.update(|cx| geometry(root, cx));
            Ok(size.is_some() && size != before)
        },
        Duration::from_secs(8),
    )
    .await
    .context("no live server grid with the expected geometry")?;
    Ok(size.unwrap())
}

async fn wait_for(
    cx: &gpui::AsyncApp,
    mut check: impl FnMut() -> anyhow::Result<bool>,
    limit: Duration,
) -> anyhow::Result<()> {
    let until = Instant::now() + limit;
    while !check()? {
        ensure!(Instant::now() < until, "preview timed out");
        cx.background_executor()
            .timer(Duration::from_millis(25))
            .await;
    }
    Ok(())
}
