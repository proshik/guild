//! The production usage card, isolated from providers and saved user state.
use super::*;
use gpui::{AppContext, Render, TestAppContext, Window};

#[gpui::test]
fn chip_hover_brightens_foreground_and_restores_on_leave(cx: &mut TestAppContext) {
    struct ChipHost {
        ink: std::rc::Rc<std::cell::Cell<gpui::Hsla>>,
        theme: Theme,
        open: bool,
        missing: bool,
    }
    impl Render for ChipHost {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let ink = self.ink.clone();
            div().size_full().flex().items_start().child(
                usage_chip_frame(self.theme, self.open, self.missing)
                    .child(if self.missing { "-" } else { "88%" })
                    .child(gpui::canvas(
                        |_, _, _| (),
                        move |_, _, window, _| {
                            ink.set(window.text_style().color);
                        },
                    )),
            )
        }
    }
    let theme = Theme::dark();
    let ink = std::rc::Rc::new(std::cell::Cell::new(gpui::Hsla::default()));
    let ink_clone = ink.clone();
    let mut host = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        crate::editor::init(cx);
        let entity = cx.new(|_| ChipHost {
            ink: ink_clone,
            theme,
            open: false,
            missing: false,
        });
        host = Some(entity.clone());
        gpui_component::Root::new(entity, window, cx)
    });
    cx.simulate_resize(gpui::size(px(300.), px(150.)));
    let bounds = cx.debug_bounds("titlebar-usage").unwrap();
    cx.simulate_mouse_move(gpui::point(px(250.), px(100.)), None, Default::default());
    // Deliver a fresh frame after the test platform's initial hover at (0, 0).
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    assert_eq!(ink.get(), rgb(theme.text.tertiary).into());
    for (open, missing) in [(false, false), (true, false), (false, true), (true, true)] {
        cx.update(|_, cx| {
            host.as_ref().unwrap().update(cx, |h, cx| {
                h.open = open;
                h.missing = missing;
                cx.notify();
            })
        });
        cx.simulate_mouse_move(bounds.center(), None, Default::default());
        cx.run_until_parked();
        assert_eq!(
            ink.get(),
            rgb(theme.text.primary).into(),
            "hover brightens the foreground even while the card is open"
        );
        cx.simulate_mouse_move(gpui::point(px(250.), px(100.)), None, Default::default());
        cx.run_until_parked();
        assert_eq!(
            ink.get(),
            rgb(if missing {
                theme.text.faint
            } else {
                theme.text.tertiary
            })
            .into()
        );
    }
}

#[gpui::test]
fn chip_hover_fill_is_distinct_in_every_palette(cx: &mut TestAppContext) {
    struct Chip(Theme);
    impl Render for Chip {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .child(usage_chip_frame(self.0, false, false).child("88%"))
        }
    }
    let mut host = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        crate::editor::init(cx);
        let view = cx.new(|_| Chip(Theme::dark()));
        host = Some(view.clone());
        gpui_component::Root::new(view, window, cx)
    });
    let host = host.unwrap();
    cx.simulate_resize(gpui::size(px(300.), px(140.)));
    for theme in Theme::all() {
        cx.update(|_, cx| {
            host.update(cx, |host, cx| {
                host.0 = theme;
                cx.notify();
            })
        });
        cx.simulate_mouse_move(gpui::point(px(250.), px(100.)), None, Default::default());
        cx.run_until_parked();
        let bounds = cx.debug_bounds("titlebar-usage").unwrap();
        cx.simulate_mouse_move(bounds.center(), None, Default::default());
        cx.run_until_parked();
        let fill = cx.update(|window, _| {
            window
                .painted_quads()
                .into_iter()
                .filter(|quad| quad.bounds == bounds.scale(window.scale_factor()))
                .filter_map(|quad| quad.background.as_solid())
                .rfind(|color| color.a > 0.)
                .unwrap()
        });
        let fill: u32 = u32::from(gpui::Rgba::from(fill)) >> 8;
        assert!(
            theme::contrast(theme.surface.card, fill) >= 1.2,
            "hover disappears in {:?}: {:x} vs {:x}",
            theme.kind,
            theme.surface.card,
            fill
        );
        assert!(
            theme::contrast(theme.text.primary, fill) >= theme::LEGIBLE,
            "ink lost in {:?}: {:x} on {:x}, contrast {}",
            theme.kind,
            theme.text.primary,
            fill,
            theme::contrast(theme.text.primary, fill)
        );
    }
}
