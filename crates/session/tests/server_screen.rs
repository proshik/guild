use guild_session::server::screen::{Frame, Header, Link, Projection, Row, ScreenBudget};
use serde_json::json;
use std::sync::Arc;
use uuid::Uuid;

#[test]
fn plain_runs_ship_as_text_without_losing_wide_or_combining_cells() {
    use guild_session::server::screen::{Glyph, Run, Width};
    let first = row(0, 'a');
    let mut run = first.runs[0].clone();
    run.cells[1].base = 'λ';
    let encoded = serde_json::to_value(&run).unwrap();
    assert_eq!(encoded["text"], "aλ");
    assert!(encoded.get("cells").is_none());
    assert_eq!(serde_json::from_value::<Run>(encoded.clone()).unwrap(), run);
    let mut ambiguous = encoded;
    ambiguous["cells"] = json!([]);
    assert!(serde_json::from_value::<Run>(ambiguous).is_err());

    run.cells = vec![
        Glyph {
            base: '界',
            combining: vec!['\u{301}'],
            width: Width::Wide,
        },
        Glyph {
            base: ' ',
            combining: Vec::new(),
            width: Width::Continuation,
        },
    ];
    let encoded = serde_json::to_value(&run).unwrap();
    assert!(encoded.get("text").is_none());
    assert_eq!(serde_json::from_value::<Run>(encoded).unwrap(), run);
}

#[test]
fn a_shared_budget_counts_live_screens_until_the_last_reader_releases_them() {
    fn baseline(view: &mut Projection, revision: u64) -> bool {
        let transfer = Uuid::new_v4();
        if view
            .apply(Frame::Begin {
                transfer,
                header: Some(header(revision)),
                rows: 2,
            })
            .is_err()
        {
            return false;
        }
        view.apply(Frame::Chunk {
            transfer,
            offset: 0,
            rows: vec![row(0, 'a'), row(1, 'b')],
        })
        .is_ok()
            && view.apply(Frame::End { transfer, revision }).unwrap() == Some((transfer, revision))
    }
    let budget = ScreenBudget::new(8192);
    let mut first = Projection::with_budget(budget.clone());
    assert!(baseline(&mut first, 1));
    let render = first.retained().unwrap();
    drop(first);
    assert!(budget.reserve(8192).is_err());
    let mut second = Projection::with_budget(budget.clone());
    let remaining = (0..=8192)
        .rev()
        .find(|&bytes| budget.reserve(bytes).is_ok())
        .unwrap();
    let resident = budget.reserve(remaining - 128).unwrap();
    assert!(!baseline(&mut second, 2));
    assert!(second.current().is_none());
    assert_eq!(render.rows[1].plain_text(), "bb");
    drop(resident);
    drop(render);
    assert!(budget.reserve(8192).is_ok());
    assert!(baseline(&mut second, 2));
}

#[test]
fn a_transfer_shares_links_across_distinct_rows_and_runs() {
    let row_with_link = |line| {
        let mut row = row(line, 'a');
        Arc::make_mut(&mut row).runs[0].link = Some(Arc::new(Link::new(
            "documentation".into(),
            "https://example.com/guide".into(),
        )));
        row
    };
    let mut view = Projection::default();
    let transfer = Uuid::new_v4();
    view.apply(Frame::Begin {
        transfer,
        header: Some(header(1)),
        rows: 2,
    })
    .unwrap();
    for offset in 0..2 {
        view.apply(Frame::Chunk {
            transfer,
            offset,
            rows: vec![row_with_link(offset as i32)],
        })
        .unwrap();
    }
    view.apply(Frame::End {
        transfer,
        revision: 1,
    })
    .unwrap();
    let rows = &view.current().unwrap().rows;
    assert!(Arc::ptr_eq(
        rows[0].runs[0].link.as_ref().unwrap(),
        rows[1].runs[0].link.as_ref().unwrap()
    ));
}

#[test]
fn an_incomplete_or_misaligned_replacement_keeps_only_the_old_complete_screen() {
    let mut view = Projection::default();
    let first = Uuid::new_v4();
    view.apply(Frame::Begin {
        transfer: first,
        header: Some(header(1)),
        rows: 2,
    })
    .unwrap();
    view.apply(Frame::Chunk {
        transfer: first,
        offset: 0,
        rows: vec![row(0, 'a'), row(1, 'b')],
    })
    .unwrap();
    assert!(view.current().is_none());
    assert_eq!(
        view.apply(Frame::End {
            transfer: first,
            revision: 1
        })
        .unwrap(),
        Some((first, 1))
    );
    assert!(view.is_live());
    let second = Uuid::new_v4();
    view.apply(Frame::Begin {
        transfer: second,
        header: Some(header(2)),
        rows: 2,
    })
    .unwrap();
    assert!(!view.is_live());
    assert!(
        view.apply(Frame::Chunk {
            transfer: second,
            offset: 1,
            rows: vec![row(1, 'c')]
        })
        .is_err()
    );
    assert!(
        view.apply(Frame::End {
            transfer: second,
            revision: 2
        })
        .is_err()
    );
    let old = view.current().unwrap();
    assert_eq!(old.header.revision, 1);
    assert_eq!(old.rows[1].plain_text(), "bb");
}

#[test]
fn deltas_commit_metadata_and_rows_together_but_a_wrong_base_closes_the_view() {
    let mut view = Projection::default();
    let transfer = Uuid::new_v4();
    view.apply(Frame::Begin {
        transfer,
        header: Some(header(1)),
        rows: 2,
    })
    .unwrap();
    view.apply(Frame::Chunk {
        transfer,
        offset: 0,
        rows: vec![row(0, 'a'), row(1, 'b')],
    })
    .unwrap();
    view.apply(Frame::End {
        transfer,
        revision: 1,
    })
    .unwrap();
    let mut next = header(2);
    next.title = Some("new title".into());
    view.apply(Frame::Delta {
        base: 1,
        header: next,
        rows: vec![row(1, 'c')],
    })
    .unwrap();
    assert_eq!(
        view.current().unwrap().header.title.as_deref(),
        Some("new title")
    );
    assert_eq!(view.current().unwrap().rows[0].plain_text(), "aa");
    assert_eq!(view.current().unwrap().rows[1].plain_text(), "cc");
    assert!(
        view.apply(Frame::Delta {
            base: 1,
            header: header(3),
            rows: vec![row(1, 'd')]
        })
        .is_err()
    );
    assert!(!view.is_live());
    assert_eq!(view.current().unwrap().rows[1].plain_text(), "cc");
}

#[test]
fn a_retained_screen_shares_unchanged_rows_with_a_delta_and_recovery_baseline() {
    use guild_session::server::screen::Screen;
    use std::mem::size_of;
    let row_bytes = row(1, 'b').retained_bytes();
    let overhead = size_of::<Screen>() + 2 * size_of::<Arc<Row>>();
    let capacity = 2 * overhead + 3 * row_bytes;
    let fill = |view: &mut Projection, revision, last| {
        let transfer = Uuid::new_v4();
        view.apply(Frame::Begin {
            transfer,
            header: Some(header(revision)),
            rows: 2,
        })?;
        view.apply(Frame::Chunk {
            transfer,
            offset: 0,
            rows: vec![row(0, 'a'), row(1, last)],
        })?;
        view.apply(Frame::End { transfer, revision })
    };
    for baseline in [false, true] {
        let budget = ScreenBudget::new(capacity);
        let mut view = Projection::with_budget(budget.clone());
        fill(&mut view, 1, 'b').unwrap();
        let retained = view.retained().unwrap();
        if baseline {
            view.invalidate();
            fill(&mut view, 2, 'c').unwrap();
        } else {
            view.apply(Frame::Delta {
                base: 1,
                header: header(2),
                rows: vec![row(1, 'c')],
            })
            .unwrap();
        }
        let next = view.current().unwrap();
        assert!(Arc::ptr_eq(&retained.rows[0], &next.rows[0]));
        assert_eq!(retained.rows[1].plain_text(), "bb");
        assert_eq!(next.rows[1].plain_text(), "cc");
        let first = retained.rows[0].clone();
        drop((retained, view));
        assert!(budget.reserve(capacity).is_err());
        drop(first);
        assert!(budget.reserve(capacity).is_ok());
    }
}

fn header(revision: u64) -> Header {
    serde_json::from_value(json!({
        "revision": revision, "epoch": 0, "geometry": [2, 2], "first_row": 0, "viewport_row": 0,
        "cursor":{"position":[0,0],"shape":"block","visible":true,"blinking":false},
        "modes":{"alternate_screen":false,"application_cursor":false,"application_keypad":false,
            "bracketed_paste":false,"focus_reporting":false,"alternate_scroll":false,"mouse":"off","mouse_encoding":"normal",
            "keyboard":{"disambiguate_escape":false,"event_types":false,"alternate_keys":false,"all_keys_as_escape":false,"associated_text":false}},
        "title":null,"cwd":null,"integrated":false,"palette":[],"reports":[]
    })).unwrap()
}

fn row(line: i32, base: char) -> Arc<Row> {
    serde_json::from_value(json!({"line":line,"wrapped":false,"locations":[],"commands":[],
        "runs":[{"link":null,"style":{"fg":"foreground","bg":"background","underline_color":null,
            "inverse":false,"bold":false,"dim":false,"italic":false,"hidden":false,"strikeout":false,"underline":"none"},
            "cells":[{"base":base,"width":"single"},{"base":base,"width":"single"}]}]})).unwrap()
}
