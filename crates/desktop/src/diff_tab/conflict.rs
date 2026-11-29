use std::ops::Range;

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Block {
    pub whole: Range<usize>,
    pub current: Range<usize>,
    pub incoming: Range<usize>,
    pub width: usize,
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

#[cfg(test)]
pub(crate) fn has_markers(text: &str, width: usize) -> bool {
    has_markers_at(text, width, &[])
}

pub(crate) fn has_markers_at(text: &str, width: usize, remembered: &[usize]) -> bool {
    markers(text).any(|(_, run, _, _)| run >= 7 || run == width || remembered.contains(&run))
        || !conflicts(text, width).is_empty()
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
            ambiguous: bool,
        },
    }

    let mut state = State::Outside;
    let mut blocks = Vec::new();
    for (kind, run, labelled, line) in markers(text) {
        state = match (kind, state) {
            (Marker::Start, State::Outside) if run == width || labelled => State::Current {
                start: line,
                base: None,
                width: run,
            },
            (Marker::Start, State::Current { width: active, .. })
                if run == width && active != width =>
            {
                State::Current {
                    start: line,
                    base: None,
                    width: run,
                }
            }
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
                    ambiguous: false,
                }
            }
            (
                Marker::Separator,
                State::Incoming {
                    start,
                    current,
                    incoming,
                    width,
                    ..
                },
            ) if run == width => State::Incoming {
                start,
                current,
                incoming,
                width,
                ambiguous: true,
            },
            (
                Marker::End,
                State::Incoming {
                    start,
                    current,
                    incoming,
                    width,
                    ambiguous,
                },
            ) if run == width => {
                if !ambiguous {
                    blocks.push(Block {
                        whole: start..line.end,
                        current,
                        incoming: incoming..line.start,
                        width,
                    });
                }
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
    fn quote_and_comparator_lines_are_text_inside_or_outside_a_block() {
        assert!(!has_markers("> quoted text\n", 7));
        let text =
            "< before the conflict\n<<<<<<< HEAD\n< limit\n=======\n> quote\n>>>>>>> topic\n";
        let blocks = conflicts(text, 7);
        assert_eq!(blocks.len(), 1);
        assert_eq!(&text[blocks[0].current.clone()], "< limit\n");
        assert_eq!(&text[blocks[0].incoming.clone()], "> quote\n");
    }

    #[test]
    fn ambiguous_separator_lines_need_manual_resolution() {
        let text = "<<<<<<< HEAD\nHeading\n=======\nbody\n=======\nother\n>>>>>>> topic\n";
        assert!(has_markers(text, 7));
        assert!(conflicts(text, 7).is_empty());
    }

    #[test]
    fn a_short_separator_is_recognized_after_its_block_was_seen() {
        assert!(has_markers_at("===\n", 7, &[3]));
        assert!(has_markers("<<< HEAD\nleft\n===\nright\n>>> topic\n", 7));
    }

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
