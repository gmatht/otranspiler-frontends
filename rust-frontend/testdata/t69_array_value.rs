// t69_array_value — a proven ARRAY read in VALUE position is the array
// itself. Both methods consume the native JS array from the arrays
// store: `arrayItems(name)` (a copy — Rust's borrow rules make a
// shared value read observable only via its elements). The old
// lowering read `getVar(name)` — the SCALAR view of the vars store —
// which resolves to "" for a setArray-backed name, so `parts.join`
// died with ".join is not a function" and `set.contains` with
// ".includes is not a function". Local annotations erase, so the Arr
// proof comes from the vec![] literal's inferred element type.
fn main() {
    let parts: Vec<String> = vec!["a".to_string(), "b".to_string()];
    println!("{}", parts.join("-"));
    let set: Vec<String> = vec!["x".to_string(), "y".to_string()];
    if set.contains(&"y".to_string()) {
        println!("has-y");
    }
    if set.contains(&"z".to_string()) {
        println!("has-z");
    } else {
        println!("no-z");
    }
}
