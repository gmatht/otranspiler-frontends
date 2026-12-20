// t88_enum_payload — an enum's PAYLOAD fields: construction, the three
// pattern spellings that destructure them, and `let … else`.
//
// The representation (FRONTEND.md v0.37): a payload value is the native
// ARRAY `[tag, field0, field1, …]` in DECLARATION order, and a unit
// variant is its plain tag STRING — so a match ADOPTS the subject
// through setArray (a plain store-read assign would String() it to
// "tag,field") and reads every arm's tag from slot 0, which is exact
// for BOTH shapes: an adopted unit value is `[tag]`, so slot 0 holds
// the same tag string either way.
//
// Covered here: tuple / struct / unit variants, a literal field
// (`cond: false` — two arms, same tag, different field test), `..` and
// `_` inside patterns, an or-pattern whose two variants store their
// bindings in the SAME slots (and the slot-conflict refusal it
// documents), nested `Some`/`None` under the None≡"" option layer, and
// a diverging `else` on the destructuring let.

#[derive(Debug)]
enum Ctx {
    Pipe(i32),
    Exec { cmd: i32, cond: bool },
    Chain(i32),
    Stop,
}

#[derive(Debug)]
enum Node {
    While { cond: i32, body: i32 },
    For { iter: i32, body: i32, var: i32 },
    Nothing,
}

#[derive(Debug)]
enum Stmt {
    Return(Option<i32>),
    Exit(Option<i32>),
    Nop,
}

fn pick(c: &Ctx) -> i32 {
    match c {
        Ctx::Pipe(v) => v * 10,
        // `c: &Ctx` puts every binding in a default binding mode of
        // `&i32` — the two arms that RETURN the field deref it
        Ctx::Exec { cmd, cond: true } => *cmd,
        Ctx::Exec { cmd, cond: false } => *cmd + 100,
        Ctx::Chain(_) => -1,
        Ctx::Stop => 0,
    }
}

// the or-pattern: `cond` and `body` sit in the SAME slots in both
// variants (While's cond=0/body=1, For's iter=0/body=1), which is the
// only shape one set of binding assigns can serve
fn walk(n: &Node) -> i32 {
    match n {
        Node::While { cond, body } | Node::For { iter: cond, body, var: _ } => cond + body,
        Node::Nothing => -7,
    }
}

// a payload field that is itself an OPTION: None≡"" lets both arms
// share the tag test and differ only on the field
fn val(s: &Stmt) -> i32 {
    match s {
        Stmt::Return(Some(e)) | Stmt::Exit(Some(e)) => e * 3,
        Stmt::Return(None) => -1,
        Stmt::Exit(None) => -2,
        Stmt::Nop => 0,
    }
}

// the destructuring `let`: the else block diverges (rustc requires it),
// so `If(test){binds} else {else}` needs no fall-through
fn tail(c: &Ctx) -> i32 {
    let Ctx::Pipe(v) = c else { return -99; };
    v + 1
}

// `if let` over an enum — the pattern test replaces the condition and
// the bindings enter the THEN branch. A payload subject adopts through
// setArray and reads slot 0 as its tag (the match arm's own rule), so
// the payload arm and the unit arm share one hoist. This is the tail /
// value form (`if_value_node`), which has its own lowering path.
fn iflet(c: &Ctx) -> i32 {
    if let Ctx::Pipe(v) = c {
        v * 2
    } else {
        -5
    }
}

// the UNIT arm of the same enum: no field reads at all, just the tag
// compared against slot 0 of the adopted copy
fn iflet_unit(c: &Ctx) -> i32 {
    if let Ctx::Stop = c {
        7
    } else {
        -6
    }
}

fn main() {
    let a = Ctx::Pipe(5);
    let b = Ctx::Exec { cmd: 7, cond: false };
    let d = Ctx::Exec { cmd: 7, cond: true };
    let s = Ctx::Stop;
    println!("{}", pick(&a));
    println!("{}", pick(&b));
    println!("{}", pick(&d));
    println!("{}", pick(&s));
    println!("{}", walk(&Node::While { cond: 4, body: 6 }));
    println!("{}", walk(&Node::For { iter: 4, body: 6, var: 9 }));
    println!("{}", walk(&Node::Nothing));
    println!("{}", val(&Stmt::Return(Some(2))));
    println!("{}", val(&Stmt::Exit(Some(2))));
    println!("{}", val(&Stmt::Return(None)));
    println!("{}", val(&Stmt::Exit(None)));
    println!("{}", val(&Stmt::Nop));
    println!("{}", tail(&a));
    println!("{}", tail(&s));
    println!("{}", iflet(&a));
    println!("{}", iflet(&s));
    println!("{}", iflet_unit(&s));
    println!("{}", iflet_unit(&a));
    // STATEMENT position — the other lowering path (`if_stmt`), whose
    // bindings also enter the then-branch
    if let Ctx::Pipe(v) = a {
        println!("stmt-iflet {v}");
    } else {
        println!("stmt-iflet else");
    }
    if let Ctx::Stop = a {
        println!("stmt-unit then");
    } else {
        println!("stmt-unit else");
    }
}
// expected-stdout:
// 50
// 107
// 7
// 0
// 10
// 10
// -7
// 6
// 6
// -1
// -2
// 0
// 6
// -99
// 10
// -5
// 7
// -6
// stmt-iflet 5
// stmt-unit else
