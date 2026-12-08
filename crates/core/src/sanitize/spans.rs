use std::{borrow::Cow, convert::Infallible, ops::Range};

#[derive(Clone)]
pub(crate) struct Span<T> {
    pub range: Range<usize>,
    pub value: T,
}

pub(crate) fn resolve<T>(
    spans: Vec<Span<T>>,
    tie: impl Fn(&T, &T) -> std::cmp::Ordering,
) -> Vec<Span<T>> {
    resolve_with(spans, tie, |_, _| {})
}

pub(crate) fn resolve_with<T>(
    mut spans: Vec<Span<T>>,
    tie: impl Fn(&T, &T) -> std::cmp::Ordering,
    merge: impl Fn(&mut T, T),
) -> Vec<Span<T>> {
    if spans
        .windows(2)
        .all(|pair| pair[0].range.end <= pair[1].range.start)
    {
        return spans;
    }
    spans.sort_unstable_by(|a, b| {
        a.range
            .start
            .cmp(&b.range.start)
            .then_with(|| b.range.end.cmp(&a.range.end))
            .then_with(|| tie(&a.value, &b.value))
    });
    let mut resolved: Vec<Span<T>> = Vec::with_capacity(spans.len());
    for span in spans {
        if let Some(previous) = resolved.last_mut()
            && span.range.start < previous.range.end
        {
            previous.range.end = previous.range.end.max(span.range.end);
            merge(&mut previous.value, span.value);
            continue;
        }
        resolved.push(span);
    }
    resolved
}

pub(crate) fn render<'a, 's, T>(
    input: &'a str,
    spans: &'s [Span<T>],
    mut replacement: impl FnMut(&'s Span<T>, &mut String),
) -> Cow<'a, str> {
    try_render(input, spans, |span, output| {
        replacement(span, output);
        Ok::<_, Infallible>(())
    })
    .unwrap_or_else(|never| match never {})
}

pub(crate) fn try_render<'a, 's, T, E>(
    input: &'a str,
    spans: &'s [Span<T>],
    mut replacement: impl FnMut(&'s Span<T>, &mut String) -> Result<(), E>,
) -> Result<Cow<'a, str>, E> {
    if spans.is_empty() {
        return Ok(Cow::Borrowed(input));
    }
    let mut output = String::with_capacity(input.len());
    let mut cursor = 0;
    for span in spans {
        output.push_str(&input[cursor..span.range.start]);
        replacement(span, &mut output)?;
        cursor = span.range.end;
    }
    output.push_str(&input[cursor..]);
    Ok(Cow::Owned(output))
}
