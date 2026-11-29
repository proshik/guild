use std::ops::Range;

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Block {
    pub whole: Range<usize>,
    pub current: Range<usize>,
    pub incoming: Range<usize>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Marker {
    Start,
    Base,
    Separator,
    End,
}

fn marker(line: &str) -> Option<(Marker, usize, bool)> {
    let byte = *line.as_bytes().first()?;
    let kind = match byte {
        b'<' => Marker::Start,
        b'|' => Marker::Base,
        b'=' => Marker::Separator,
        b'>' => Marker::End,
        _ => return None,
    };
    let run = line.bytes().take_while(|&b| b == byte).count();
    let tail = line[run..].trim_end_matches(['\r', '\n']);
    let labelled = kind != Marker::Separator && tail.starts_with(' ');
    (tail.is_empty() || labelled).then_some((kind, run, labelled))
}

fn markers(text: &str) -> impl Iterator<Item = (Marker, usize, bool, Range<usize>)> {
    text.split_inclusive('\n')
        .scan(0, move |offset, line| {
            let start = *offset;
            *offset += line.len();
            Some(
                marker(line).map(|(kind, width, labelled)| (kind, width, labelled, start..*offset)),
            )
        })
        .flatten()
}

pub(crate) fn has_markers(text: &str, width: usize) -> bool {
    markers(text).any(|(kind, run, labelled, _)| {
        run == width || run >= 7 || (labelled && matches!(kind, Marker::Start | Marker::End))
    })
}

pub(crate) fn conflicts(text: &str, width: usize) -> Vec<Block> {
    enum State {
        Outside,
        Current {
            start: Range<usize>,
            base: Option<usize>,
            width: usize,
        },
        Incoming {
            start: usize,
            current: Range<usize>,
            incoming: usize,
            width: usize,
        },
    }

    let mut state = State::Outside;
    let mut blocks = Vec::new();
    for (kind, run, labelled, line) in markers(text) {
        state = match (kind, state) {
            (Marker::Start, _) if run == width || labelled => State::Current {
                start: line,
                base: None,
                width: run,
            },
            (
                Marker::Base,
                State::Current {
                    start,
                    base: None,
                    width,
                },
            ) if run == width => State::Current {
                start,
                base: Some(line.start),
                width,
            },
            (Marker::Separator, State::Current { start, base, width }) if run == width => {
                State::Incoming {
                    start: start.start,
                    current: start.end..base.unwrap_or(line.start),
                    incoming: line.end,
                    width,
                }
            }
            (
                Marker::End,
                State::Incoming {
                    start,
                    current,
                    incoming,
                    width,
                },
            ) if run == width => {
                blocks.push(Block {
                    whole: start..line.end,
                    current,
                    incoming: incoming..line.start,
                });
                State::Outside
            }
            (_, state) => state,
        };
    }
    blocks
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stale_attribute_does_not_hide_real_git_markers() {
        let text = "<<<<<<<<<<<< HEAD\nours\n============\ntheirs\n>>>>>>>>>>>> topic\n";
        let blocks = conflicts(text, 7);
        assert_eq!(blocks.len(), 1);
        assert_eq!(&text[blocks[0].incoming.clone()], "theirs\n");
        assert!(has_markers(text, 7));
        assert!(has_markers(">>>>>>>>>>>> topic\n", 7));
        assert!(!has_markers("value = \"============\";\n", 7));
    }

    #[test]
    fn taking_a_side_replaces_only_the_selected_block() {
        let text = "before\r\n<<<<<<< HEAD\r\nours\r\n||||||| base\r\nbase\r\n=======\r\ntheirs\r\n>>>>>>> topic\r\nafter\r\n<<<<<<< HEAD\r\n=======\r\nadded\r\n>>>>>>> topic";
        let blocks = conflicts(text, 7);
        assert_eq!(blocks.len(), 2);
        assert_eq!(&text[blocks[0].current.clone()], "ours\r\n");
        assert_eq!(&text[blocks[0].incoming.clone()], "theirs\r\n");
        assert_eq!(&text[blocks[1].current.clone()], "");
        let mut result = text.to_owned();
        result.replace_range(blocks[0].whole.clone(), &text[blocks[0].incoming.clone()]);
        assert_eq!(
            result,
            "before\r\ntheirs\r\nafter\r\n<<<<<<< HEAD\r\n=======\r\nadded\r\n>>>>>>> topic"
        );
    }

    #[test]
    fn incomplete_markers_warn_without_offering_a_replacement() {
        let text = "ok\n<<<<<<<<< HEAD\nours\n=========\n";
        assert!(conflicts(text, 9).is_empty());
        assert!(has_markers(text, 9));
        assert!(!has_markers("let a = \"========= \";\n", 9));
    }
}
