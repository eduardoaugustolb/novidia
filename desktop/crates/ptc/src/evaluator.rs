//! Evaluator of the PTC expression language.
//!
//! The evaluator is deterministic: it walks the parsed program, evaluates
//! expressions, calls host bindings asynchronously and captures the text the
//! program printed.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use crate::bindings::HostBindings;
use crate::parser::{BinaryOp, Expr, Stmt, UnaryOp};
use crate::types::{PtcFailure, PtcFailureKind};
use crate::value::{Env, UserFunction, Value, render};

type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Shared state of one execution.
pub(crate) struct EvalContext {
    /// Host functions callable by the program.
    pub host: HostBindings,
    /// Text printed by the program.
    stdout: Mutex<String>,
}

impl EvalContext {
    /// Builds an execution context.
    pub(crate) fn new(host: HostBindings) -> Self {
        Self {
            host,
            stdout: Mutex::new(String::new()),
        }
    }

    /// Appends text to the captured output.
    pub(crate) fn print(&self, text: &str) {
        if let Ok(mut stdout) = self.stdout.lock() {
            stdout.push_str(text);
        }
    }

    /// Takes the captured output.
    pub(crate) fn take_stdout(&self) -> String {
        match self.stdout.lock() {
            Ok(mut stdout) => std::mem::take(&mut *stdout),
            Err(poisoned) => {
                let mut stdout = poisoned.into_inner();
                std::mem::take(&mut *stdout)
            }
        }
    }
}

/// Result of running a statement list.
pub(crate) struct BlockOutcome {
    /// Value of the last evaluated expression statement.
    pub value: Option<Value>,
}

/// Evaluates one expression.
pub(crate) fn eval_expression<'expression, 'scope>(
    expression: &'expression Expr,
    env: &'scope mut Env,
    context: &'scope EvalContext,
) -> BoxFuture<'scope, Result<Value, PtcFailure>>
where
    'expression: 'scope,
{
    Box::pin(async move {
        match expression {
            Expr::Number(number) => Ok(Value::Number(*number)),
            Expr::Text(text) => Ok(Value::Text(text.clone())),
            Expr::Bool(flag) => Ok(Value::Bool(*flag)),
            Expr::Null => Ok(Value::Null),
            Expr::Ident(name) => {
                if let Some(value) = env.get(name) {
                    return Ok(value.clone());
                }
                if context.host.contains(name) {
                    return Err(PtcFailure::new(
                        PtcFailureKind::Exception,
                        format!("`{name}` is a host function and must be called"),
                    ));
                }
                Err(PtcFailure::new(
                    PtcFailureKind::Exception,
                    format!("undefined variable `{name}`"),
                ))
            }
            Expr::List(items) => {
                let mut values = Vec::with_capacity(items.len());
                for item in items {
                    values.push(eval_expression(item, &mut *env, context).await?);
                }
                Ok(Value::List(values))
            }
            Expr::Map(entries) => {
                let mut map = std::collections::BTreeMap::new();
                for (key, item) in entries {
                    let value = eval_expression(item, &mut *env, context).await?;
                    map.insert(key.clone(), value);
                }
                Ok(Value::Map(map))
            }
            Expr::Unary { op, operand } => {
                let value = eval_expression(operand, &mut *env, context).await?;
                match op {
                    UnaryOp::Not => Ok(Value::Bool(!truthy(&value))),
                    UnaryOp::Negate => match value {
                        Value::Number(number) => Ok(Value::Number(-number)),
                        other => Err(type_error("unary `-`", &other)),
                    },
                }
            }
            Expr::Binary { op, left, right } => {
                let left_value = eval_expression(left, &mut *env, context).await?;
                let right_value = eval_expression(right, &mut *env, context).await?;
                apply_binary(*op, &left_value, &right_value)
            }
            Expr::Member { object, name } => {
                let value = eval_expression(object, &mut *env, context).await?;
                match value {
                    Value::Map(map) => map.get(name).cloned().ok_or_else(|| {
                        PtcFailure::new(
                            PtcFailureKind::Exception,
                            format!("map has no member `{name}`"),
                        )
                    }),
                    other => Err(type_error("member access", &other)),
                }
            }
            Expr::Index { object, index } => {
                let value = eval_expression(object, &mut *env, context).await?;
                let key = eval_expression(index, &mut *env, context).await?;
                match (value, key) {
                    (Value::List(items), Value::Number(position)) => {
                        let position = position as usize;
                        items.get(position).cloned().ok_or_else(|| {
                            PtcFailure::new(
                                PtcFailureKind::Exception,
                                format!("list index {position} is out of range"),
                            )
                        })
                    }
                    (Value::Map(map), Value::Text(key)) => {
                        map.get(&key).cloned().ok_or_else(|| {
                            PtcFailure::new(
                                PtcFailureKind::Exception,
                                format!("map has no member `{key}`"),
                            )
                        })
                    }
                    (value, key) => Err(PtcFailure::new(
                        PtcFailureKind::Exception,
                        format!("cannot index {} with {}", describe(&value), describe(&key)),
                    )),
                }
            }
            Expr::Call { callee, args } => {
                let mut values = Vec::with_capacity(args.len());
                for argument in args {
                    values.push(eval_expression(argument, &mut *env, context).await?);
                }
                match callee.as_ref() {
                    Expr::Ident(name) => {
                        if let Some(value) = env.get(name).cloned() {
                            return call_value(value, values, context).await;
                        }
                        if let Some(value) = call_builtin(name, values.clone(), context).await? {
                            return Ok(value);
                        }
                        if context.host.contains(name) {
                            return context.host.call(name, values).await;
                        }
                        Err(PtcFailure::new(
                            PtcFailureKind::Exception,
                            format!("undefined function `{name}`"),
                        ))
                    }
                    other => {
                        let value = eval_expression(other, &mut *env, context).await?;
                        call_value(value, values, context).await
                    }
                }
            }
            Expr::Function(definition) => {
                let captured = Arc::new(Mutex::new(env.clone()));
                let function = Arc::new(UserFunction {
                    params: definition.params.clone(),
                    body: definition.body.clone(),
                    captured: Arc::clone(&captured),
                });
                Ok(Value::Function(function))
            }
        }
    })
}

/// Runs one statement list.
pub(crate) fn eval_block<'scope>(
    statements: &'scope [Stmt],
    env: &'scope mut Env,
    context: &'scope EvalContext,
    allow_return: bool,
) -> BoxFuture<'scope, Result<BlockOutcome, PtcFailure>> {
    Box::pin(async move {
        let mut last_value = None;
        for statement in statements {
            match statement {
                Stmt::Let { name, value } => {
                    let value = eval_expression(value, &mut *env, context).await?;
                    if let Value::Function(function) = &value {
                        let mut captured = match function.captured.lock() {
                            Ok(captured) => captured,
                            Err(poisoned) => poisoned.into_inner(),
                        };
                        captured.set(name, value.clone());
                    }
                    env.set(name, value);
                }
                Stmt::Assign { name, value } => {
                    if env.get(name).is_none() {
                        return Err(PtcFailure::new(
                            PtcFailureKind::Exception,
                            format!("undefined variable `{name}`"),
                        ));
                    }
                    let value = eval_expression(value, &mut *env, context).await?;
                    env.set(name, value);
                }
                Stmt::Return(value) => {
                    if !allow_return {
                        return Err(PtcFailure::new(
                            PtcFailureKind::Exception,
                            "top-level `return` is only supported in function-body mode",
                        ));
                    }
                    let value = match value {
                        Some(expression) => {
                            Some(eval_expression(expression, &mut *env, context).await?)
                        }
                        None => None,
                    };
                    return Ok(BlockOutcome { value });
                }
                Stmt::Expression(expression) => {
                    let value = eval_expression(expression, &mut *env, context).await?;
                    last_value = Some(value);
                }
            }
        }
        Ok(BlockOutcome { value: last_value })
    })
}

async fn call_value(
    value: Value,
    args: Vec<Value>,
    context: &EvalContext,
) -> Result<Value, PtcFailure> {
    match value {
        Value::Function(function) => call_user_function(function, args, context).await,
        other => Err(type_error("a call", &other)),
    }
}

async fn call_user_function(
    function: Arc<UserFunction>,
    args: Vec<Value>,
    context: &EvalContext,
) -> Result<Value, PtcFailure> {
    if args.len() != function.params.len() {
        return Err(PtcFailure::new(
            PtcFailureKind::Exception,
            format!(
                "function expects {} argument(s), found {}",
                function.params.len(),
                args.len()
            ),
        ));
    }
    let captured = match function.captured.lock() {
        Ok(captured) => captured.clone(),
        Err(poisoned) => poisoned.into_inner().clone(),
    };
    let mut local = captured;
    for (parameter, argument) in function.params.iter().zip(args) {
        local.set(parameter, argument);
    }
    let outcome = eval_block(&function.body, &mut local, context, true).await?;
    Ok(outcome.value.unwrap_or(Value::Null))
}

async fn call_builtin(
    name: &str,
    args: Vec<Value>,
    context: &EvalContext,
) -> Result<Option<Value>, PtcFailure> {
    match name {
        "print" | "inspect" => {
            let mut rendered = String::new();
            for (index, argument) in args.iter().enumerate() {
                if index > 0 {
                    rendered.push(' ');
                }
                rendered.push_str(&render(argument));
            }
            rendered.push('\n');
            context.print(&rendered);
            Ok(Some(Value::Null))
        }
        "delay" => {
            let milliseconds = match args.first() {
                Some(Value::Number(number)) if *number >= 0.0 => *number as u64,
                Some(other) => {
                    return Err(PtcFailure::new(
                        PtcFailureKind::Exception,
                        format!(
                            "`delay` expects a number of milliseconds, found {}",
                            describe(other)
                        ),
                    ));
                }
                None => {
                    return Err(PtcFailure::new(
                        PtcFailureKind::Exception,
                        "`delay` expects a number of milliseconds",
                    ));
                }
            };
            tokio::time::sleep(std::time::Duration::from_millis(milliseconds)).await;
            Ok(Some(Value::Null))
        }
        _ => Ok(None),
    }
}

fn apply_binary(op: BinaryOp, left: &Value, right: &Value) -> Result<Value, PtcFailure> {
    match op {
        BinaryOp::Add => match (left, right) {
            (Value::Number(left), Value::Number(right)) => Ok(Value::Number(left + right)),
            (Value::Text(left), Value::Text(right)) => Ok(Value::Text(format!("{left}{right}"))),
            (Value::List(left), Value::List(right)) => {
                let mut items = left.clone();
                items.extend(right.clone());
                Ok(Value::List(items))
            }
            _ => Err(PtcFailure::new(
                PtcFailureKind::Exception,
                format!("cannot add {} and {}", describe(left), describe(right)),
            )),
        },
        BinaryOp::Subtract | BinaryOp::Multiply | BinaryOp::Divide | BinaryOp::Remainder => {
            match (left, right) {
                (Value::Number(left), Value::Number(right)) => {
                    if *right == 0.0 && matches!(op, BinaryOp::Divide | BinaryOp::Remainder) {
                        let label = if matches!(op, BinaryOp::Divide) {
                            "division"
                        } else {
                            "remainder"
                        };
                        return Err(PtcFailure::new(
                            PtcFailureKind::Exception,
                            format!("{label} by zero"),
                        ));
                    }
                    let result = match op {
                        BinaryOp::Subtract => left - right,
                        BinaryOp::Multiply => left * right,
                        BinaryOp::Divide => left / right,
                        _ => left % right,
                    };
                    Ok(Value::Number(result))
                }
                _ => Err(type_error("an arithmetic operation", left)),
            }
        }
        BinaryOp::Equal => Ok(Value::Bool(values_equal(left, right))),
        BinaryOp::NotEqual => Ok(Value::Bool(!values_equal(left, right))),
        BinaryOp::Less | BinaryOp::LessEqual | BinaryOp::Greater | BinaryOp::GreaterEqual => {
            match (left, right) {
                (Value::Number(left), Value::Number(right)) => {
                    let ordering = left.partial_cmp(right);
                    Ok(Value::Bool(compare_ordering(ordering, op)))
                }
                (Value::Text(left), Value::Text(right)) => {
                    let ordering = left.partial_cmp(right);
                    Ok(Value::Bool(compare_ordering(ordering, op)))
                }
                _ => Err(PtcFailure::new(
                    PtcFailureKind::Exception,
                    format!("cannot compare {} and {}", describe(left), describe(right)),
                )),
            }
        }
        BinaryOp::And => Ok(Value::Bool(truthy(left) && truthy(right))),
        BinaryOp::Or => Ok(Value::Bool(truthy(left) || truthy(right))),
    }
}

fn compare_ordering(ordering: Option<std::cmp::Ordering>, op: BinaryOp) -> bool {
    let Some(ordering) = ordering else {
        return false;
    };
    match op {
        BinaryOp::Less => ordering.is_lt(),
        BinaryOp::LessEqual => ordering.is_le(),
        BinaryOp::Greater => ordering.is_gt(),
        BinaryOp::GreaterEqual => ordering.is_ge(),
        _ => false,
    }
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => *number != 0.0,
        Value::Text(text) => !text.is_empty(),
        Value::List(items) => !items.is_empty(),
        Value::Map(entries) => !entries.is_empty(),
        Value::Function(_) => true,
    }
}

fn values_equal(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Null, Value::Null) => true,
        (Value::Bool(left), Value::Bool(right)) => left == right,
        (Value::Number(left), Value::Number(right)) => left == right,
        (Value::Text(left), Value::Text(right)) => left == right,
        (Value::List(left), Value::List(right)) => {
            left.len() == right.len()
                && left
                    .iter()
                    .zip(right.iter())
                    .all(|(left, right)| values_equal(left, right))
        }
        (Value::Map(left), Value::Map(right)) => {
            left.len() == right.len()
                && left.iter().all(|(key, value)| match right.get(key) {
                    Some(other) => values_equal(value, other),
                    None => false,
                })
        }
        _ => false,
    }
}

fn type_error(operation: &str, value: &Value) -> PtcFailure {
    PtcFailure::new(
        PtcFailureKind::Exception,
        format!("{operation} does not accept {}", describe(value)),
    )
}

fn describe(value: &Value) -> String {
    match value {
        Value::Null => "null".to_owned(),
        Value::Bool(flag) => format!("boolean `{flag}`"),
        Value::Number(number) => format!("number `{number}`"),
        Value::Text(text) => format!("string {text:?}"),
        Value::List(_) => "a list".to_owned(),
        Value::Map(_) => "a map".to_owned(),
        Value::Function(_) => "a function".to_owned(),
    }
}
