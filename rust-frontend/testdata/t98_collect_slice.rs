// t98_collect_slice — `.collect()` over a SLICE PARAMETER (its length
// is unknown at the call site): the shir.rs idiom
// (`arguments: args.iter().map(F).collect()`) that first-blockers every
// render_ext_estree/handlers file in the dogfood scoreboard. The
// receiver is Arr with NO length, so the loop bound has to be the
// runtime element count (arrayLen) — never param("len"), which is the
// SCALAR string view of element 0 (the 2026-08-24 core request:
// `${#a}` on an array is bash's length of its first element).
// Two positions, both exercised:
//   statement — `let parts = xs.iter().map(F).collect();` (the
//               accumulator loop, printed so the oracle sees the
//               CONTENT, not just the emit);
//   value     — the chain directly as a struct-field expression (the
//               same statements hoist into a temp, the temp is the
//               field's value).
struct Call {
    tag: String,
    args: Vec<String>,
}

fn shout(s: &String) -> String {
    s.to_uppercase()
}

fn build(xs: &[String]) -> Call {
    let parts: Vec<String> = xs.iter().map(shout).collect();
    println!("{} {}", parts[0], parts.len());
    Call {
        tag: "call".to_string(),
        args: xs.iter().map(shout).collect(),
    }
}

fn main() {
    let v = ["alpha".to_string(), "beta".to_string()];
    let c = build(&v);
    println!("{} {}", c.tag, v.len());
}
