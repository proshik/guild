use gpui::{App, Bounds, WindowBounds, WindowOptions, prelude::*, px, size};

fn main() -> anyhow::Result<()> {
    let state = guild_desktop::paths::state_dir();
    anyhow::ensure!(
        state.is_absolute()
            && std::env::var("GUILD_NO_GLOBAL_HOOKS").as_deref() == Ok("1")
            && state.join("fixture/.owned-tooltip-fixture").is_file(),
        "Use marked task-owned state with global hooks disabled"
    );
    let mut args = std::env::args().skip(1);
    let scenario = args.next().unwrap_or_else(|| "both".to_owned());
    anyhow::ensure!(matches!(
        scenario.as_str(),
        "week" | "both" | "stale" | "empty"
    ));
    let width = args
        .next()
        .map_or(Ok(1180.), |width| width.parse::<f32>())?;
    gpui_kit::application()
        .with_assets(guild_desktop::icons::Icons)
        .run(move |cx: &mut App| {
            guild_desktop::fonts::register(cx);
            guild_desktop::editor::init(cx);
            guild_desktop::actions::install(cx);
            guild_desktop::editor::apply_theme(&guild_desktop::theme::Theme::dark(), 13., cx);
            cx.on_window_closed(|cx, _| cx.quit()).detach();
            cx.open_window(
                WindowOptions {
                    focus: false,
                    window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                        None,
                        size(px(width), px(760.)),
                        cx,
                    ))),
                    app_owns_titlebar_drag: true,
                    titlebar: Some(gpui::TitlebarOptions {
                        title: Some(format!("Guild Subscription Preview — {scenario}").into()),
                        appears_transparent: true,
                        traffic_light_position: Some(gpui::point(
                            px(12.),
                            px(guild_desktop::theme::space::TRAFFIC_LIGHTS_TOP),
                        )),
                    }),
                    ..Default::default()
                },
                |window, cx| {
                    let root = guild_desktop::native_preview::usage_root(
                        &state.join("fixture"),
                        &scenario,
                        window,
                        cx,
                    )
                    .expect("owned subscription fixture");
                    if state.join("native-frames").is_dir() {
                        capture(window, cx, state.clone());
                    }
                    cx.new(|cx| gpui_component::Root::new(root, window, cx))
                },
            )
            .expect("open native subscription preview");
        });
    Ok(())
}

fn capture(window: &mut gpui::Window, cx: &mut App, state: std::path::PathBuf) {
    use gpui::{MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput, point};
    use std::{fs, time::Duration};

    let directory = state.join("native-frames");
    window
        .spawn(cx, async move |cx| {
            let mut last = String::new();
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let request = fs::read_to_string(directory.join("request")).unwrap_or_default();
                if request == last {
                    continue;
                }
                last = request;
                let mut parts = last.split_whitespace();
                let Some(name) = parts
                    .next()
                    .filter(|name| name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
                else {
                    continue;
                };
                let position = parts
                    .next()
                    .and_then(|x| x.parse().ok())
                    .zip(parts.next().and_then(|y| y.parse().ok()))
                    .map(|(x, y)| point(px(x), px(y)));
                if cx
                    .update(|window, cx| {
                        assert!(!window.is_window_active());
                        window.draw(cx).clear(cx);
                        if let Some(position) = position {
                            window.dispatch_event(
                                PlatformInput::MouseMove(MouseMoveEvent {
                                    position,
                                    pressed_button: None,
                                    modifiers: Default::default(),
                                }),
                                cx,
                            );
                            window.dispatch_event(
                                PlatformInput::MouseDown(MouseDownEvent {
                                    button: MouseButton::Left,
                                    position,
                                    click_count: 1,
                                    ..Default::default()
                                }),
                                cx,
                            );
                            window.dispatch_event(
                                PlatformInput::MouseUp(MouseUpEvent {
                                    button: MouseButton::Left,
                                    position,
                                    click_count: 1,
                                    ..Default::default()
                                }),
                                cx,
                            );
                        }
                    })
                    .is_err()
                {
                    break;
                }
                for _ in 0..3 {
                    cx.background_executor()
                        .timer(Duration::from_millis(50))
                        .await;
                    let _ = cx.update(|window, cx| window.draw(cx).clear(cx));
                }
                let Ok(frame) =
                    cx.update(|window, _| window.render_to_image().expect("native frame"))
                else {
                    break;
                };
                let path = directory.join(format!("{name}.png"));
                cx.background_executor()
                    .spawn(async move {
                        frame.save(path).expect("write native frame");
                    })
                    .await;
            }
        })
        .detach();
}
