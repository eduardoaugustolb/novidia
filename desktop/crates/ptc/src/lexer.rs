//! Tokenizer of the PTC expression language.
//!
//! The language is intentionally small and deterministic: literals, lists,
//! maps, variables, arithmetic, comparison, logical operators, calls and
//! simple function definitions. Newlines separate statements.

use thiserror::Error;

/// One token of the expression language.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Token {
    /// Identifier or keyword-free name.
    Ident(String),
    /// Numeric literal.
    Number(f64),
    /// String literal.
    Text(String),
    /// `+`
    Plus,
    /// `-`
    Minus,
    /// `*`
    Star,
    /// `/`
    Slash,
    /// `%`
    Percent,
    /// `!`
    Bang,
    /// `!=`
    BangEqual,
    /// `=`
    Equal,
    /// `==`
    EqualEqual,
    /// `<`
    Less,
    /// `<=`
    LessEqual,
    /// `>`
    Greater,
    /// `>=`
    GreaterEqual,
    /// `&&`
    AndAnd,
    /// `||`
    OrOr,
    /// `(`
    LeftParen,
    /// `)`
    RightParen,
    /// `{`
    LeftBrace,
    /// `}`
    RightBrace,
    /// `[`
    LeftBracket,
    /// `]`
    RightBracket,
    /// `,`
    Comma,
    /// `;`
    Semicolon,
    /// `:`
    Colon,
    /// `.`
    Dot,
    /// `let`
    Let,
    /// `fn`
    Fn,
    /// `return`
    Return,
    /// `true`
    True,
    /// `false`
    False,
    /// `null`
    Null,
    /// End of a logical line.
    Newline,
    /// End of source.
    Eof,
}

impl Token {
    /// Human-readable name used in parse diagnostics.
    pub(crate) fn describe(&self) -> String {
        match self {
            Token::Ident(name) => format!("identifier `{name}`"),
            Token::Number(value) => format!("number `{value}`"),
            Token::Text(value) => format!("string {value:?}"),
            Token::Plus => "`+`".to_owned(),
            Token::Minus => "`-`".to_owned(),
            Token::Star => "`*`".to_owned(),
            Token::Slash => "`/`".to_owned(),
            Token::Percent => "`%`".to_owned(),
            Token::Bang => "`!`".to_owned(),
            Token::BangEqual => "`!=`".to_owned(),
            Token::Equal => "`=`".to_owned(),
            Token::EqualEqual => "`==`".to_owned(),
            Token::Less => "`<`".to_owned(),
            Token::LessEqual => "`<=`".to_owned(),
            Token::Greater => "`>`".to_owned(),
            Token::GreaterEqual => "`>=`".to_owned(),
            Token::AndAnd => "`&&`".to_owned(),
            Token::OrOr => "`||`".to_owned(),
            Token::LeftParen => "`(`".to_owned(),
            Token::RightParen => "`)`".to_owned(),
            Token::LeftBrace => "`{`".to_owned(),
            Token::RightBrace => "`}`".to_owned(),
            Token::LeftBracket => "`[`".to_owned(),
            Token::RightBracket => "`]`".to_owned(),
            Token::Comma => "`,`".to_owned(),
            Token::Semicolon => "`;`".to_owned(),
            Token::Colon => "`:`".to_owned(),
            Token::Dot => "`.`".to_owned(),
            Token::Let => "`let`".to_owned(),
            Token::Fn => "`fn`".to_owned(),
            Token::Return => "`return`".to_owned(),
            Token::True => "`true`".to_owned(),
            Token::False => "`false`".to_owned(),
            Token::Null => "`null`".to_owned(),
            Token::Newline => "end of line".to_owned(),
            Token::Eof => "end of program".to_owned(),
        }
    }
}

/// Lexical error of the expression language.
#[derive(Debug, Error)]
#[error("syntax error: {message} (line {line}, column {column})")]
pub(crate) struct LexError {
    /// What went wrong.
    pub message: String,
    /// One-based line of the offending character.
    pub line: usize,
    /// One-based column of the offending character.
    pub column: usize,
}

/// Splits source into tokens.
pub(crate) fn tokenize(source: &str) -> Result<Vec<Token>, LexError> {
    let chars: Vec<char> = source.chars().collect();
    let mut tokens = Vec::new();
    let mut index = 0usize;
    let mut line = 1usize;
    let mut column = 1usize;

    while index < chars.len() {
        let current = chars[index];
        match current {
            ' ' | '\t' | '\r' => {
                index += 1;
                column += 1;
            }
            '\n' => {
                tokens.push(Token::Newline);
                index += 1;
                line += 1;
                column = 1;
            }
            '/' if chars.get(index + 1) == Some(&'/') => {
                while index < chars.len() && chars[index] != '\n' {
                    index += 1;
                    column += 1;
                }
            }
            '/' if chars.get(index + 1) == Some(&'*') => {
                let start_line = line;
                let start_column = column;
                index += 2;
                column += 2;
                let mut closed = false;
                while index < chars.len() {
                    if chars[index] == '*' && chars.get(index + 1) == Some(&'/') {
                        index += 2;
                        column += 2;
                        closed = true;
                        break;
                    }
                    if chars[index] == '\n' {
                        line += 1;
                        column = 1;
                    } else {
                        column += 1;
                    }
                    index += 1;
                }
                if !closed {
                    return Err(LexError {
                        message: "unterminated block comment".to_owned(),
                        line: start_line,
                        column: start_column,
                    });
                }
            }
            '"' | '\'' => {
                let quote = current;
                let start_line = line;
                let start_column = column;
                index += 1;
                column += 1;
                let mut text = String::new();
                let mut closed = false;
                while index < chars.len() {
                    let character = chars[index];
                    if character == quote {
                        index += 1;
                        column += 1;
                        closed = true;
                        break;
                    }
                    if character == '\n' {
                        break;
                    }
                    if character == '\\' {
                        index += 1;
                        column += 1;
                        let Some(escaped) = chars.get(index).copied() else {
                            break;
                        };
                        match escaped {
                            'n' => text.push('\n'),
                            'r' => text.push('\r'),
                            't' => text.push('\t'),
                            '0' => text.push('\0'),
                            '\\' => text.push('\\'),
                            '"' => text.push('"'),
                            '\'' => text.push('\''),
                            'u' => {
                                let mut digits = String::new();
                                let mut cursor = index + 1;
                                while digits.len() < 4 && cursor < chars.len() {
                                    let digit = chars[cursor];
                                    if digit.is_ascii_hexdigit() {
                                        digits.push(digit);
                                        cursor += 1;
                                    } else {
                                        break;
                                    }
                                }
                                if digits.len() != 4 {
                                    return Err(LexError {
                                        message: "invalid unicode escape".to_owned(),
                                        line: start_line,
                                        column: start_column,
                                    });
                                }
                                let code =
                                    u32::from_str_radix(&digits, 16).map_err(|_| LexError {
                                        message: "invalid unicode escape".to_owned(),
                                        line: start_line,
                                        column: start_column,
                                    })?;
                                let Some(character) = char::from_u32(code) else {
                                    return Err(LexError {
                                        message: "invalid unicode escape".to_owned(),
                                        line: start_line,
                                        column: start_column,
                                    });
                                };
                                text.push(character);
                                index = cursor;
                                column += 5;
                                continue;
                            }
                            other => text.push(other),
                        }
                        index += 1;
                        column += 1;
                        continue;
                    }
                    text.push(character);
                    index += 1;
                    column += 1;
                }
                if !closed {
                    return Err(LexError {
                        message: "unterminated string literal".to_owned(),
                        line: start_line,
                        column: start_column,
                    });
                }
                tokens.push(Token::Text(text));
            }
            character if character.is_ascii_digit() => {
                let start = index;
                while index < chars.len() && chars[index].is_ascii_digit() {
                    index += 1;
                    column += 1;
                }
                if index < chars.len()
                    && chars[index] == '.'
                    && chars
                        .get(index + 1)
                        .is_some_and(|next| next.is_ascii_digit())
                {
                    index += 1;
                    column += 1;
                    while index < chars.len() && chars[index].is_ascii_digit() {
                        index += 1;
                        column += 1;
                    }
                }
                if index < chars.len() && (chars[index] == 'e' || chars[index] == 'E') {
                    let mut cursor = index + 1;
                    if cursor < chars.len() && (chars[cursor] == '+' || chars[cursor] == '-') {
                        cursor += 1;
                    }
                    if cursor < chars.len() && chars[cursor].is_ascii_digit() {
                        cursor += 1;
                        while cursor < chars.len() && chars[cursor].is_ascii_digit() {
                            cursor += 1;
                        }
                        let consumed = cursor - index;
                        index = cursor;
                        column += consumed;
                    }
                }
                let literal: String = chars[start..index].iter().collect();
                let value = literal.parse::<f64>().map_err(|_| LexError {
                    message: format!("invalid number literal `{literal}`"),
                    line,
                    column,
                })?;
                tokens.push(Token::Number(value));
            }
            character if character.is_alphabetic() || character == '_' => {
                let start = index;
                while index < chars.len() && (chars[index].is_alphanumeric() || chars[index] == '_')
                {
                    index += 1;
                    column += 1;
                }
                let word: String = chars[start..index].iter().collect();
                let token = match word.as_str() {
                    "let" => Token::Let,
                    "fn" => Token::Fn,
                    "return" => Token::Return,
                    "true" => Token::True,
                    "false" => Token::False,
                    "null" => Token::Null,
                    _ => Token::Ident(word),
                };
                tokens.push(token);
            }
            _ => {
                let (token, width) = match current {
                    '+' => (Token::Plus, 1),
                    '-' => (Token::Minus, 1),
                    '*' => (Token::Star, 1),
                    '/' => (Token::Slash, 1),
                    '%' => (Token::Percent, 1),
                    '(' => (Token::LeftParen, 1),
                    ')' => (Token::RightParen, 1),
                    '{' => (Token::LeftBrace, 1),
                    '}' => (Token::RightBrace, 1),
                    '[' => (Token::LeftBracket, 1),
                    ']' => (Token::RightBracket, 1),
                    ',' => (Token::Comma, 1),
                    ';' => (Token::Semicolon, 1),
                    ':' => (Token::Colon, 1),
                    '.' => (Token::Dot, 1),
                    '!' => {
                        if chars.get(index + 1) == Some(&'=') {
                            (Token::BangEqual, 2)
                        } else {
                            (Token::Bang, 1)
                        }
                    }
                    '=' => {
                        if chars.get(index + 1) == Some(&'=') {
                            (Token::EqualEqual, 2)
                        } else {
                            (Token::Equal, 1)
                        }
                    }
                    '<' => {
                        if chars.get(index + 1) == Some(&'=') {
                            (Token::LessEqual, 2)
                        } else {
                            (Token::Less, 1)
                        }
                    }
                    '>' => {
                        if chars.get(index + 1) == Some(&'=') {
                            (Token::GreaterEqual, 2)
                        } else {
                            (Token::Greater, 1)
                        }
                    }
                    '&' => {
                        if chars.get(index + 1) == Some(&'&') {
                            (Token::AndAnd, 2)
                        } else {
                            return Err(LexError {
                                message: "unexpected character `&`".to_owned(),
                                line,
                                column,
                            });
                        }
                    }
                    '|' => {
                        if chars.get(index + 1) == Some(&'|') {
                            (Token::OrOr, 2)
                        } else {
                            return Err(LexError {
                                message: "unexpected character `|`".to_owned(),
                                line,
                                column,
                            });
                        }
                    }
                    other => {
                        return Err(LexError {
                            message: format!("unexpected character `{other}`"),
                            line,
                            column,
                        });
                    }
                };
                tokens.push(token);
                index += width;
                column += width;
            }
        }
    }

    tokens.push(Token::Eof);
    Ok(tokens)
}
