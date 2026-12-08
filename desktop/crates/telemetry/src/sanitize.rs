//! Sanitização de campos antes de gravar ou enviar.
//!
//! A biblioteca nunca deve persistir credenciais. Todo texto livre passa por
//! [`sanitize_text`], que remove tokens conhecidos (chaves NVIDIA/OpenAI,
//! cabeçalhos `Authorization`) e pares `chave: valor` cujo nome sugira
//! segredo. [`sanitize_field`] ainda limita o tamanho do campo.

/// Placeholder usado no lugar de valores sensíveis.
pub const REDACTED: &str = "[REDACTED]";

/// Tamanho máximo (em caracteres) de um campo de texto livre.
pub const MAX_FIELD_LEN: usize = 512;

/// Marcadores cujo valor seguinte é considerado segredo.
const SECRET_KEYS: &[&str] = &[
    "api_key",
    "apikey",
    "api-key",
    "authorization",
    "password",
    "passwd",
    "secret",
    "token",
    "access_token",
    "refresh_token",
    "private_key",
    "client_secret",
    "session_key",
];

/// Prefixos de token que identificam credenciais por si só.
const SECRET_PREFIXES: &[&str] = &["sk-", "nvapi-", "nvapi-", "hf_", "ghp_", "gho_"];

/// Remove credenciais de um texto e descarta caracteres de controle.
///
/// A regra é conservadora: o texto é alterado apenas quando há indício forte
/// de segredo (prefixo conhecido ou par `chave: valor` com chave sensível).
pub fn sanitize_text(input: &str) -> String {
    let cleaned = strip_control(input);
    redact_key_values(&redact_prefixed_tokens(&cleaned))
}

/// Sanitiza e limita um campo de texto ao tamanho máximo permitido.
pub fn sanitize_field(input: &str) -> String {
    let sanitized = sanitize_text(input.trim());
    truncate_chars(&sanitized, MAX_FIELD_LEN)
}

/// Hash estável e não reversível (FNV-1a 64) para pseudonimizar ids.
pub fn pseudonymize(input: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in input.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("anon-{hash:016x}")
}

/// Trunca um texto em no máximo `limit` caracteres.
pub fn truncate_chars(input: &str, limit: usize) -> String {
    if input.chars().count() <= limit {
        return input.to_owned();
    }
    let mut out: String = input.chars().take(limit).collect();
    out.push('…');
    out
}

fn strip_control(input: &str) -> String {
    input
        .chars()
        .filter(|character| !character.is_control() || *character == '\n' || *character == '\t')
        .collect()
}

fn redact_prefixed_tokens(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(index) = find_secret_prefix(rest) {
        let (head, tail) = rest.split_at(index);
        out.push_str(head);
        let token_len = tail
            .char_indices()
            .find(|(_, character)| {
                character.is_whitespace() || *character == '"' || *character == '\''
            })
            .map(|(offset, _)| offset)
            .unwrap_or(tail.len());
        out.push_str(REDACTED);
        rest = &tail[token_len..];
    }
    out.push_str(rest);
    out
}

fn find_secret_prefix(input: &str) -> Option<usize> {
    let mut best: Option<usize> = None;
    for prefix in SECRET_PREFIXES {
        if let Some(index) = input.find(prefix) {
            best = Some(best.map_or(index, |current: usize| current.min(index)));
        }
    }
    best
}

fn redact_key_values(input: &str) -> String {
    let lower = input.to_ascii_lowercase();
    let mut spans: Vec<(usize, usize)> = Vec::new();
    for key in SECRET_KEYS {
        let mut from = 0usize;
        while let Some(found) = lower[from..].find(key) {
            let start = from + found;
            from = start + key.len();
            let Some(separator) = input[start..].find([':', '=']) else {
                continue;
            };
            let value_start = start + separator + 1;
            let value = &input[value_start..];
            let trimmed = value.trim_start();
            let whitespace = value.len() - trimmed.len();
            let value_start = value_start + whitespace;
            let value_end = value_start
                + trimmed
                    .find(|character: char| character.is_whitespace())
                    .unwrap_or(trimmed.len());
            if value_end > value_start {
                spans.push((value_start, value_end));
            }
        }
    }
    spans.sort_unstable();
    let mut out = String::with_capacity(input.len());
    let mut cursor = 0usize;
    for (start, end) in spans {
        if start < cursor {
            continue;
        }
        out.push_str(&input[cursor..start]);
        out.push_str(REDACTED);
        cursor = end;
    }
    out.push_str(&input[cursor..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_prefixed_keys() {
        let sanitized = sanitize_text("usando sk-abcdef123456789 agora");
        assert!(!sanitized.contains("sk-abcdef123456789"));
        assert!(sanitized.contains(REDACTED));
    }

    #[test]
    fn redacts_key_value_pairs() {
        let sanitized = sanitize_text("Nvidia API_KEY=nvapi-secrethere e openai_token: abc123");
        assert!(!sanitized.contains("nvapi-secrethere"));
        assert!(!sanitized.contains("abc123"));
    }

    #[test]
    fn keeps_ordinary_text() {
        assert_eq!(sanitize_text("modelo kimi-k3"), "modelo kimi-k3");
    }

    #[test]
    fn truncates_long_fields() {
        let field = sanitize_field(&"x".repeat(MAX_FIELD_LEN + 50));
        assert!(field.chars().count() <= MAX_FIELD_LEN + 1);
    }

    #[test]
    fn pseudonym_is_stable() {
        assert_eq!(pseudonymize("sess-1"), pseudonymize("sess-1"));
        assert_ne!(pseudonymize("sess-1"), pseudonymize("sess-2"));
    }
}
