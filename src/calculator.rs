//! Arithmetic tool used by the SwarmAI quickstart.
use crate::llm::{Tool, ToolDefinition};
use serde_json::{json, Map, Value};

pub struct Calculator;

impl Tool for Calculator {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: "calculator".into(),
            description:
                "Evaluate a decimal arithmetic expression using +, -, *, /, %, and parentheses."
                    .into(),
            parameters: json!({"type":"object","properties":{"expression":{"type":"string"}},"required":["expression"]}),
        }
    }
    fn invoke(&self, args: &Map<String, Value>) -> Result<String, String> {
        let expr = args
            .get("expression")
            .and_then(Value::as_str)
            .ok_or("calculator requires a string expression")?;
        Ok(match evaluate(expr) {
            Ok(value) if value == 0.0 => "0".into(),
            Ok(value) if value == f64::INFINITY => "Infinity".into(),
            Ok(value) if value == f64::NEG_INFINITY => "-Infinity".into(),
            Ok(value) => value.to_string(),
            Err(error) => format!("Error: {error}"),
        })
    }
}

fn precedence(op: u8) -> u8 {
    match op {
        b'+' | b'-' => 1,
        b'*' | b'/' | b'%' => 2,
        b'~' | b'#' => 3,
        _ => 0,
    }
}

fn apply(op: u8, values: &mut Vec<f64>) -> Result<(), String> {
    let rhs = values.pop().ok_or("missing operand")?;
    let result = match op {
        b'~' => -rhs,
        b'#' => rhs,
        _ => {
            let lhs = values.pop().ok_or("missing left operand")?;
            match op {
                b'+' => lhs + rhs,
                b'-' => lhs - rhs,
                b'*' => lhs * rhs,
                b'/' if rhs == 0.0 => return Err("Division by zero".into()),
                b'%' if rhs == 0.0 => return Err("Modulo by zero".into()),
                b'/' => lhs / rhs,
                b'%' => lhs % rhs,
                _ => return Err("unmatched '('".into()),
            }
        }
    };
    values.push(result);
    Ok(())
}

/// Evaluate the Java calculator's operator subset without a script engine.
pub fn evaluate(expression: &str) -> Result<f64, String> {
    let src = expression.trim().as_bytes();
    let mut values = Vec::new();
    let mut operators = Vec::new();
    let mut operand = true;
    let mut i = 0;
    while i < src.len() {
        let token = src[i];
        i += 1;
        match token {
            b' ' => {}
            b'0'..=b'9' | b'.' if operand => {
                let start = i - 1;
                while i < src.len() && (src[i].is_ascii_digit() || src[i] == b'.') {
                    i += 1;
                }
                let number = std::str::from_utf8(&src[start..i])
                    .unwrap()
                    .parse()
                    .map_err(|_| format!("invalid number at byte {start}"))?;
                values.push(number);
                operand = false;
            }
            b'(' if operand => operators.push(token),
            b'+' | b'-' if operand => operators.push(if token == b'-' { b'~' } else { b'#' }),
            b')' if !operand => loop {
                let op = operators.pop().ok_or("unmatched ')'")?;
                if op == b'(' {
                    break;
                }
                apply(op, &mut values)?;
            },
            b'+' | b'-' | b'*' | b'/' | b'%' if !operand => {
                while operators
                    .last()
                    .is_some_and(|&op| precedence(op) >= precedence(token))
                {
                    apply(operators.pop().unwrap(), &mut values)?;
                }
                operators.push(token);
                operand = true;
            }
            _ => return Err(format!("unexpected token at byte {}", i - 1)),
        }
    }
    if operand {
        return Err("expected a number".into());
    }
    while let Some(op) = operators.pop() {
        if op == b'(' {
            return Err("unmatched '('".into());
        }
        apply(op, &mut values)?;
    }
    values.pop().ok_or("empty expression".into())
}
