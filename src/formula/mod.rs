//! Spreadsheet formulas: parser, evaluator, recalculation and function library.

pub mod criteria;
pub mod eval;
pub mod fn_date;
pub mod fn_fin;
pub mod fn_lambda;
pub mod fn_lookup;
pub mod fn_math;
pub mod fn_text;
pub mod functions;
pub mod parse;

pub use eval::{eval_formula, recalc, set_stack_budget, v_to_string, CalcOptions, CalcReport, MAX_EVAL_NESTING, MAX_LAMBDA_DEPTH, V};
pub use functions::names;
pub use parse::{
    check_reference_args, parse, parse_entered, to_string, translate, BinOp, Expr, RefExpr, RefKind, XlError, MAX_FUNCTION_NESTING, MAX_PAREN_NESTING,
    MAX_SIGNS,
};
