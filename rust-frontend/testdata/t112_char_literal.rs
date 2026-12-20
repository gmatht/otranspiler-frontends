// t112_char_literal — `char` lowers as a one-character string, the single
// arm behind the `literal type (only integers, strings, bools)` class
// (6 corpus files, every one of them `x.contains('_')` / `starts_with('@')`
// / `var.contains('[')`).
//
// Equivalence (each branch below is compared against rustc's own stdout):
//   1. string predicates over a char ARG — `contains('_')`, `starts_with`,
//      `ends_with` — are the same 1-character substring test on both
//      sides, so the existing (Ty::Str, …) arms fire unchanged.
//   2. `c == '_'` / `c != 'x'` in a CONDITION must take STRING equality:
//      `eq_op` had to learn that a char literal is textual, or the pair
//      would render numeric `-eq` and answer false for every character
//      (a non-number parses as NaN / errors in bash).
//   3. `match c { 'x' => … }` — a char PATTERN is the same
//      one-character equality test, with the four characters that would
//      corrupt the test grammar's quoting refused (a refusal pin lives in
//      t113).
//   4. a char in PRINT position prints itself — `{}` formatting of a char
//      and of a 1-char string are byte-identical.
//
// Deliberately NOT covered (still refused, and the refusal is the point):
// `'a' as u8` — casts refuse outright, so char can never be mistaken for
// an integer; `c >= 'a'` — the test grammar's numeric `-ge` would error
// on a non-number, so ordered comparison over chars keeps refusing.
// REFUSE > GUESS holds exactly where the equivalence breaks down.
fn main() {
    let fname = "my_file.rs";
    if fname.contains('_') {
        println!("contains underscore");
    }
    if !fname.contains('~') {
        println!("no tilde");
    }

    let path = "/usr/local";
    if path.starts_with('/') && path.ends_with('l') {
        println!("path ok");
    }
    if path.starts_with('~') || path.contains('$') {
        println!("unreachable");
    } else {
        println!("path clean");
    }

    // condition position: string equality, both senses
    let c = 'x';
    if c == 'x' {
        println!("eq x");
    }
    if c != '_' {
        println!("not underscore");
    }
    if c == 'x' || c == 'y' {
        println!("one of xy");
    }

    // print position
    println!("char={}", c);
    println!("marker={}", '_');

    // a `Vec<&str>` receiver keeps its own (Arr, Str) rule — the char
    // arm must not disturb the array path
    let names = ["alpha", "beta"];
    if names.contains(&"beta") {
        println!("has beta");
    }

    // char PATTERN in match
    match c {
        'x' => println!("match x"),
        'y' => println!("match y"),
        '_' => println!("match underscore"),
        _ => println!("match other"),
    }
}