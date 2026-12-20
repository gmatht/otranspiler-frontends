// t120_match_guard_arms — `match` arms carrying a GUARD, the class that
// used to refuse at the whole match expression ("match guard"). The
// dominant corpus shape is a payload arm plus `if` on a bound field
// (transforms/text_ops.rs: `IrStmt::Expr(IrExpr::Call { func, args })
// if func == "pipeline"`), so the pins cover guard-on-binding in both
// statement and value position, a later arm for the SAME variant, and
// the `_` catchall.
//
// Lowering: ordered chain over a `__sh2g` flag — arms are tested in
// source order, each test requires the flag still unset, and a matching
// arm sets it before its body. Exact: rustc takes the first arm whose
// pattern AND guard both match; the flag reproduces "pattern matched,
// guard failed, try the next arm", which the reverse-fold chain cannot
// express without duplicating the remaining chain.
enum Op {
    Add(u32),
    Mul(u32),
}

fn main() {
    let a = Op::Add(3);
    let mut total = 0;
    match a {
        Op::Add(n) if n > 2 => {
            total += n;
        }
        Op::Add(n) => {
            total += n + 100;
        }
        _ => {
            total += 1000;
        }
    }

    let b = Op::Mul(4);
    match b {
        Op::Mul(n) if n < 4 => {
            total += n * 2;
        }
        Op::Mul(_) => {
            total += 5;
        }
        _ => {
            total += 7;
        }
    }

    let c = Op::Add(1);
    let tag = match c {
        Op::Add(n) if n == 1 => "one",
        Op::Add(n) if n == 2 => "two",
        _ => "other",
    };
    println!("{} {}", total, tag);
}
