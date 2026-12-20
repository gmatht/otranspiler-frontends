// t101_alias_pattern — `field: name @ (Unit | Unit | … | Unit)` inside a
// struct-variant payload pattern: the @-ALIAS over an or-pattern of UNIT
// variants, the exact shape of shir.rs `expr_to_estree`'s
//
//     IrExpr::BinOp {
//         op: op @ (BinOpKind::Eq | … | BinOpKind::Ge),
//         lhs, rhs,
//     } => { … let js_op = match op { BinOpKind::Eq => "==", … } … }
//
// which was the FIRST blocker on 59 of 235 corpus files — every one of
// them funnelling through that single arm, and it only appeared once
// `as_ref` stopped being the first blocker for those same files.
//
// Why the lowering is exact, not a guess: a UNIT variant's value IS its
// tag string (the same value a bare `Op::Eq` pattern tests), so the
// binding reads the slot it already is — no conversion, no second layer
// out of the slot — and each alternative is that same tag test OR'd
// together. Two shapes are asserted here against native rustc:
//
//   1. the aliased arm, including the BINDING read back by an inner
//      `match` (the tag string in, the operator out);
//   2. the diverging `_ => unreachable!(…)` arm that follows it in
//      shir.rs, with its inline `{op:?}` capture.
enum Op {
    Eq,
    Ne,
    Lt,
    Gt,
    Le,
    Ge,
    Concat,
}

enum Expr {
    Bin { op: Op, lhs: i32, rhs: i32 },
    Lit(i32),
}

fn render(e: &Expr) -> String {
    match e {
        Expr::Bin {
            op: op @ (Op::Eq | Op::Ne | Op::Lt | Op::Gt | Op::Le | Op::Ge),
            lhs,
            rhs,
        } => {
            let js = match op {
                Op::Eq => "==",
                Op::Ne => "!=",
                Op::Lt => "<",
                Op::Gt => ">",
                Op::Le => "<=",
                Op::Ge => ">=",
                _ => unreachable!("comparison arm: non-comparison op {op:?}"),
            };
            format!("{} {} {}", lhs, js, rhs)
        }
        Expr::Bin {
            op: Op::Concat,
            lhs,
            rhs,
        } => format!("{} ++ {}", lhs, rhs),
        Expr::Lit(n) => format!("{}", n),
    }
}

fn main() {
    println!("{}", render(&Expr::Bin { op: Op::Gt, lhs: 3, rhs: 4 }));
    println!("{}", render(&Expr::Bin { op: Op::Eq, lhs: 7, rhs: 7 }));
    println!("{}", render(&Expr::Bin { op: Op::Concat, lhs: 1, rhs: 2 }));
    println!("{}", render(&Expr::Lit(42)));
}
