// t121_guard_str_field — the shape the census named most often
// (transforms/text_ops.rs): a payload arm whose guard compares a BOUND
// STRING field to a literal —
//
//     IrStmt::Expr(IrExpr::Call { func, args }) if func == "pipeline" => …
//
// Two arms for the same variant, the first guarded, so a guard that
// failed must fall through to the second (the flag rule), plus a
// unit-variant arm after them.
enum Cmd {
    Pipe(String),
    Plain(String),
    Stop,
}

fn main() {
    let a = Cmd::Pipe("pipeline".to_string());
    match a {
        Cmd::Pipe(s) if s == "pipeline" => println!("pipeline arm"),
        Cmd::Pipe(s) => println!("pipe arm {}", s),
        Cmd::Plain(s) => println!("plain {}", s),
        Cmd::Stop => println!("stop"),
    }

    let b = Cmd::Pipe("other".to_string());
    match b {
        Cmd::Pipe(s) if s == "pipeline" => println!("pipeline arm"),
        Cmd::Pipe(s) => println!("pipe arm {}", s),
        Cmd::Plain(s) => println!("plain {}", s),
        Cmd::Stop => println!("stop"),
    }

    let c = Cmd::Stop;
    match c {
        Cmd::Pipe(s) if s == "pipeline" => println!("pipeline arm"),
        Cmd::Pipe(s) => println!("pipe arm {}", s),
        Cmd::Plain(s) => println!("plain {}", s),
        Cmd::Stop => println!("stop"),
    }
}
