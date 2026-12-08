//! Recursive-descent parser of the PTC expression language.
//!
//! The grammar is documented in the crate README of the module: literals,
//! lists, maps, variables, operators, calls, member access, index access and
//! simple function definitions.

use std::sync::Arc;

use thiserror::Error;

use crate::lexer::{Token, tokenize};

static EOF_TOKEN: Token = Token::Eof;

/// Parse error of the expression language.
#[derive(Debug, Error)]
#[error("syntax error: {message}")]
pub(crate) struct ParseError {
    /// What went wrong.
    pub message: String,
}

/// Unary operator.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum UnaryOp {
    /// `!`
    Not,
    /// `-`
    Negate,
}

/// Binary operator.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum BinaryOp {
    /// `+`
    Add,
    /// `-`
    Subtract,
    /// `*`
    Multiply,
    /// `/`
    Divide,
    /// `%`
    Remainder,
    /// `==`
    Equal,
    /// `!=`
    NotEqual,
    /// `<`
    Less,
    /// `<=`
    LessEqual,
    /// `>`
    Greater,
    /// `>=`
    GreaterEqual,
    /// `&&`
    And,
    /// `||`
    Or,
}

/// Expression node.
#[derive(Clone, Debug)]
pub(crate) enum Expr {
    /// Number literal.
    Number(f64),
    /// String literal.
    Text(String),
    /// Boolean literal.
    Bool(bool),
    /// Null literal.
    Null,
    /// Variable reference.
    Ident(String),
    /// List literal.
    List(Vec<Expr>),
    /// Map literal, preserving the declaration order of the keys.
    Map(Vec<(String, Expr)>),
    /// Unary operation.
    Unary {
        /// Operator.
        op: UnaryOp,
        /// Operand.
        operand: Box<Expr>,
    },
    /// Binary operation.
    Binary {
        /// Operator.
        op: BinaryOp,
        /// Left operand.
        left: Box<Expr>,
        /// Right operand.
        right: Box<Expr>,
    },
    /// Function call.
    Call {
        /// Callee expression.
        callee: Box<Expr>,
        /// Positional arguments.
        args: Vec<Expr>,
    },
    /// Member access on a map.
    Member {
        /// Object expression.
        object: Box<Expr>,
        /// Member name.
        name: String,
    },
    /// Index access on a list or a map.
    Index {
        /// Object expression.
        object: Box<Expr>,
        /// Index expression.
        index: Box<Expr>,
    },
    /// Function literal.
    Function(Arc<UserFunctionDef>),
}

/// Definition of a user function.
#[derive(Clone, Debug)]
pub(crate) struct UserFunctionDef {
    /// Parameter names.
    pub params: Vec<String>,
    /// Body statements.
    pub body: Vec<Stmt>,
}

/// Statement node.
#[derive(Clone, Debug)]
pub(crate) enum Stmt {
    /// Variable declaration.
    Let {
        /// Declared name.
        name: String,
        /// Initial value.
        value: Expr,
    },
    /// Assignment to an existing variable.
    Assign {
        /// Assigned name.
        name: String,
        /// New value.
        value: Expr,
    },
    /// Return statement.
    Return(Option<Expr>),
    /// Expression statement.
    Expression(Expr),
}

/// Parser over a token stream.
pub(crate) struct Parser {
    tokens: Vec<Token>,
    position: usize,
}

impl Parser {
    /// Builds a parser for source code.
    pub(crate) fn new(source: &str) -> Result<Self, ParseError> {
        let tokens = tokenize(source).map_err(|error| ParseError {
            message: error.to_string(),
        })?;
        Ok(Self {
            tokens,
            position: 0,
        })
    }

    fn peek(&self) -> &Token {
        self.tokens.get(self.position).unwrap_or(&EOF_TOKEN)
    }

    fn peek_at(&self, offset: usize) -> &Token {
        self.tokens
            .get(self.position + offset)
            .unwrap_or(&EOF_TOKEN)
    }

    fn advance(&mut self) -> Token {
        let token = self.peek().clone();
        if self.position < self.tokens.len() {
            self.position += 1;
        }
        token
    }

    fn matches(&mut self, expected: &Token) -> bool {
        if self.peek() == expected {
            self.position += 1;
            true
        } else {
            false
        }
    }

    fn consume(&mut self, expected: &Token, what: &str) -> Result<(), ParseError> {
        if self.matches(expected) {
            return Ok(());
        }
        Err(ParseError {
            message: format!("expected {what}, found {}", self.peek().describe()),
        })
    }

    fn skip_newlines(&mut self) {
        while matches!(self.peek(), Token::Newline) {
            self.position += 1;
        }
    }

    fn skip_terminators(&mut self) {
        while matches!(self.peek(), Token::Newline | Token::Semicolon) {
            self.position += 1;
        }
    }

    /// Parses every statement of the program.
    pub(crate) fn parse_program(&mut self) -> Result<Vec<Stmt>, ParseError> {
        let mut statements = Vec::new();
        loop {
            self.skip_terminators();
            if matches!(self.peek(), Token::Eof) {
                break;
            }
            statements.push(self.parse_statement()?);
        }
        Ok(statements)
    }

    /// Parses the next statement of the program.
    pub(crate) fn parse_next_statement(&mut self) -> Result<Option<Stmt>, ParseError> {
        self.skip_terminators();
        if matches!(self.peek(), Token::Eof) {
            return Ok(None);
        }
        Ok(Some(self.parse_statement()?))
    }

    fn parse_statement(&mut self) -> Result<Stmt, ParseError> {
        match self.peek().clone() {
            Token::Let => {
                self.advance();
                let name = self.parse_identifier()?;
                self.consume(&Token::Equal, "`=` after the declared name")?;
                let value = self.parse_expression()?;
                self.finish_statement();
                Ok(Stmt::Let { name, value })
            }
            Token::Return => {
                self.advance();
                let value = if matches!(self.peek(), Token::Newline | Token::Semicolon | Token::Eof)
                {
                    None
                } else {
                    Some(self.parse_expression()?)
                };
                self.finish_statement();
                Ok(Stmt::Return(value))
            }
            Token::Ident(name) if self.peek_at(1) == &Token::Equal => {
                self.advance();
                self.advance();
                let value = self.parse_expression()?;
                self.finish_statement();
                Ok(Stmt::Assign { name, value })
            }
            _ => {
                let expression = self.parse_expression()?;
                self.finish_statement();
                Ok(Stmt::Expression(expression))
            }
        }
    }

    fn finish_statement(&mut self) {
        self.matches(&Token::Semicolon);
    }

    fn parse_identifier(&mut self) -> Result<String, ParseError> {
        match self.advance() {
            Token::Ident(name) => Ok(name),
            other => Err(ParseError {
                message: format!("expected an identifier, found {}", other.describe()),
            }),
        }
    }

    fn parse_expression(&mut self) -> Result<Expr, ParseError> {
        self.parse_or()
    }

    fn parse_or(&mut self) -> Result<Expr, ParseError> {
        let mut left = self.parse_and()?;
        while self.matches(&Token::OrOr) {
            self.skip_newlines();
            let right = self.parse_and()?;
            left = Expr::Binary {
                op: BinaryOp::Or,
                left: Box::new(left),
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    fn parse_and(&mut self) -> Result<Expr, ParseError> {
        let mut left = self.parse_equality()?;
        while self.matches(&Token::AndAnd) {
            self.skip_newlines();
            let right = self.parse_equality()?;
            left = Expr::Binary {
                op: BinaryOp::And,
                left: Box::new(left),
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    fn parse_equality(&mut self) -> Result<Expr, ParseError> {
        let mut left = self.parse_comparison()?;
        loop {
            let op = if self.matches(&Token::EqualEqual) {
                BinaryOp::Equal
            } else if self.matches(&Token::BangEqual) {
                BinaryOp::NotEqual
            } else {
                break;
            };
            self.skip_newlines();
            let right = self.parse_comparison()?;
            left = Expr::Binary {
                op,
                left: Box::new(left),
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    fn parse_comparison(&mut self) -> Result<Expr, ParseError> {
        let mut left = self.parse_additive()?;
        loop {
            let op = if self.matches(&Token::LessEqual) {
                BinaryOp::LessEqual
            } else if self.matches(&Token::Less) {
                BinaryOp::Less
            } else if self.matches(&Token::GreaterEqual) {
                BinaryOp::GreaterEqual
            } else if self.matches(&Token::Greater) {
                BinaryOp::Greater
            } else {
                break;
            };
            self.skip_newlines();
            let right = self.parse_additive()?;
            left = Expr::Binary {
                op,
                left: Box::new(left),
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    fn parse_additive(&mut self) -> Result<Expr, ParseError> {
        let mut left = self.parse_multiplicative()?;
        loop {
            let op = if self.matches(&Token::Plus) {
                BinaryOp::Add
            } else if self.matches(&Token::Minus) {
                BinaryOp::Subtract
            } else {
                break;
            };
            self.skip_newlines();
            let right = self.parse_multiplicative()?;
            left = Expr::Binary {
                op,
                left: Box::new(left),
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    fn parse_multiplicative(&mut self) -> Result<Expr, ParseError> {
        let mut left = self.parse_unary()?;
        loop {
            let op = if self.matches(&Token::Star) {
                BinaryOp::Multiply
            } else if self.matches(&Token::Slash) {
                BinaryOp::Divide
            } else if self.matches(&Token::Percent) {
                BinaryOp::Remainder
            } else {
                break;
            };
            self.skip_newlines();
            let right = self.parse_unary()?;
            left = Expr::Binary {
                op,
                left: Box::new(left),
                right: Box::new(right),
            };
        }
        Ok(left)
    }

    fn parse_unary(&mut self) -> Result<Expr, ParseError> {
        let op = if self.matches(&Token::Bang) {
            Some(UnaryOp::Not)
        } else if self.matches(&Token::Minus) {
            Some(UnaryOp::Negate)
        } else {
            None
        };
        match op {
            Some(op) => {
                self.skip_newlines();
                let operand = self.parse_unary()?;
                Ok(Expr::Unary {
                    op,
                    operand: Box::new(operand),
                })
            }
            None => self.parse_postfix(),
        }
    }

    fn parse_postfix(&mut self) -> Result<Expr, ParseError> {
        let mut expression = self.parse_primary()?;
        loop {
            if self.matches(&Token::LeftParen) {
                let mut args = Vec::new();
                self.skip_newlines();
                if !matches!(self.peek(), Token::RightParen) {
                    loop {
                        self.skip_newlines();
                        args.push(self.parse_expression()?);
                        self.skip_newlines();
                        if !self.matches(&Token::Comma) {
                            break;
                        }
                    }
                }
                self.skip_newlines();
                self.consume(&Token::RightParen, "`)` after the argument list")?;
                expression = Expr::Call {
                    callee: Box::new(expression),
                    args,
                };
            } else if self.matches(&Token::Dot) {
                let name = self.parse_identifier()?;
                expression = Expr::Member {
                    object: Box::new(expression),
                    name,
                };
            } else if self.matches(&Token::LeftBracket) {
                self.skip_newlines();
                let index = self.parse_expression()?;
                self.skip_newlines();
                self.consume(&Token::RightBracket, "`]` after the index")?;
                expression = Expr::Index {
                    object: Box::new(expression),
                    index: Box::new(index),
                };
            } else {
                break;
            }
        }
        Ok(expression)
    }

    fn parse_primary(&mut self) -> Result<Expr, ParseError> {
        match self.peek().clone() {
            Token::Number(value) => {
                self.advance();
                Ok(Expr::Number(value))
            }
            Token::Text(value) => {
                self.advance();
                Ok(Expr::Text(value))
            }
            Token::True => {
                self.advance();
                Ok(Expr::Bool(true))
            }
            Token::False => {
                self.advance();
                Ok(Expr::Bool(false))
            }
            Token::Null => {
                self.advance();
                Ok(Expr::Null)
            }
            Token::Ident(name) => {
                self.advance();
                Ok(Expr::Ident(name))
            }
            Token::LeftParen => {
                self.advance();
                self.skip_newlines();
                let inner = self.parse_expression()?;
                self.skip_newlines();
                self.consume(&Token::RightParen, "`)` after the expression")?;
                Ok(inner)
            }
            Token::LeftBracket => {
                self.advance();
                let mut items = Vec::new();
                self.skip_newlines();
                if !matches!(self.peek(), Token::RightBracket) {
                    loop {
                        self.skip_newlines();
                        items.push(self.parse_expression()?);
                        self.skip_newlines();
                        if !self.matches(&Token::Comma) {
                            break;
                        }
                    }
                }
                self.skip_newlines();
                self.consume(&Token::RightBracket, "`]` after the list")?;
                Ok(Expr::List(items))
            }
            Token::LeftBrace => {
                self.advance();
                let mut entries = Vec::new();
                self.skip_newlines();
                if !matches!(self.peek(), Token::RightBrace) {
                    loop {
                        self.skip_newlines();
                        let key = match self.peek().clone() {
                            Token::Ident(name) => {
                                self.advance();
                                name
                            }
                            Token::Text(text) => {
                                self.advance();
                                text
                            }
                            other => {
                                return Err(ParseError {
                                    message: format!(
                                        "expected a map key, found {}",
                                        other.describe()
                                    ),
                                });
                            }
                        };
                        self.consume(&Token::Colon, "`:` after the map key")?;
                        self.skip_newlines();
                        let value = self.parse_expression()?;
                        entries.push((key, value));
                        self.skip_newlines();
                        if !self.matches(&Token::Comma) {
                            break;
                        }
                    }
                }
                self.skip_newlines();
                self.consume(&Token::RightBrace, "`}` after the map")?;
                Ok(Expr::Map(entries))
            }
            Token::Fn => {
                self.advance();
                self.consume(&Token::LeftParen, "`(` after `fn`")?;
                let mut params = Vec::new();
                self.skip_newlines();
                if !matches!(self.peek(), Token::RightParen) {
                    loop {
                        self.skip_newlines();
                        params.push(self.parse_identifier()?);
                        self.skip_newlines();
                        if !self.matches(&Token::Comma) {
                            break;
                        }
                    }
                }
                self.skip_newlines();
                self.consume(&Token::RightParen, "`)` after the parameter list")?;
                self.consume(&Token::LeftBrace, "`{` before the function body")?;
                let body = self.parse_block()?;
                Ok(Expr::Function(Arc::new(UserFunctionDef { params, body })))
            }
            other => Err(ParseError {
                message: format!("unexpected {}", other.describe()),
            }),
        }
    }

    fn parse_block(&mut self) -> Result<Vec<Stmt>, ParseError> {
        let mut statements = Vec::new();
        loop {
            self.skip_terminators();
            if matches!(self.peek(), Token::RightBrace) {
                self.advance();
                break;
            }
            if matches!(self.peek(), Token::Eof) {
                return Err(ParseError {
                    message: "unterminated function body: expected `}`".to_owned(),
                });
            }
            statements.push(self.parse_statement()?);
        }
        Ok(statements)
    }
}
