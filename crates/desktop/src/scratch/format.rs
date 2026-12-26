use crate::file_tab::{HIGHLIGHT_LIMIT, OPEN_LIMIT};

#[derive(Clone, Copy)]
pub(crate) enum Layout {
    Pretty,
    Compact,
}

pub(crate) fn validate(text: &str) -> Result<(), (usize, usize)> {
    serde_json::from_str::<&serde_json::value::RawValue>(text)
        .map(|_| ())
        .map_err(|e| (e.line(), e.column()))
}

fn significant(text: &str) -> impl Iterator<Item = (char, bool)> + '_ {
    let mut quoted = false;
    let mut escape = false;
    text.chars().filter_map(move |ch| {
        let literal = quoted;
        if escape {
            escape = false;
        } else if ch == '"' {
            quoted = !quoted;
        } else if quoted && ch == '\\' {
            escape = true;
        }
        (literal || !matches!(ch, ' ' | '\t' | '\r' | '\n')).then_some((ch, literal))
    })
}
pub(crate) fn json(text: &str, layout: Layout) -> Result<String, (usize, usize)> {
    fn newline(result: &mut String, depth: usize) {
        result.push('\n');
        result.extend(std::iter::repeat_n(' ', depth * 2));
    }
    validate(text)?;
    let mut result = String::with_capacity(text.len());
    let mut depth = 0usize;
    let mut chars = significant(text).peekable();
    while let Some((ch, literal)) = chars.next() {
        if literal || matches!(layout, Layout::Compact) {
            result.push(ch);
            continue;
        }
        match ch {
            '}' | ']' => {
                depth -= 1;
                if !result.ends_with(['{', '[']) {
                    newline(&mut result, depth);
                }
                result.push(ch);
            }
            '[' | '{' => {
                result.push(ch);
                depth += 1;
                if !matches!(chars.peek(), Some(('}' | ']', false))) {
                    newline(&mut result, depth);
                }
            }
            ',' => {
                result.push(',');
                newline(&mut result, depth);
            }
            ':' => result.push_str(": "),
            _ => result.push(ch),
        }
        if result.len() as u64 > OPEN_LIMIT {
            return Err((0, 0));
        }
    }
    validate(&result)?;
    if significant(&result).ne(significant(text)) {
        return Err((0, 0));
    }
    Ok(result)
}

fn parse(text: &str) -> Result<tree_sitter::Tree, ()> {
    if text.len() as u64 > HIGHLIGHT_LIMIT
        || text.contains(['`', '\\'])
        || text.contains("$$")
        || !text
            .split_whitespace()
            .next()
            .is_some_and(|s| s.eq_ignore_ascii_case("select"))
    {
        return Err(());
    }
    let mut parser = tree_sitter::Parser::new();
    parser
        .set_language(&(crate::grammars::of("sql").ok_or(())?.language)())
        .map_err(|_| ())?;
    let tree = parser.parse(text, None).ok_or(())?;
    let root = tree.root_node();
    if root.has_error()
        || root.named_child_count() != 1
        || root.named_child(0).is_none_or(|n| n.kind() != "statement")
    {
        return Err(());
    }
    Ok(tree)
}

fn visit<'a>(
    tree: &'a tree_sitter::Tree,
    mut f: impl FnMut(tree_sitter::Node<'a>) -> Result<(), ()>,
) -> Result<(), ()> {
    let mut cursor = tree.walk();
    loop {
        let n = cursor.node();
        if n.is_missing() || n.is_error() {
            return Err(());
        }
        f(n)?;
        if cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return Ok(());
            }
        }
    }
}
fn signature<'a>(
    tree: &tree_sitter::Tree,
    text: &'a str,
) -> Result<Vec<(u16, usize, &'a str)>, ()> {
    let mut sequence = Vec::new();
    visit(tree, |n| {
        let leaf = if n.child_count() == 0 {
            text.get(n.byte_range()).ok_or(())?
        } else {
            ""
        };
        sequence.push((n.kind_id(), n.child_count(), leaf));
        Ok(())
    })?;
    Ok(sequence)
}

pub(crate) fn sql(text: &str) -> Result<String, ()> {
    let tree = parse(text)?;
    let mut result = String::with_capacity(text.len());
    let mut copied = 0;
    visit(&tree, |node| {
        if !matches!(
            node.kind(),
            "from" | "where" | "group_by" | "order_by" | "limit"
        ) {
            return Ok(());
        }
        let start = node.start_byte();
        let prefix = text.get(copied..start).ok_or(())?;
        let trimmed = prefix.trim_end_matches([' ', '\t']);
        if trimmed.len() < prefix.len() && !trimmed.ends_with(['\n', '\r']) {
            result.push_str(trimmed);
            result.push('\n');
            copied = start;
        }
        Ok(())
    })?;
    result.push_str(&text[copied..]);
    if signature(&tree, text)? != signature(&parse(&result)?, &result)? {
        return Err(());
    }
    Ok(result)
}
