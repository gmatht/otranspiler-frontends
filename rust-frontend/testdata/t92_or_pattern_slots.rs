// t92_or_pattern_slots — an or-pattern whose BRANCHES read the same
// name from DIFFERENT slots: `Block(body)` is field 0 of its variant
// while `Function { body, .. }` puts `body` behind `name`, so one
// binding assign cannot serve both (the class-stable refusal this
// replaces). The lowering re-tests the SAME hoisted subject per
// alternative, first match wins — pure reads of a copy adopted once,
// so nothing is evaluated twice. Both branches are exercised below, in
// both the value and the statement form of the match.
#[derive(Debug)]
enum St {
    Block(i32),
    Function { name: i32, body: i32 },
    Expr,
}

// three alternatives, two different slots, one SAME-slot control arm
#[derive(Debug)]
enum W {
    While { cond: i32, body: i32 },
    Loop { body: i32, label: i32 },
    Never,
}

fn body_of(s: &St) -> i32 {
    match s {
        St::Block(body) | St::Function { body, .. } => body * 2,
        St::Expr => -1,
    }
}

fn pick(w: &W) -> i32 {
    match w {
        // While's body is slot 2, Loop's body is slot 1 — the conflict
        W::While { body, .. } | W::Loop { body, .. } => body + 10,
        W::Never => 0,
    }
}

// a binding at the SAME slot in every branch (t88's shape) still takes
// the single-assign path — `Block(n)` is field 0 and `Function { name }
// ` is field 0 too, so one assign serves both
fn same(s: &St) -> i32 {
    match s {
        St::Block(n) | St::Function { name: n, .. } => n * 3,
        St::Expr => -2,
    }
}

fn main() {
    let b = St::Block(4);
    let f = St::Function { name: 7, body: 9 };
    let e = St::Expr;
    println!("{}", body_of(&b));
    println!("{}", body_of(&f));
    println!("{}", body_of(&e));

    let w1 = W::While { cond: 2, body: 5 };
    let w2 = W::Loop { body: 6, label: 3 };
    let w3 = W::Never;
    println!("{}", pick(&w1));
    println!("{}", pick(&w2));
    println!("{}", pick(&w3));
    println!("{}", same(&b));
    println!("{}", same(&f));
    println!("{}", same(&e));

    // statement form — the bindings still enter the then-branch before
    // the arm's body runs
    match b {
        St::Block(body) | St::Function { body, .. } => println!("stmt body={}", body),
        St::Expr => println!("stmt expr"),
    }
    match f {
        St::Block(body) | St::Function { body, .. } => println!("stmt body={}", body),
        St::Expr => println!("stmt expr"),
    }
}
// expected-stdout:
// 8
// 18
// -1
// 15
// 16
// 0
// 12
// 21
// -2
// stmt body=4
// stmt body=9
