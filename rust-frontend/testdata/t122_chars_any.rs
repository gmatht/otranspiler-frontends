// t122_chars_any — `S.chars().any(|c| c == 'x')`, the class that blocked
// both transformation passes (text_ops.rs: `flags.chars().any(|c| c ==
// 'p')`). Lowered as strContains(S, "x"): `chars()` yields one SCALAR
// VALUE per char, so "any equal to this character" IS substring
// containment of that one character.
//
// Shapes pinned: a hit and a miss, a punctuation char, the negated form
// (`!….any(..)` — in a CONDITION, so it exercises the Bool proof the
// hoist needs), a non-ASCII scalar (proving scalar values, not bytes),
// and the VALUE position (`let has = ….any(..)`).
fn main() {
    let flags = "abcp";
    let mut count = 0;
    if flags.chars().any(|c| c == 'p') {
        count += 1;
    }
    if flags.chars().any(|c| c == 'z') {
        count += 10;
    }
    let other = "gr-i";
    if other.chars().any(|c| c == '-') {
        count += 100;
    }
    if !flags.chars().any(|c| c == 'a') {
        count += 1000;
    }
    let uni = "h\u{e9}llo";
    if uni.chars().any(|c| c == '\u{e9}') {
        count += 7;
    }
    println!("{}", count);
    let has_c = flags.chars().any(|c| c == 'c');
    println!("{}", has_c);
}
