// t105_extend_payload — `Vec::new()`, `push` and `extend` over both
// SCALAR and PAYLOAD elements, and the element read that makes a
// payload visible again. Every rule below was measured printing
// something DIFFERENT from rustc before it was written:
//
//  1. An array value stores through setArray. `Vec::new()` used to ride
//     a plain Assign, which the core renders `sh2.vars.v = String([])` —
//     the SCALAR store, with `arrays` never written. Every later
//     arrayLen/arrayIndex then read the scalar view: two payload pushes
//     printed `len 4` (`String([['E::A','1','2']]).length`) where rustc
//     prints `len 2`, and `v[0]` printed "".
//
//  2. An append carries its element AS-IS: setVar + a Splice concat.
//     Both `setArrayAppend` and `assign(…, "+=")` flatten a
//     native-array element — the bash `arr+=(…)` field-split convention
//     — so a payload `[tag, f0, f1]` would land as THREE entries.
//
//  3. An array-backed element READS raw (`arrayItems(v).at(i)`):
//     `arrayIndex` is bash `${a[i]}` and String()s the element, joining
//     a payload to "tag,f0", so `match &v[1]` matched no arm and
//     printed NOTHING where rustc printed its line. The read knows it
//     is array-backed because `infer_ty` now proves the element type
//     from a `let …: Vec<E>` annotation — `Vec::new()` alone proves
//     nothing about E.
//
// extend covers all four source forms the corpus uses: a moved plain
// path, a `vec![…]` literal, an iterator chain (`.iter().cloned()`), and
// a call returning a Vec.

#[derive(Debug, Clone)]
enum Op {
    Add(i32, i32),
    Set(String),
    Nop,
}

fn incoming() -> Vec<i32> {
    vec![4, 5]
}

fn main() {
    // (1) + (2): the store and the append
    let mut ops: Vec<Op> = Vec::new();
    ops.push(Op::Add(1, 2));
    ops.push(Op::Nop);
    println!("len {}", ops.len());

    // (3): read a payload element back out
    match &ops[0] {
        Op::Add(a, b) => println!("add {} {}", a, b),
        Op::Set(s) => println!("set {}", s),
        Op::Nop => println!("nop"),
    }
    match &ops[1] {
        Op::Add(_, _) => println!("?"),
        Op::Set(_) => println!("?"),
        Op::Nop => println!("nop"),
    }

    // extend: a moved path, a literal, an iterator chain
    let mut moved: Vec<Op> = Vec::new();
    moved.push(Op::Set("x".to_string()));
    let mut all: Vec<Op> = Vec::new();
    all.extend(moved);
    all.extend(vec![Op::Nop]);
    all.extend(ops.iter().cloned());
    println!("all {}", all.len());
    match &all[0] {
        Op::Set(s) => println!("set {}", s),
        _ => println!("other"),
    }
    match &all[2] {
        Op::Add(a, b) => println!("add {} {}", a, b),
        _ => println!("other"),
    }
    match &all[3] {
        Op::Nop => println!("nop"),
        _ => println!("other"),
    }

    // scalars ride the same append shape, including a call source
    let mut nums: Vec<i32> = Vec::new();
    nums.push(1);
    nums.extend(vec![2, 3]);
    nums.extend(incoming());
    println!("nums {} {} {}", nums.len(), nums[0], nums[4]);

    let mut words: Vec<String> = Vec::new();
    words.push("a".to_string());
    words.extend(vec!["b".to_string(), "c".to_string()]);
    println!("words {} {} {}", words.len(), words[0], words[2]);
}
// expected-stdout:
// len 2
// add 1 2
// nop
// all 4
// set x
// add 1 2
// nop
// nums 5 1 5
// words 3 a c
