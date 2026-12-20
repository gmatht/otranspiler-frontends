// t119_contains_int — Vec::contains on a PROVEN int-element array:
// JS arr.includes compares SameValueZero (numbers by value), and no
// NaN can occur — floats refuse at the literal, so every stored element
// is a decimal-string-backed int. The Str-element arm (arr.includes on
// strings) was already proven by the corpus; a tuple element still
// refuses (includes compares by reference — deep equality needed).
fn main() {
    let v = [1, 2, 3];
    let has2 = v.contains(&2);
    if has2 { println!("yes"); }
    let has9 = v.contains(&9);
    if has9 { println!("no"); } else { println!("absent"); }
    let names = ["a", "b"];
    let has_b = names.contains(&"b");
    if has_b { println!("has b"); }
}
