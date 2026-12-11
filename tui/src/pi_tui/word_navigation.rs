//! Port de `pi-tui/word-navigation.ts` sobre fronteiras UAX#29
//! (`unicode-segmentation::split_word_bounds`, análogo ao `Intl.Segmenter`
//! de granulosidade "word" do TS).

use super::utils::is_punctuation_char;
use unicode_segmentation::UnicodeSegmentation;

pub struct WordNavigationOptions<'a> {
    /// Segmento atômico conta como uma unidade só (ex.: paste marker).
    pub is_atomic_segment: Option<&'a dyn Fn(&str) -> bool>,
}

fn segments(text: &str) -> Vec<(usize, &str)> {
    text.split_word_bounds()
        .map(|s| {
            // split_word_bounds não fornece índices; recompute via ponteiro.
            (usize::MAX, s)
        })
        .collect::<Vec<_>>()
        .into_iter()
        .scan(0usize, |offset, (_, seg)| {
            let start = *offset;
            *offset += seg.len();
            Some((start, seg))
        })
        .collect()
}

fn is_word_like(seg: &str) -> bool {
    seg.chars().any(|c| c.is_alphanumeric() || c == '_')
}

fn is_whitespace_seg(seg: &str) -> bool {
    !seg.is_empty() && seg.chars().all(|c| c.is_whitespace())
}

fn last_punctuation_end(s: &str) -> Option<usize> {
    let mut last: Option<usize> = None;
    for (i, c) in s.char_indices() {
        if is_punctuation_char(c) {
            last = Some(i + c.len_utf8());
        }
    }
    last
}

fn first_punctuation_start(s: &str) -> Option<usize> {
    for (i, c) in s.char_indices() {
        if is_punctuation_char(c) {
            return Some(i);
        }
    }
    None
}

pub fn find_word_backward(
    text: &str,
    cursor: usize,
    opts: Option<&WordNavigationOptions>,
) -> usize {
    let cursor = cursor.min(text.len());
    let segs = segments(text);
    // Segmentos à esquerda, do mais próximo ao mais distante.
    for &(start, seg) in segs.iter().rev() {
        if start >= cursor {
            continue;
        }
        let end = (start + seg.len()).min(cursor);
        let slice = &text[start..end];
        if is_whitespace_seg(slice) {
            continue;
        }
        if opts
            .and_then(|o| o.is_atomic_segment)
            .is_some_and(|f| f(&text[start..start + seg.len()]))
        {
            return start;
        }
        if is_word_like(&text[start..start + seg.len()]) {
            if let Some(p) = last_punctuation_end(slice) {
                return start + p;
            }
            return start;
        }
        // Segmento não-word-like (pontuação) é pulado inteiro.
    }
    0
}

pub fn find_word_forward(text: &str, cursor: usize, opts: Option<&WordNavigationOptions>) -> usize {
    let cursor = cursor.min(text.len());
    let segs = segments(text);
    for &(start, seg) in segs.iter() {
        let seg_end = start + seg.len();
        if seg_end <= cursor {
            continue;
        }
        let slice_start = cursor.max(start);
        let slice = &text[slice_start..seg_end];
        if is_whitespace_seg(slice) {
            continue;
        }
        if opts
            .and_then(|o| o.is_atomic_segment)
            .is_some_and(|f| f(seg))
        {
            return seg_end;
        }
        if is_word_like(seg) {
            if let Some(p) = first_punctuation_start(slice) {
                return slice_start + p;
            }
            return seg_end;
        }
    }
    text.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn basic_word_moves() {
        let text = "foo bar baz";
        assert_eq!(find_word_backward(text, 11, None), 8);
        assert_eq!(find_word_backward(text, 8, None), 4);
        assert_eq!(find_word_forward(text, 0, None), 3);
        assert_eq!(find_word_forward(text, 3, None), 7);
    }

    #[test]
    fn punctuation_stops() {
        // "foo.bar": para trás a partir do fim cai em "bar" (start=4);
        // para frente do início para no '.' (3).
        assert_eq!(find_word_backward("foo.bar", 7, None), 4);
        assert_eq!(find_word_forward("foo.bar", 0, None), 3);
    }
}
