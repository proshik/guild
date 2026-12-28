//! Isolated native Update Card acceptance using the production Root and controls.
use gpui::{App, Bounds, WindowBounds, WindowOptions, prelude::*, px, size};
fn main() -> anyhow::Result<()> {
    let state = std::env::var_os("GUILD_STATE_DIR")
        .ok_or_else(|| anyhow::anyhow!("Set task-owned GUILD_STATE_DIR"))?;
    anyhow::ensure!(
        std::fs::read_to_string(std::path::Path::new(&state).join(".owned-update-card-fixture"))
            .ok()
            .as_deref()
            == Some("Guild isolated update card fixture\n"),
        "Use task-owned marked fixture state"
    );
    anyhow::ensure!(
        std::path::Path::new(&state).is_absolute()
            && std::env::var("GUILD_NO_GLOBAL_HOOKS").as_deref() == Ok("1"),
        "Use isolated absolute state and disabled global hooks"
    );
    gpui_kit::application()
        .with_assets(guild_desktop::icons::Icons)
        .run(|cx: &mut App| {
            guild_desktop::fonts::register(cx);
            guild_desktop::editor::init(cx);
            guild_desktop::actions::install(cx);
            guild_desktop::editor::apply_theme(&guild_desktop::theme::Theme::default(), 13., cx);
            cx.on_action(|_: &guild_desktop::actions::Quit, cx| {
                guild_session::flush();
                cx.quit();
            });
            cx.on_window_closed(|cx, _| {
                guild_session::flush();
                cx.quit();
            })
            .detach();
            cx.open_window(
                WindowOptions {
                    focus: false,
                    window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                        None,
                        match std::env::var("GUILD_UPDATE_CARD_SIZE").as_deref() {
                            Ok("narrow") => size(px(730.), px(740.)),
                            Ok("wide") => size(px(1180.), px(760.)),
                            _ => size(px(940.), px(660.)),
                        },
                        cx,
                    ))),
                    titlebar: Some(gpui::TitlebarOptions {
                        title: Some("Guild Update Card Acceptance".into()),
                        appears_transparent: true,
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                |window, cx| {
                    let root = guild_desktop::native_preview::updater::card_root(window, cx);
                    if std::env::var_os("GUILD_UPDATE_CARD_CAPTURE").is_some() {
                        capture(&root, window, cx);
                    }
                    cx.new(|cx| gpui_component::Root::new(root, window, cx))
                },
            )
            .unwrap();
        });
    Ok(())
}

fn capture(root: &gpui::Entity<guild_desktop::Root>, window: &mut gpui::Window, cx: &mut App) {
    use gpui::{MouseButton, PlatformInput};
    use std::{fs::File, time::Duration};
    let state = std::path::PathBuf::from(std::env::var_os("GUILD_STATE_DIR").unwrap());
    let gesture = std::env::var("GUILD_UPDATE_CARD_GESTURE").unwrap_or_default();
    let root = root.clone();
    window.spawn(cx, async move |cx| {
        for tick in 1..=40 {
            cx.background_executor().timer(Duration::from_millis(50)).await;
            let frame = cx.update(|window,cx| {
                assert!(!window.is_window_active());
                // An occluded macOS window has no display link. Render only its own scene.
                window.draw(cx).clear(cx);
                if tick==8 && !gesture.is_empty() {
                    let position = guild_desktop::native_preview::updater::card_trigger(root.read(cx)).expect("update title button");
                    window.dispatch_event(PlatformInput::MouseMove(gpui::MouseMoveEvent {position,pressed_button:None,modifiers:Default::default()}),cx);
                    if matches!(gesture.as_str(),"click" | "cancel" | "escape" | "categories" | "retry") {
                        window.dispatch_event(PlatformInput::MouseDown(gpui::MouseDownEvent {button:MouseButton::Left,position,click_count:1,..Default::default()}),cx);
                        window.dispatch_event(PlatformInput::MouseUp(gpui::MouseUpEvent {button:MouseButton::Left,position,click_count:1,..Default::default()}),cx);
                    }
                }
                let key = match (gesture.as_str(),tick) {
                    ("retry",20 | 34) | ("cancel",26) => Some("enter"),
                    ("escape",26) => Some("escape"),
                    ("categories",26 | 28 | 30) => Some("tab"),
                    ("categories",32) => Some("shift-tab"),
                    ("categories",34) => Some("space"),
                    _ => None,
                };
                if let Some(key) = key {
                    let keystroke = gpui::Keystroke::parse(key).unwrap();
                    window.dispatch_keystroke(keystroke.clone(),cx);
                    window.dispatch_event(PlatformInput::KeyUp(gpui::KeyUpEvent {keystroke}),cx);
                }
                if !matches!(tick, 24 | 40) {return None;}
                let current = root.read(cx);
                eprintln!(
                    "capture {tick} active={} visible={} downloading={} checking={} failure={:?}",
                    window.is_window_active(), window.is_visible(), current.update_downloading(),
                    current.update_checking(), current.update_failure()
                );
                Some(window.render_to_image().expect("native frame"))
            }).unwrap();
            if let Some(frame) = frame {
                let path = state.join(format!("frame-{tick}.png"));
                cx.background_executor().spawn(async move {
                    let mut out=std::io::BufWriter::new(File::create_new(path).unwrap());
                    frame.write_to(&mut out,image::ImageFormat::Png).unwrap();
                }).await;
                if !matches!(gesture.as_str(),"cancel"|"escape"|"categories"|"retry") {break;}
            }
        }
        let _ = cx.update(|_,cx|cx.quit());
    }).detach();
}
