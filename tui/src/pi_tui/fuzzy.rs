//! Port de `pi-tui/fuzzy.ts`: subsequence match com score (menor = melhor).

#[derive(Debug, Clone, PartialEq)]
pub struct FuzzyMatch {
    /// Índices de caracteres (Unicode scalar) casados no texto.
    pub matches: Vec<usize>,
    pub score: f64,
}

fn lower_chars(s: &str) -> Vec<char> {
    s.chars().flat_map(|c| c.to_lowercase()).collect()
}

fn score_positions(text: &[char], positions: &[usize]) -> f64 {
    let mut score = 0.0f64;
    let mut run = 0usize;
    let mut prev: Option<usize> = None;
    for &pos in positions {
        match prev {
            Some(p) if pos == p + 1 => {
                run += 1;
            }
            Some(p) => {
                run = 1;
                score += (pos - p - 1) as f64 * 2.0;
            }
            None => {
                run = 1;
                score += pos as f64 * 2.0;
            }
        }
        score -= run as f64 * 5.0;
        let boundary =
            pos == 0 || matches!(text[pos - 1], ' ' | '\t' | '-' | '_' | '.' | '/' | ':');
        if boundary {
            score -= 10.0;
        }
        score += pos as f64 * 0.1;
        prev = Some(pos);
    }
    score
}

fn greedy_positions(text_l: &[char], query_l: &[char]) -> Option<Vec<usize>> {
    let mut positions = Vec::with_capacity(query_l.len());
    let mut start = 0usize;
    for &qc in query_l {
        let mut found = None;
        let mut i = start;
        while i < text_l.len() {
            if text_l[i] == qc {
                found = Some(i);
                break;
            }
            i += 1;
        }
        let idx = found?;
        positions.push(idx);
        start = idx + 1;
    }
    Some(positions)
}

fn has_letter_digit_mix(chars: &[char]) -> Option<bool> {
    // true se começa com letra seguida de dígito; false se dígito->letra.
    let first_alpha = chars.iter().find(|c| c.is_alphabetic()).is_some();
    let first_digit = chars.iter().find(|c| c.is_ascii_digit()).is_some();
    if !first_alpha || !first_digit {
        return None;
    }
    let alpha_pos = chars.iter().position(|c| c.is_alphabetic()).unwrap();
    let digit_pos = chars.iter().position(|c| c.is_ascii_digit()).unwrap();
    Some(alpha_pos < digit_pos)
}

pub fn fuzzy_match(text: &str, query: &str) -> Option<FuzzyMatch> {
    let text_l = lower_chars(text);
    let query_l = lower_chars(query);
    if query_l.is_empty() {
        return Some(FuzzyMatch {
            matches: vec![],
            score: 0.0,
        });
    }
    let compute = |text_l: &[char], query_l: &[char]| -> Option<FuzzyMatch> {
        if text_l == query_l {
            return Some(FuzzyMatch {
                matches: (0..text_l.len()).collect(),
                score: -100.0,
            });
        }
        let mut best: Option<FuzzyMatch> = None;
        if let Some(positions) = greedy_positions(text_l, query_l) {
            let score = score_positions(text_l, &positions);
            best = Some(FuzzyMatch {
                matches: positions,
                score,
            });
        }
        // Ocorrências contíguas completas da query.
        if query_l.len() <= text_l.len() {
            for start in 0..=(text_l.len() - query_l.len()) {
                if text_l[start..start + query_l.len()] == query_l[..] {
                    let positions: Vec<usize> = (start..start + query_l.len()).collect();
                    let score = score_positions(text_l, &positions);
                    if best.as_ref().is_none_or(|b| score < b.score) {
                        best = Some(FuzzyMatch {
                            matches: positions,
                            score,
                        });
                    }
                }
            }
        }
        best
    };

    let mut result = compute(&text_l, &query_l)?;
    // Fallback letras+dígitos trocados (penalidade +5).
    if let Some(_letters_first) = has_letter_digit_mix(&query_l) {
        let swapped: Vec<char> = query_l.clone();
        // Espelha o TS: tenta a query com blocos letra/dígito invertidos
        // (penalidade +5); só vence se o score final for menor.
        let (mut digits, mut rest): (Vec<char>, Vec<char>) =
            swapped.iter().partition(|c| c.is_ascii_digit());
        digits.append(&mut rest);
        if let Some(mut alt) = compute(&text_l, &digits) {
            alt.score += 5.0;
            if alt.score < result.score {
                result = alt;
            }
        }
    }
    Some(result)
}

pub fn fuzzy_filter<T: Clone>(items: &[T], query: &str, get_text: &dyn Fn(&T) -> String) -> Vec<T> {
    if query.trim().is_empty() {
        return items.to_vec();
    }
    let tokens: Vec<&str> = query
        .split(|c: char| c.is_whitespace() || c == '/')
        .filter(|t| !t.is_empty())
        .collect();
    let mut scored: Vec<(usize, f64, T)> = Vec::new();
    for (idx, item) in items.iter().enumerate() {
        let text = get_text(item);
        let mut total = 0.0f64;
        let mut ok = true;
        for token in &tokens {
            match fuzzy_match(&text, token) {
                Some(m) => total += m.score,
                None => {
                    ok = false;
                    break;
                }
            }
        }
        if ok {
            scored.push((idx, total, item.clone()));
        }
    }
    scored.sort_by(|a, b| {
        a.1.partial_cmp(&b.1)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.0.cmp(&b.0))
    });
    scored.into_iter().map(|(_, _, item)| item).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_and_subsequence() {
        assert_eq!(fuzzy_match("abc", "abc").unwrap().score, -100.0);
        let m = fuzzy_match("src/main.rs", "smr").expect("subsequence");
        assert_eq!(m.matches.len(), 3);
        assert!(fuzzy_match("abc", "abd").is_none());
    }

    #[test]
    fn filter_orders_by_score() {
        let items = vec!["apple", "application", "banana"];
        let out = fuzzy_filter(&items, "app", &|s: &&str| s.to_string());
        assert_eq!(out[0], "apple");
        assert!(!out.contains(&"banana"));
    }
}
