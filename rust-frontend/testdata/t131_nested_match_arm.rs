// t131_nested_match_arm — an arm BODY that is itself a `match` (or an
// `if`) refused with ``expression kind `match```, because the arm-body
// dispatch went to `value_expr` and `value_expr` has no Match arm — even
// though `match_value_node`/`if_value_node` were sitting one call away
// already taking the arm's own BranchTarget.
//
// This is the shape that blocks pathops.rs and its siblings: 491
// `=> match ` sites in this repo, e.g.
//
//     "basename" if words.len() == 1 => match grep_lit_str(&words[0]) {
//         Some(l) => basename(&l, None)?,
//         None => runtime_path("basename", &words[0])?,
//     },
//
// The fix is not a flattening: the nested match is ONE value node in the
// arm's then-list, evaluated exactly where Rust evaluates it (the arm's
// pattern and guard have already matched). Every branch below is
// compared against rustc, including the nested-in-a-guarded-arm case and
// the nested `if`, which shares the dispatch.
fn tag(n: i64, s: &str) -> String {
    match n {
        // the fn-tail target (Return) reaches the nested arms too
        1 => match s {
            "x" => "one/x".to_string(),
            _ => "one/other".to_string(),
        },
        // a nested `if` in an arm body takes the same dispatch
        0 => {
            if s.is_empty() {
                "zero/empty".to_string()
            } else {
                "zero/set".to_string()
            }
        }
        // nested inside a GUARDED arm: the guard must still gate it
        2 if s.is_empty() => match n {
            2 => "two/nested".to_string(),
            _ => "unreachable".to_string(),
        },
        _ => "many".to_string(),
    }
}

// a nested match whose result is BOUND, not returned
fn bound(n: i64) -> i64 {
    let mut total = 0;
    let v = match n {
        0 => match n + 1 {
            1 => 10,
            _ => 11,
        },
        _ => 7,
    };
    total = total + v;
    total
}

// the STATEMENT-position twin: a Unit target must keep the dispatch it
// always had — a tail `if` there is `if_stmt` (no else needed, binds
// nothing), never `if_value_node`. Routing it to the value builder asks
// for an else and binds a value, which is what made four files that used
// to lower stop lowering.
fn report(n: i64) -> i64 {
    let mut out = 0;
    match n {
        0 => {
            if n == 0 {
                out = out + 1;
            }
        }
        _ => {
            out = out + 10;
        }
    }
    out
}

fn main() {
    println!("{}", tag(1, "x"));
    println!("{}", tag(1, "y"));
    println!("{}", tag(0, ""));
    println!("{}", tag(0, "y"));
    println!("{}", tag(2, ""));
    println!("{}", tag(2, "y"));
    println!("{}", tag(9, "y"));
    println!("{}", bound(0));
    println!("{}", bound(5));
    println!("{}", report(0));
    println!("{}", report(1));
}
// expected-stdout:
// one/x
// one/other
// zero/empty
// zero/set
// two/nested
// many
// many
// 10
// 7
// 1
// 10
