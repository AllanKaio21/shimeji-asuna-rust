//! Recursive-descent evaluator for Shimeji-ee `${...}` and `#{...}` expressions.
//!
//! Supports all operators, `Math.*` functions, `mascot.environment.*`, `mascot.manager`,
//! `mascot.anchor`, `mascot.lookRight`, `mascot.totalCount`, and local action variables
//! referenced in `img/Asuna/conf/actions.xml` and `behaviors.xml`.

use std::collections::{HashMap, HashSet};

use asuna_core::Point;

use crate::environment::EnvironmentState;
use crate::error::EngineError;

/// Dynamically typed value produced during expression evaluation.
#[derive(Debug, Clone, PartialEq)]
pub enum ExprValue {
    Number(f64),
    Bool(bool),
    Str(String),
    Point(Point),
    Null,
    ManagerRef,
    EnvironmentRef,
    WorkAreaRef,
    ActiveIeRef,
    CursorRef,
    FloorBorderRef,
    CeilingBorderRef,
    WorkLeftBorderRef,
    WorkRightBorderRef,
    WorkTopBorderRef,
    WorkBottomBorderRef,
    IeLeftBorderRef,
    IeRightBorderRef,
    IeTopBorderRef,
    IeBottomBorderRef,
    MascotRef,
    MathRef,
}

impl ExprValue {
    /// Converts a value to boolean using JS/Shimeji truthiness rules.
    pub fn as_bool(&self) -> bool {
        match self {
            Self::Bool(b) => *b,
            Self::Number(n) => *n != 0.0 && !n.is_nan(),
            Self::Str(s) => !s.is_empty() && !s.eq_ignore_ascii_case("false"),
            Self::Null => false,
            _ => true,
        }
    }

    /// Converts a value to `f64`, returning `0.0` for non-numeric values.
    pub fn as_f64(&self) -> f64 {
        match self {
            Self::Number(n) => *n,
            Self::Bool(true) => 1.0,
            Self::Bool(false) | Self::Null => 0.0,
            Self::Str(s) => s.trim().parse::<f64>().unwrap_or(0.0),
            _ => 0.0,
        }
    }

    /// Converts a value to rounded `i32`.
    pub fn as_i32(&self) -> i32 {
        self.as_f64().round() as i32
    }
}

/// Read-only view of the evaluating mascot exposed to expressions.
#[derive(Debug, Clone, Copy)]
pub struct MascotEvalView {
    pub anchor: Point,
    pub look_right: bool,
    pub total_count: usize,
    pub has_manager: bool,
}

/// Evaluation context passed to [`eval_expr`].
pub struct EvalContext<'a> {
    pub env: &'a EnvironmentState,
    pub mascot: MascotEvalView,
    pub locals: &'a HashMap<String, ExprValue>,
    pub active_affordances: &'a HashSet<String>,
    pub random_fn: &'a mut dyn FnMut() -> f64,
}

/// Strips surrounding `${...}` or `#{...}` delimiters if present.
pub fn strip_wrapper(raw: &str) -> &str {
    let s = raw.trim();
    if let Some(rest) = s.strip_prefix("#{").or_else(|| s.strip_prefix("${")) {
        if let Some(inner) = rest.strip_suffix('}') {
            return inner.trim();
        }
    }
    s
}

/// Evaluates an expression string (wrapped in `${...}`/`#{...}` or bare).
pub fn eval_expr(raw: &str, ctx: &mut EvalContext<'_>) -> Result<ExprValue, EngineError> {
    let inner = strip_wrapper(raw);
    if inner.is_empty() {
        return Ok(ExprValue::Null);
    }
    let tokens = tokenize(inner)?;
    let mut parser = Parser {
        tokens: &tokens,
        pos: 0,
    };
    let val = parser.parse_ternary(ctx)?;
    if parser.pos < parser.tokens.len() {
        return Err(EngineError::Expr(format!(
            "unexpected trailing token {:?} in '{}'",
            parser.tokens[parser.pos], inner
        )));
    }
    Ok(val)
}

/// Convenience helper returning a boolean expression result (defaults to `true` when `None`).
pub fn eval_condition(raw: Option<&str>, ctx: &mut EvalContext<'_>) -> Result<bool, EngineError> {
    match raw {
        None => Ok(true),
        Some(s) if s.trim().is_empty() => Ok(true),
        Some(s) => Ok(eval_expr(s, ctx)?.as_bool()),
    }
}

/// Convenience helper evaluating an optional numeric expression or literal attribute.
pub fn eval_number(raw: Option<&str>, ctx: &mut EvalContext<'_>, default: f64) -> f64 {
    match raw {
        None => default,
        Some(s) => {
            if let Ok(n) = s.trim().parse::<f64>() {
                return n;
            }
            eval_expr(s, ctx).map(|v| v.as_f64()).unwrap_or(default)
        }
    }
}

/// Convenience helper evaluating an optional boolean expression or literal attribute.
pub fn eval_bool(raw: Option<&str>, ctx: &mut EvalContext<'_>, default: bool) -> bool {
    match raw {
        None => default,
        Some(s) => {
            let trimmed = s.trim();
            if trimmed.eq_ignore_ascii_case("true") {
                return true;
            }
            if trimmed.eq_ignore_ascii_case("false") {
                return false;
            }
            eval_expr(trimmed, ctx)
                .map(|v| v.as_bool())
                .unwrap_or(default)
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Number(f64),
    Str(String),
    Ident(String),
    LParen,
    RParen,
    Comma,
    Dot,
    Question,
    Colon,
    OrOr,
    AndAnd,
    EqEq,
    NotEq,
    Lt,
    LtEq,
    Gt,
    GtEq,
    Plus,
    Minus,
    Star,
    Slash,
    Bang,
}

fn tokenize(input: &str) -> Result<Vec<Token>, EngineError> {
    let mut tokens = Vec::new();
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0;

    while i < chars.len() {
        let ch = chars[i];
        if ch.is_whitespace() {
            i += 1;
            continue;
        }
        if ch.is_ascii_digit()
            || (ch == '.' && i + 1 < chars.len() && chars[i + 1].is_ascii_digit())
        {
            let start = i;
            let mut seen_dot = false;
            while i < chars.len() {
                let c = chars[i];
                if c.is_ascii_digit() {
                    i += 1;
                } else if c == '.' && !seen_dot {
                    seen_dot = true;
                    i += 1;
                } else {
                    break;
                }
            }
            let raw: String = chars[start..i].iter().collect();
            let num = raw
                .parse::<f64>()
                .map_err(|_| EngineError::Expr(format!("invalid number '{raw}'")))?;
            tokens.push(Token::Number(num));
            continue;
        }
        if ch == '\'' || ch == '"' {
            let quote = ch;
            i += 1;
            let mut s = String::new();
            while i < chars.len() && chars[i] != quote {
                if chars[i] == '\\' && i + 1 < chars.len() {
                    i += 1;
                    s.push(chars[i]);
                } else {
                    s.push(chars[i]);
                }
                i += 1;
            }
            if i >= chars.len() {
                return Err(EngineError::Expr("unterminated string literal".into()));
            }
            i += 1;
            tokens.push(Token::Str(s));
            continue;
        }
        if ch.is_ascii_alphabetic() || ch == '_' {
            let start = i;
            while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            let ident: String = chars[start..i].iter().collect();
            tokens.push(Token::Ident(ident));
            continue;
        }

        let next = chars.get(i + 1).copied();
        match (ch, next) {
            ('|', Some('|')) => {
                tokens.push(Token::OrOr);
                i += 2;
            }
            ('&', Some('&')) => {
                tokens.push(Token::AndAnd);
                i += 2;
            }
            ('=', Some('=')) => {
                tokens.push(Token::EqEq);
                i += 2;
            }
            ('!', Some('=')) => {
                tokens.push(Token::NotEq);
                i += 2;
            }
            ('<', Some('=')) => {
                tokens.push(Token::LtEq);
                i += 2;
            }
            ('>', Some('=')) => {
                tokens.push(Token::GtEq);
                i += 2;
            }
            ('(', _) => {
                tokens.push(Token::LParen);
                i += 1;
            }
            (')', _) => {
                tokens.push(Token::RParen);
                i += 1;
            }
            (',', _) => {
                tokens.push(Token::Comma);
                i += 1;
            }
            ('.', _) => {
                tokens.push(Token::Dot);
                i += 1;
            }
            ('?', _) => {
                tokens.push(Token::Question);
                i += 1;
            }
            (':', _) => {
                tokens.push(Token::Colon);
                i += 1;
            }
            ('<', _) => {
                tokens.push(Token::Lt);
                i += 1;
            }
            ('>', _) => {
                tokens.push(Token::Gt);
                i += 1;
            }
            ('+', _) => {
                tokens.push(Token::Plus);
                i += 1;
            }
            ('-', _) => {
                tokens.push(Token::Minus);
                i += 1;
            }
            ('*', _) => {
                tokens.push(Token::Star);
                i += 1;
            }
            ('/', _) => {
                tokens.push(Token::Slash);
                i += 1;
            }
            ('!', _) => {
                tokens.push(Token::Bang);
                i += 1;
            }
            _ => {
                return Err(EngineError::Expr(format!("unexpected character '{ch}'")));
            }
        }
    }

    Ok(tokens)
}

struct Parser<'a> {
    tokens: &'a [Token],
    pos: usize,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.pos)
    }

    fn consume(&mut self) -> Option<Token> {
        let tok = self.tokens.get(self.pos).cloned();
        if tok.is_some() {
            self.pos += 1;
        }
        tok
    }

    fn match_tok(&mut self, expected: &Token) -> bool {
        if self.peek() == Some(expected) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn parse_ternary(&mut self, ctx: &mut EvalContext<'_>) -> Result<ExprValue, EngineError> {
        let cond = self.parse_or(ctx)?;
        if self.match_tok(&Token::Question) {
            let cond_bool = cond.as_bool();
            let then_val = if cond_bool {
                self.parse_ternary(ctx)?
            } else {
                self.skip_eval_ternary(ctx)?;
                ExprValue::Null
            };
            if !self.match_tok(&Token::Colon) {
                return Err(EngineError::Expr(
                    "expected ':' in ternary expression".into(),
                ));
            }
            let else_val = if !cond_bool {
                self.parse_ternary(ctx)?
            } else {
                self.skip_eval_ternary(ctx)?;
                ExprValue::Null
            };
            Ok(if cond_bool { then_val } else { else_val })
        } else {
            Ok(cond)
        }
    }

    fn skip_eval_ternary(&mut self, ctx: &mut EvalContext<'_>) -> Result<(), EngineError> {
        let _ = self.parse_or(ctx)?;
        if self.match_tok(&Token::Question) {
            self.skip_eval_ternary(ctx)?;
            if !self.match_tok(&Token::Colon) {
                return Err(EngineError::Expr(
                    "expected ':' in ternary expression".into(),
                ));
            }
            self.skip_eval_ternary(ctx)?;
        }
        Ok(())
    }

    fn parse_or(&mut self, ctx: &mut EvalContext<'_>) -> Result<ExprValue, EngineError> {
        let mut left = self.parse_and(ctx)?;
        while self.match_tok(&Token::OrOr) {
            if left.as_bool() {
                self.parse_and_discard(ctx)?;
                left = ExprValue::Bool(true);
            } else {
                let right = self.parse_and(ctx)?;
                left = ExprValue::Bool(right.as_bool());
            }
        }
        Ok(left)
    }

    fn parse_and_discard(&mut self, ctx: &mut EvalContext<'_>) -> Result<(), EngineError> {
        let _ = self.parse_and_inner(ctx, false)?;
        Ok(())
    }

    fn parse_and(&mut self, ctx: &mut EvalContext<'_>) -> Result<ExprValue, EngineError> {
        self.parse_and_inner(ctx, true)
    }

    fn parse_and_inner(
        &mut self,
        ctx: &mut EvalContext<'_>,
        mut eval_active: bool,
    ) -> Result<ExprValue, EngineError> {
        let mut left = if eval_active {
            self.parse_equality(ctx)?
        } else {
            let _ = self.parse_equality(ctx)?;
            ExprValue::Bool(false)
        };
        while self.match_tok(&Token::AndAnd) {
            if !eval_active || !left.as_bool() {
                eval_active = false;
                let _ = self.parse_equality(ctx)?;
                left = ExprValue::Bool(false);
            } else {
                let right = self.parse_equality(ctx)?;
                left = ExprValue::Bool(right.as_bool());
            }
        }
        Ok(left)
    }

    fn parse_equality(&mut self, ctx: &mut EvalContext<'_>) -> Result<ExprValue, EngineError> {
        let mut left = self.parse_comparison(ctx)?;
        loop {
            if self.match_tok(&Token::EqEq) {
                let right = self.parse_comparison(ctx)?;
                left = ExprValue::Bool(values_equal(&left, &right));
            } else if self.match_tok(&Token::NotEq) {
                let right = self.parse_comparison(ctx)?;
                left = ExprValue::Bool(!values_equal(&left, &right));
            } else {
                break;
            }
        }
        Ok(left)
    }

    fn parse_comparison(&mut self, ctx: &mut EvalContext<'_>) -> Result<ExprValue, EngineError> {
        let mut left = self.parse_additive(ctx)?;
        loop {
            if self.match_tok(&Token::Lt) {
                let right = self.parse_additive(ctx)?;
                left = ExprValue::Bool(left.as_f64() < right.as_f64());
            } else if self.match_tok(&Token::LtEq) {
                let right = self.parse_additive(ctx)?;
                left = ExprValue::Bool(left.as_f64() <= right.as_f64());
            } else if self.match_tok(&Token::Gt) {
                let right = self.parse_additive(ctx)?;
                left = ExprValue::Bool(left.as_f64() > right.as_f64());
            } else if self.match_tok(&Token::GtEq) {
                let right = self.parse_additive(ctx)?;
                left = ExprValue::Bool(left.as_f64() >= right.as_f64());
            } else {
                break;
            }
        }
        Ok(left)
    }

    fn parse_additive(&mut self, ctx: &mut EvalContext<'_>) -> Result<ExprValue, EngineError> {
        let mut left = self.parse_multiplicative(ctx)?;
        loop {
            if self.match_tok(&Token::Plus) {
                let right = self.parse_multiplicative(ctx)?;
                left = ExprValue::Number(left.as_f64() + right.as_f64());
            } else if self.match_tok(&Token::Minus) {
                let right = self.parse_multiplicative(ctx)?;
                left = ExprValue::Number(left.as_f64() - right.as_f64());
            } else {
                break;
            }
        }
        Ok(left)
    }

    fn parse_multiplicative(
        &mut self,
        ctx: &mut EvalContext<'_>,
    ) -> Result<ExprValue, EngineError> {
        let mut left = self.parse_unary(ctx)?;
        loop {
            if self.match_tok(&Token::Star) {
                let right = self.parse_unary(ctx)?;
                left = ExprValue::Number(left.as_f64() * right.as_f64());
            } else if self.match_tok(&Token::Slash) {
                let right = self.parse_unary(ctx)?;
                let denom = right.as_f64();
                left = ExprValue::Number(if denom == 0.0 {
                    0.0
                } else {
                    left.as_f64() / denom
                });
            } else {
                break;
            }
        }
        Ok(left)
    }

    fn parse_unary(&mut self, ctx: &mut EvalContext<'_>) -> Result<ExprValue, EngineError> {
        if self.match_tok(&Token::Bang) {
            let val = self.parse_unary(ctx)?;
            return Ok(ExprValue::Bool(!val.as_bool()));
        }
        if self.match_tok(&Token::Minus) {
            let val = self.parse_unary(ctx)?;
            return Ok(ExprValue::Number(-val.as_f64()));
        }
        if self.match_tok(&Token::Plus) {
            let val = self.parse_unary(ctx)?;
            return Ok(ExprValue::Number(val.as_f64()));
        }
        self.parse_postfix(ctx)
    }

    fn parse_postfix(&mut self, ctx: &mut EvalContext<'_>) -> Result<ExprValue, EngineError> {
        let mut val = self.parse_primary(ctx)?;
        while self.match_tok(&Token::Dot) {
            let Some(Token::Ident(member)) = self.consume() else {
                return Err(EngineError::Expr("expected member name after '.'".into()));
            };
            if self.match_tok(&Token::LParen) {
                let mut args = Vec::new();
                if !self.match_tok(&Token::RParen) {
                    loop {
                        args.push(self.parse_ternary(ctx)?);
                        if self.match_tok(&Token::RParen) {
                            break;
                        }
                        if !self.match_tok(&Token::Comma) {
                            return Err(EngineError::Expr("expected ',' or ')' in call".into()));
                        }
                    }
                }
                val = eval_method_call(&val, &member, &args, ctx)?;
            } else {
                val = eval_member(&val, &member, ctx)?;
            }
        }
        Ok(val)
    }

    fn parse_primary(&mut self, ctx: &mut EvalContext<'_>) -> Result<ExprValue, EngineError> {
        match self.consume() {
            Some(Token::Number(n)) => Ok(ExprValue::Number(n)),
            Some(Token::Str(s)) => Ok(ExprValue::Str(s)),
            Some(Token::LParen) => {
                let inner = self.parse_ternary(ctx)?;
                if !self.match_tok(&Token::RParen) {
                    return Err(EngineError::Expr("expected closing ')'".into()));
                }
                Ok(inner)
            }
            Some(Token::Ident(name)) => Ok(resolve_ident(&name, ctx)),
            other => Err(EngineError::Expr(format!(
                "unexpected token {other:?} in expression"
            ))),
        }
    }
}

fn values_equal(a: &ExprValue, b: &ExprValue) -> bool {
    match (a, b) {
        (ExprValue::Null, ExprValue::Null) => true,
        (ExprValue::Null, _) | (_, ExprValue::Null) => false,
        (ExprValue::Number(x), ExprValue::Number(y)) => (x - y).abs() < 1e-9,
        (ExprValue::Bool(x), ExprValue::Bool(y)) => x == y,
        (ExprValue::Str(x), ExprValue::Str(y)) => x == y,
        (ExprValue::Point(x), ExprValue::Point(y)) => x == y,
        _ => false,
    }
}

fn resolve_ident(name: &str, ctx: &EvalContext<'_>) -> ExprValue {
    match name {
        "true" => ExprValue::Bool(true),
        "false" => ExprValue::Bool(false),
        "null" => ExprValue::Null,
        "mascot" => ExprValue::MascotRef,
        "Math" => ExprValue::MathRef,
        other => ctx.locals.get(other).cloned().unwrap_or(ExprValue::Null),
    }
}

fn eval_member(
    target: &ExprValue,
    member: &str,
    ctx: &EvalContext<'_>,
) -> Result<ExprValue, EngineError> {
    match (target, member) {
        (ExprValue::MascotRef, "anchor") => Ok(ExprValue::Point(ctx.mascot.anchor)),
        (ExprValue::MascotRef, "lookRight") => Ok(ExprValue::Bool(ctx.mascot.look_right)),
        (ExprValue::MascotRef, "totalCount") => {
            Ok(ExprValue::Number(ctx.mascot.total_count as f64))
        }
        (ExprValue::MascotRef, "environment") => Ok(ExprValue::EnvironmentRef),
        (ExprValue::MascotRef, "manager") => Ok(if ctx.mascot.has_manager {
            ExprValue::ManagerRef
        } else {
            ExprValue::Null
        }),
        (ExprValue::Point(p), "x") => Ok(ExprValue::Number(p.x as f64)),
        (ExprValue::Point(p), "y") => Ok(ExprValue::Number(p.y as f64)),
        (ExprValue::EnvironmentRef, "floor") => Ok(ExprValue::FloorBorderRef),
        (ExprValue::EnvironmentRef, "ceiling") => Ok(ExprValue::CeilingBorderRef),
        (ExprValue::EnvironmentRef, "workArea") => Ok(ExprValue::WorkAreaRef),
        (ExprValue::EnvironmentRef, "activeIE") => Ok(ExprValue::ActiveIeRef),
        (ExprValue::EnvironmentRef, "cursor") => Ok(ExprValue::CursorRef),
        (ExprValue::WorkAreaRef, "left") => Ok(ExprValue::Number(ctx.env.work_area.x as f64)),
        (ExprValue::WorkAreaRef, "right") => {
            Ok(ExprValue::Number(ctx.env.work_area.right() as f64))
        }
        (ExprValue::WorkAreaRef, "top") => Ok(ExprValue::Number(ctx.env.work_area.y as f64)),
        (ExprValue::WorkAreaRef, "bottom") => {
            Ok(ExprValue::Number(ctx.env.work_area.bottom() as f64))
        }
        (ExprValue::WorkAreaRef, "width") => Ok(ExprValue::Number(ctx.env.work_area.width as f64)),
        (ExprValue::WorkAreaRef, "height") => {
            Ok(ExprValue::Number(ctx.env.work_area.height as f64))
        }
        (ExprValue::WorkAreaRef, "leftBorder") => Ok(ExprValue::WorkLeftBorderRef),
        (ExprValue::WorkAreaRef, "rightBorder") => Ok(ExprValue::WorkRightBorderRef),
        (ExprValue::WorkAreaRef, "topBorder") => Ok(ExprValue::WorkTopBorderRef),
        (ExprValue::WorkAreaRef, "bottomBorder") => Ok(ExprValue::WorkBottomBorderRef),
        (ExprValue::ActiveIeRef, "visible") => Ok(ExprValue::Bool(ctx.env.active_ie.visible)),
        (ExprValue::ActiveIeRef, "left") => Ok(ExprValue::Number(ctx.env.active_ie.rect.x as f64)),
        (ExprValue::ActiveIeRef, "right") => {
            Ok(ExprValue::Number(ctx.env.active_ie.rect.right() as f64))
        }
        (ExprValue::ActiveIeRef, "top") => Ok(ExprValue::Number(ctx.env.active_ie.rect.y as f64)),
        (ExprValue::ActiveIeRef, "bottom") => {
            Ok(ExprValue::Number(ctx.env.active_ie.rect.bottom() as f64))
        }
        (ExprValue::ActiveIeRef, "width") => {
            Ok(ExprValue::Number(ctx.env.active_ie.rect.width as f64))
        }
        (ExprValue::ActiveIeRef, "height") => {
            Ok(ExprValue::Number(ctx.env.active_ie.rect.height as f64))
        }
        (ExprValue::ActiveIeRef, "dleft") => Ok(ExprValue::Number(ctx.env.active_ie.dleft as f64)),
        (ExprValue::ActiveIeRef, "dtop") => Ok(ExprValue::Number(ctx.env.active_ie.dtop as f64)),
        (ExprValue::ActiveIeRef, "leftBorder") => Ok(ExprValue::IeLeftBorderRef),
        (ExprValue::ActiveIeRef, "rightBorder") => Ok(ExprValue::IeRightBorderRef),
        (ExprValue::ActiveIeRef, "topBorder") => Ok(ExprValue::IeTopBorderRef),
        (ExprValue::ActiveIeRef, "bottomBorder") => Ok(ExprValue::IeBottomBorderRef),
        (ExprValue::CursorRef, "x") => Ok(ExprValue::Number(ctx.env.cursor.pos.x as f64)),
        (ExprValue::CursorRef, "y") => Ok(ExprValue::Number(ctx.env.cursor.pos.y as f64)),
        (ExprValue::CursorRef, "dx") => Ok(ExprValue::Number(ctx.env.cursor.dx as f64)),
        (ExprValue::CursorRef, "dy") => Ok(ExprValue::Number(ctx.env.cursor.dy as f64)),
        (ExprValue::Null, _) => Ok(ExprValue::Null),
        _ => Err(EngineError::Expr(format!(
            "unknown member '{member}' on {target:?}"
        ))),
    }
}

fn eval_method_call(
    target: &ExprValue,
    method: &str,
    args: &[ExprValue],
    ctx: &mut EvalContext<'_>,
) -> Result<ExprValue, EngineError> {
    match (target, method) {
        (ExprValue::MathRef, "random") => Ok(ExprValue::Number((ctx.random_fn)())),
        (ExprValue::MathRef, "abs") => {
            let x = args.first().map(ExprValue::as_f64).unwrap_or(0.0);
            Ok(ExprValue::Number(x.abs()))
        }
        (ExprValue::MathRef, "min") => {
            let a = args.first().map(ExprValue::as_f64).unwrap_or(0.0);
            let b = args.get(1).map(ExprValue::as_f64).unwrap_or(0.0);
            Ok(ExprValue::Number(a.min(b)))
        }
        (ExprValue::MathRef, "max") => {
            let a = args.first().map(ExprValue::as_f64).unwrap_or(0.0);
            let b = args.get(1).map(ExprValue::as_f64).unwrap_or(0.0);
            Ok(ExprValue::Number(a.max(b)))
        }
        (ExprValue::ManagerRef, "getMascotWithAffordance") => {
            let name = match args.first() {
                Some(ExprValue::Str(s)) => s.as_str(),
                _ => "",
            };
            if ctx.active_affordances.contains(name) {
                Ok(ExprValue::Bool(true))
            } else {
                Ok(ExprValue::Null)
            }
        }
        (border, "isOn") => {
            let pt = match args.first() {
                Some(ExprValue::Point(p)) => *p,
                _ => ctx.mascot.anchor,
            };
            let on = match border {
                ExprValue::FloorBorderRef | ExprValue::WorkBottomBorderRef => {
                    ctx.env.is_on_floor(pt)
                }
                ExprValue::CeilingBorderRef | ExprValue::WorkTopBorderRef => {
                    ctx.env.is_on_ceiling(pt)
                }
                ExprValue::WorkLeftBorderRef => ctx.env.is_on_work_left(pt),
                ExprValue::WorkRightBorderRef => ctx.env.is_on_work_right(pt),
                ExprValue::IeTopBorderRef => ctx.env.is_on_ie_top(pt),
                ExprValue::IeBottomBorderRef => ctx.env.is_on_ie_bottom(pt),
                ExprValue::IeLeftBorderRef => ctx.env.is_on_ie_left(pt),
                ExprValue::IeRightBorderRef => ctx.env.is_on_ie_right(pt),
                _ => {
                    return Err(EngineError::Expr(format!(
                        "isOn() unsupported on {border:?}"
                    )));
                }
            };
            Ok(ExprValue::Bool(on))
        }
        (ExprValue::Null, _) => Ok(ExprValue::Null),
        _ => Err(EngineError::Expr(format!(
            "unknown method '{method}' on {target:?}"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::xml::MascotConfig;
    use asuna_core::Rect;

    #[test]
    fn evaluates_arithmetic_ternary_math_and_environment() {
        let mut env = EnvironmentState::with_work_area(Rect::new(0, 0, 1920, 1040));
        env.update_cursor(Point::new(800, 500));
        let mut locals = HashMap::new();
        locals.insert("FootX".into(), ExprValue::Number(500.0));
        locals.insert("TargetY".into(), ExprValue::Number(200.0));
        let affordances = HashSet::new();
        let mut rng = || 0.5;
        let mut ctx = EvalContext {
            env: &env,
            mascot: MascotEvalView {
                anchor: Point::new(500, 1040),
                look_right: true,
                total_count: 1,
                has_manager: true,
            },
            locals: &locals,
            active_affordances: &affordances,
            random_fn: &mut rng,
        };

        assert_eq!(
            eval_expr("${-20-Math.random()*5}", &mut ctx)
                .unwrap()
                .as_f64(),
            -22.5
        );
        assert_eq!(
            eval_expr("#{mascot.lookRight ? -11 : 11}", &mut ctx)
                .unwrap()
                .as_i32(),
            -11
        );
        assert!(
            eval_expr("#{mascot.environment.floor.isOn(mascot.anchor)}", &mut ctx)
                .unwrap()
                .as_bool()
        );
        assert!(eval_expr(
            "#{mascot.manager.getMascotWithAffordance('PlayGameActive') == null}",
            &mut ctx
        )
        .unwrap()
        .as_bool());
        assert_eq!(
            eval_expr("#{Math.min(10, Math.max(3, Math.abs(-7)))}", &mut ctx)
                .unwrap()
                .as_i32(),
            7
        );
    }

    #[test]
    fn evaluates_real_play_game_condition_from_behaviors_xml() {
        let conf_dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("img")
            .join("Asuna")
            .join("conf");
        let cfg = MascotConfig::load_from_dir(&conf_dir).unwrap();
        let cond = cfg.get_behavior("PlayGame").unwrap().condition.as_deref();

        let env = EnvironmentState::with_work_area(Rect::new(0, 0, 1920, 1040));
        let locals = HashMap::new();
        let mut affordances = HashSet::new();
        let mut rng = || 0.25;

        let ok = eval_condition(
            cond,
            &mut EvalContext {
                env: &env,
                mascot: MascotEvalView {
                    anchor: Point::new(500, 1040),
                    look_right: true,
                    total_count: 1,
                    has_manager: true,
                },
                locals: &locals,
                active_affordances: &affordances,
                random_fn: &mut rng,
            },
        )
        .unwrap();
        assert!(ok, "PlayGame should be eligible on floor with ample space");

        affordances.insert("PlayGameActive".into());
        let blocked = eval_condition(
            cond,
            &mut EvalContext {
                env: &env,
                mascot: MascotEvalView {
                    anchor: Point::new(500, 1040),
                    look_right: true,
                    total_count: 1,
                    has_manager: true,
                },
                locals: &locals,
                active_affordances: &affordances,
                random_fn: &mut rng,
            },
        )
        .unwrap();
        assert!(!blocked, "PlayGame must be blocked while PlayGameActive");
    }
}
