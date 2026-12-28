use crate::debugger::Debugger;
use anyhow::{bail, Result};
use lrlex::lrlex_mod;
use lrpar::{lrpar_mod, Lexeme, Lexer, NonStreamingLexer};
use rust_i18n::t;
use std::fmt;

lrlex_mod!("expr.l");
lrpar_mod!("expr.y");

// `print`/`set` で使う簡易式評価器。
// レジスタ参照 (`$rax` など)、DWARF 情報から解決するローカル変数/仮引数名
// (`x` など)、10進/16進(`0x`)整数リテラル、浮動小数点リテラル(`3.4` 等)、
// 比較・短絡論理演算、四則演算・剰余、ビット演算 (`& | ^ ~ << >>`)、単項 `-`、メモリ参照
// (`*<addr式>`, 8バイトを読む) 、`()` による優先順位指定に対応する。
// `*` は「前に値が続くか」で二項(乗算)/単項(デリファレンス)を判別する。
// ビット演算・デリファレンスは整数のみに対応し、浮動小数点数を渡すとエラーになる。
//
// 字句解析・構文解析は `lrlex`/`lrpar` (grmtools) で生成したパーサー
// (`expr.l`/`expr.y`) が行い、構文木 (`RawExpr`) を組み立てる。実際の評価
// (`Debugger` を使ったレジスタ/メモリ/変数の読み書き) はパーサーの
// アクションでは行わず、`eval_ast` がその構文木を辿って行う
// (`Debugger` への参照をパーサーのアクションへ渡す標準的な方法が
// 不確実なため、パースと評価を分離した設計にしている)。

/// 式の評価結果。整数または浮動小数点数。`UInt` は、符号なし64ビット型の
/// 変数と、`i64` に収まらない整数リテラルに使う(それより小さい符号なし型は
/// `i64` で正しく表せるため `Int` のまま扱う)。
#[derive(Debug, Clone, Copy)]
pub enum Value {
    Int(i64),
    UInt(u64),
    Float(f64),
}

impl Value {
    /// 整数としての値。`UInt` は同じビット列の `i64` になるため、アドレスや
    /// メモリへ書き込む値としてそのまま使える。
    pub fn as_i64(self) -> i64 {
        match self {
            Value::Int(i) => i,
            Value::UInt(u) => u as i64,
            Value::Float(f) => f as i64,
        }
    }

    pub fn as_f64(self) -> f64 {
        match self {
            Value::Int(i) => i as f64,
            Value::UInt(u) => u as f64,
            Value::Float(f) => f,
        }
    }

    pub fn is_truthy(self) -> bool {
        match self {
            Self::Int(i) => i != 0,
            Self::UInt(u) => u != 0,
            Self::Float(f) => f != 0.0,
        }
    }

    fn is_float(self) -> bool {
        matches!(self, Value::Float(_))
    }

    fn is_unsigned(self) -> bool {
        matches!(self, Value::UInt(_))
    }

    /// ビット列 `bits` を、`unsigned` に応じた整数にする。
    fn from_bits(bits: i64, unsigned: bool) -> Self {
        if unsigned {
            Value::UInt(bits as u64)
        } else {
            Value::Int(bits)
        }
    }
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Value::Int(i) => i.fmt(f),
            Value::UInt(u) => u.fmt(f),
            Value::Float(v) => v.fmt(f),
        }
    }
}

/// 10進または16進 (`0x`) の整数リテラルを読む。64ビットに収まらなければ
/// `None`。
fn parse_integer(text: &str) -> Option<Value> {
    let hex = text.strip_prefix("0x").or_else(|| text.strip_prefix("0X"));
    let value = match hex {
        Some(hex) => u64::from_str_radix(hex, 16),
        None => text.parse(),
    }
    .ok()?;
    Some(i64::try_from(value).map_or(Value::UInt(value), Value::Int))
}

fn require_int(v: Value, op: &str) -> Result<i64> {
    if v.is_float() {
        bail!("{}", t!("expr.float_op_unsupported", op = op));
    }
    Ok(v.as_i64())
}

/// 二項演算を行う。どちらかが浮動小数点数なら両方を f64 に昇格して計算する。
/// 整数の結果は、C と同じくどちらかが符号なし64ビットなら符号なしにする
/// (加減乗算のビット列は符号の有無によらず同じ)。
fn numeric_binop(
    l: Value,
    r: Value,
    int_op: impl Fn(i64, i64) -> i64,
    float_op: impl Fn(f64, f64) -> f64,
) -> Value {
    if l.is_float() || r.is_float() {
        Value::Float(float_op(l.as_f64(), r.as_f64()))
    } else {
        Value::from_bits(
            int_op(l.as_i64(), r.as_i64()),
            l.is_unsigned() || r.is_unsigned(),
        )
    }
}

/// `->field`/`.field`(構造体メンバ)または `[i]`(配列/ポインタの添字)の
/// 1ステップ。`a->b[2].c` のように混在・連鎖できる。
#[derive(Debug, Clone)]
pub enum ChainStep {
    Field(String),
    Index(i64),
}

// ---- 構文木 (grmtools が生成するパーサーのアクションが組み立てる) ----

#[derive(Debug, Clone, Copy)]
pub enum UnOp {
    Neg,
    Plus,
    Not,
    LogicalNot,
}

#[derive(Debug, Clone, Copy)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    And,
    Or,
    Xor,
    Shl,
    Shr,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    LogicalAnd,
    LogicalOr,
}

/// `[i]` の添字は(`arr[i+1]` のように)完全な式になりうるため、評価前の
/// 構文木のまま保持する(`ChainStep::Index` は評価後の `i64` を持つ点が
/// 異なる)。
#[derive(Debug, Clone)]
pub enum RawChainStep {
    Field(String),
    Index(Box<RawExpr>),
}

#[derive(Debug, Clone)]
pub enum RawExpr {
    Num(Value),
    Float(f64),
    Reg(String),
    Ident(String),
    Unary(UnOp, Box<RawExpr>),
    Binary(BinOp, Box<RawExpr>, Box<RawExpr>),
    Deref(Box<RawExpr>),
    AddrOf(String),
    /// 変数名に `->`/`.`/`[]` の連鎖が1つ以上続く形(連鎖が無い裸の変数名は
    /// `Ident` になる)。
    Chain(String, Vec<RawChainStep>),
}

/// `input` を字句解析・構文解析し、構文木を返す。
fn parse_to_ast(input: &str) -> Result<RawExpr> {
    let lexerdef = expr_l::lexerdef();
    let lexer = lexerdef.lexer(input);
    // 構文解析のアクションはエラーを返せないため、範囲外の整数は先に拒否する。
    for lexeme in lexer.iter().flatten() {
        let text = lexer.span_str(lexeme.span());
        if lexeme.tok_id() == expr_l::N_NUM && parse_integer(text).is_none() {
            bail!("{}", t!("expr.integer_out_of_range", text = text));
        }
    }
    let (res, errs) = expr_y::parse(&lexer);
    if !errs.is_empty() {
        let msgs: Vec<String> = errs
            .iter()
            .map(|e| e.pp(&lexer, &expr_y::token_epp))
            .collect();
        bail!(
            "{}",
            t!("expr.parse_failed_grmtools", msg = msgs.join(" / "))
        );
    }
    res.ok_or_else(|| anyhow::anyhow!("{}", t!("expr.empty")))
}

/// 構文木を辿って実際に評価する(レジスタ/メモリ/変数へのアクセスは
/// ここで初めて発生する)。
fn eval_ast(ast: &RawExpr, dbg: &Debugger) -> Result<Value> {
    match ast {
        RawExpr::Num(n) => Ok(*n),
        RawExpr::Float(f) => Ok(Value::Float(*f)),
        RawExpr::Reg(name) => Ok(Value::Int(dbg.get_reg(name)? as i64)),
        RawExpr::Ident(name) => dbg.read_variable(name),
        // 2^63 は i64 に収まらないが、符号を付けた -2^63 は収まる。
        RawExpr::Unary(UnOp::Neg, inner) if matches!(**inner, RawExpr::Num(Value::UInt(n)) if n == 1 << 63) => {
            Ok(Value::Int(i64::MIN))
        }
        RawExpr::Unary(op, inner) => {
            let v = eval_ast(inner, dbg)?;
            match op {
                UnOp::Neg => Ok(match v {
                    Value::Int(i) => Value::Int(i.wrapping_neg()),
                    Value::UInt(u) => Value::UInt(u.wrapping_neg()),
                    Value::Float(f) => Value::Float(-f),
                }),
                UnOp::Plus => Ok(v),
                UnOp::LogicalNot => Ok(Value::Int((!v.is_truthy()) as i64)),
                UnOp::Not => Ok(Value::from_bits(!require_int(v, "~")?, v.is_unsigned())),
            }
        }
        RawExpr::Deref(inner) => {
            let addr_val = eval_ast(inner, dbg)?;
            let addr = require_int(addr_val, &t!("expr.deref_op"))? as u64;
            let bytes = dbg.read_mem(addr, 8)?;
            Ok(Value::Int(i64::from_ne_bytes(bytes.try_into().unwrap())))
        }
        RawExpr::AddrOf(name) => Ok(Value::Int(dbg.variable_address(name)? as i64)),
        RawExpr::Binary(op, l, r) => {
            let left = eval_ast(l, dbg)?;
            if matches!(op, BinOp::LogicalAnd) && !left.is_truthy() {
                return Ok(Value::Int(0));
            }
            if matches!(op, BinOp::LogicalOr) && left.is_truthy() {
                return Ok(Value::Int(1));
            }
            let right = eval_ast(r, dbg)?;
            eval_binop(*op, left, right)
        }
        RawExpr::Chain(base, steps) => {
            let resolved = resolve_chain_steps(steps, dbg)?;
            dbg.read_member_chain(base, &resolved)
        }
    }
}

fn eval_binop(op: BinOp, l: Value, r: Value) -> Result<Value> {
    // C の通常の算術変換と同じく、片方でも符号なし64ビットなら符号なしで計算する。
    let unsigned = l.is_unsigned() || r.is_unsigned();
    match op {
        BinOp::LogicalAnd | BinOp::LogicalOr => Ok(Value::Int(r.is_truthy() as i64)),
        BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
            macro_rules! compare {
                ($a:expr, $b:expr) => {
                    match op {
                        BinOp::Eq => $a == $b,
                        BinOp::Ne => $a != $b,
                        BinOp::Lt => $a < $b,
                        BinOp::Le => $a <= $b,
                        BinOp::Gt => $a > $b,
                        BinOp::Ge => $a >= $b,
                        _ => unreachable!(),
                    }
                };
            }
            let result = if l.is_float() || r.is_float() {
                compare!(l.as_f64(), r.as_f64())
            } else if unsigned {
                compare!(l.as_i64() as u64, r.as_i64() as u64)
            } else {
                compare!(l.as_i64(), r.as_i64())
            };
            Ok(Value::Int(result as i64))
        }
        BinOp::Add => Ok(numeric_binop(l, r, |a, b| a.wrapping_add(b), |a, b| a + b)),
        BinOp::Sub => Ok(numeric_binop(l, r, |a, b| a.wrapping_sub(b), |a, b| a - b)),
        BinOp::Mul => Ok(numeric_binop(l, r, |a, b| a.wrapping_mul(b), |a, b| a * b)),
        BinOp::Div => {
            if l.is_float() || r.is_float() {
                Ok(Value::Float(l.as_f64() / r.as_f64()))
            } else {
                let rv = r.as_i64();
                if rv == 0 {
                    bail!("{}", t!("expr.div_by_zero"));
                }
                if unsigned {
                    return Ok(Value::UInt((l.as_i64() as u64).wrapping_div(rv as u64)));
                }
                Ok(Value::Int(l.as_i64().wrapping_div(rv)))
            }
        }
        BinOp::Rem => {
            if l.is_float() || r.is_float() {
                Ok(Value::Float(l.as_f64() % r.as_f64()))
            } else {
                let rv = r.as_i64();
                if rv == 0 {
                    bail!("{}", t!("expr.rem_by_zero"));
                }
                if unsigned {
                    return Ok(Value::UInt((l.as_i64() as u64).wrapping_rem(rv as u64)));
                }
                Ok(Value::Int(l.as_i64().wrapping_rem(rv)))
            }
        }
        BinOp::And => Ok(Value::from_bits(
            require_int(l, "&")? & require_int(r, "&")?,
            unsigned,
        )),
        BinOp::Or => Ok(Value::from_bits(
            require_int(l, "|")? | require_int(r, "|")?,
            unsigned,
        )),
        BinOp::Xor => Ok(Value::from_bits(
            require_int(l, "^")? ^ require_int(r, "^")?,
            unsigned,
        )),
        BinOp::Shl => {
            let rv = require_int(r, "<<")?;
            // シフトの結果の型は、左辺だけで決まる。
            let bits = require_int(l, "<<")?.wrapping_shl(rv as u32);
            Ok(Value::from_bits(bits, l.is_unsigned()))
        }
        BinOp::Shr => {
            let rv = require_int(r, ">>")?;
            let bits = require_int(l, ">>")?;
            Ok(if l.is_unsigned() {
                Value::UInt((bits as u64).wrapping_shr(rv as u32))
            } else {
                Value::Int(bits.wrapping_shr(rv as u32))
            })
        }
    }
}

/// `RawChainStep` 列を、添字式を評価しつつ `ChainStep` 列(`Debugger` の
/// `read_member_chain`/`write_member_chain` が受け取る形)へ変換する。
fn resolve_chain_steps(steps: &[RawChainStep], dbg: &Debugger) -> Result<Vec<ChainStep>> {
    steps
        .iter()
        .map(|s| match s {
            RawChainStep::Field(name) => Ok(ChainStep::Field(name.clone())),
            RawChainStep::Index(expr) => Ok(ChainStep::Index(match eval_ast(expr, dbg)? {
                // 負の添字とみなして手前の要素を読み書きしないようにする。
                Value::UInt(u) => i64::try_from(u)
                    .map_err(|_| anyhow::anyhow!("{}", t!("dbg.location_bounds")))?,
                value => value.as_i64(),
            })),
        })
        .collect()
}

/// Validate syntax without accessing the inferior (also valid before `run`).
pub fn validate(input: &str) -> Result<()> {
    parse_to_ast(input).map(|_| ())
}

/// `input` を式として評価する。
pub fn eval(input: &str, dbg: &Debugger) -> Result<Value> {
    let ast = parse_to_ast(input)?;
    eval_ast(&ast, dbg)
}

/// 式の DWARF 型が分かっている場合の付加情報。`print` の表示形式(ポインタ
/// なら16進、それ以外は10進)や、`set print pretty on` での型名表示に使う。
pub struct TypeHint {
    pub is_pointer: bool,
    /// 人間向けの型名 (`int`, `int *`, `struct Point` 等)。
    pub type_name: String,
}

/// `print` 専用の評価結果。式全体が単一の変数名(または `->`/`[]` の連鎖)で、
/// その型が構造体/配列の場合は `Text` として整形済みの表示文字列
/// (`set print pretty`/`set print elements` を反映済み) を返す。それ以外は
/// 従来通り `Value` を返す。`Value` に添える `Option<TypeHint>` は、式全体が
/// 単一の変数名、または `&<変数名>` の場合に限り DWARF の型情報から分かる。
/// レジスタ・リテラル・演算を含む式など、静的な型情報を持たない場合は `None`。
pub enum PrintResult {
    Value(Value, Option<TypeHint>),
    Text(String),
}

/// `eval` と同様に式を評価するが、`print` の表示形式を決めるための型情報
/// (ポインタかどうか・型名、構造体/配列なら整形済み文字列)も併せて求める。
pub fn eval_typed(input: &str, dbg: &Debugger) -> Result<PrintResult> {
    let trimmed = input.trim();
    if is_bare_ident(trimmed) {
        return dbg.read_for_print(trimmed);
    }
    if let Some(inner) = trimmed.strip_prefix('&') {
        let inner = inner.trim();
        if is_bare_ident(inner) {
            return dbg.read_address_for_print(inner);
        }
    }
    if let Some(inner) = trimmed.strip_prefix('*') {
        let inner = inner.trim();
        if is_bare_ident(inner) {
            return dbg.read_deref_for_print(inner);
        }
    }
    let ast = parse_to_ast(input)?;
    if let RawExpr::Chain(base, steps) = &ast {
        let resolved = resolve_chain_steps(steps, dbg)?;
        return dbg.read_chain_for_print(base, &resolved);
    }
    Ok(PrintResult::Value(eval_ast(&ast, dbg)?, None))
}

/// 入力全体が「変数名に `->field`/`.field`/`[式]` の連鎖だけが続く」形に
/// なっているかを判定し、そうであれば `(変数名, ステップ列)` を返す。
/// それ以外の演算子が混じっている場合や、そもそも変数名から始まっていない
/// 場合、あるいは連鎖が1つも無い裸の変数名の場合は `None`。`print`/`set` が
/// 構造体/配列を整形表示するかどうかの判定に使う(単純な `eval` では連鎖の
/// 最終結果がスカラーに変換されてしまうため)。
pub fn parse_pure_chain(input: &str, dbg: &Debugger) -> Result<Option<(String, Vec<ChainStep>)>> {
    let ast = parse_to_ast(input)?;
    match ast {
        RawExpr::Chain(base, steps) => Ok(Some((base, resolve_chain_steps(&steps, dbg)?))),
        _ => Ok(None),
    }
}

fn is_bare_ident(s: &str) -> bool {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) if c.is_alphabetic() || c == '_' => {}
        _ => return false,
    }
    chars.all(|c| c.is_alphanumeric() || c == '_')
}
