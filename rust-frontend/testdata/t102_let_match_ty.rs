// t102_let_match_ty — `let x = match … { … }` must register the
// binding's TYPE, not only its value.
//
// `lower_local`'s Match arm called `match_value_node` and returned
// WITHOUT inserting into `cx.vars`, while the `Expr::If` arm directly
// below it has always done `cx.vars.insert(name, branch_ty(..))`.
// rustc guarantees a match's arms all have one type and `infer_ty`'s
// Match arm already reads the FIRST provable one — the result was
// simply dropped. Consequence: `let s = match … { … => "==", … }`
// followed by `s.to_string()` refused `method \`to_string\` on
// receiver` (the binding read as Unknown while its value was proven
// one line earlier). That line — `js_op.to_string()` at
// shir.rs:67730, inside `expr_to_estree` — was the FIRST blocker on
// 59 of 235 corpus files, i.e. every file that inherited the wall
// after `as_ref` and the `@`-alias were cleared.
//
// The assertion that fails without the fix: `s.to_string()` maps to
// `<identity>` ONLY on a PROVEN `Ty::Str` receiver. An unknown
// receiver refuses outright, so native rustc and the lowered JS can
// never disagree here — the probe either lowers and matches, or does
// not lower at all.
enum Op {
    Eq,
    Ne,
    Concat,
}

fn js(op: Op) -> String {
    let s = match op {
        Op::Eq => "==",
        Op::Ne => "!=",
        _ => unreachable!("non-comparison op {op:?}"),
    };
    s.to_string()
}

fn main() {
    println!("{}", js(Op::Eq));
    println!("{}", js(Op::Ne));
}
