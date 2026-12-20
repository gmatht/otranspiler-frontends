// t89_slice_pattern — `let [ … ] = subject [else { … }]`: the slice
// pattern that opens dozens of the transpiler's own source files
// (`let [a, b] = ws.as_slice() else { … }`).
//
// The lowering (FRONTEND.md v0.38): the subject hoists ONCE through
// setArray as an adopted array copy, the LENGTH TEST is the match
// (`-eq` for a fixed arity, `-ge` once `..` relaxes it), and each
// position binds with arrayIndex — an element after the rest reads from
// the END (`len - k`), which is Rust's own rule for positions on the
// far side of a rest. A nested pattern recurses into the same tag+slot
// machinery a match arm uses: the element adopts into its own temp and
// slot 0 reads the tag, so a mismatch degrades to the else branch
// exactly where rustc would.
//
// Everything here is checked against rustc through the executed-stdout
// oracle, both the matching and the FALLING-THROUGH cases (the else
// block diverges — `return` — so an If{binds} else{diverge} needs no
// continuation of its own).

enum Color {
    Red,
    Green,
    Blue,
}

fn main() {
    let xs = [10, 20, 30];

    // 1. fixed arity through `.as_slice()`
    let [a, b, c] = xs.as_slice() else {
        println!("fixed: no");
        return;
    };
    println!("fixed: {a} {b} {c}");

    // 2. `..` at the END — the length test relaxes to `-ge`
    let [head, ..] = xs.as_slice() else {
        println!("head: no");
        return;
    };
    println!("head: {head}");

    // 3. `..` at the START — the binding after it reads from the END
    let [.., tail] = xs.as_slice() else {
        println!("tail: no");
        return;
    };
    println!("tail: {tail}");

    // 4. the subject directly (no `.as_slice()`): a proven array is its
    //    own slice view in this model
    let pair = [7, 8];
    let [first, second] = pair else {
        println!("direct: no");
        return;
    };
    println!("direct: {first} {second}");

    // 5. `_` binds nothing, the position still counts
    let [_, middle, _] = xs.as_slice() else {
        println!("wild: no");
        return;
    };
    println!("wild: {middle}");

    // 6. an unbound rest: the length test is the whole match
    let [..] = xs.as_slice() else {
        println!("rest: no");
        return;
    };
    println!("rest: ok");

    // 7. a NESTED enum sub-pattern: each element adopts into its own
    //    temp, slot 0 reads the tag
    let colors = [Color::Red, Color::Blue];
    let [Color::Red, Color::Blue] = colors.as_slice() else {
        println!("colors: no");
        return;
    };
    println!("colors: red blue");

    // 8. the same nested pattern against a NON-matching element — the
    //    tag test fails and the else branch runs (rustc does the same)
    let mixed = [Color::Green, Color::Red];
    let [Color::Red, Color::Blue] = mixed.as_slice() else {
        println!("mixed: else");
        return;
    };
    println!("mixed: unreachable");

    // 9. `if let [ … ] = arr` — the same plan without a diverging else:
    //     the bindings live in the then-branch and the fall-through
    //     runs when the length test fails
    let short = [1, 2];
    if let [x, y] = short.as_slice() {
        println!("iflet-2: {x} {y}");
    } else {
        println!("iflet-2: else");
    }
    if let [x, y, z] = xs.as_slice() {
        println!("iflet-3: {x} {y} {z}");
    } else {
        println!("iflet-3: else");
    }
    if let [x, y, z] = short.as_slice() {
        println!("iflet-mismatch: {x} {y} {z}");
    } else {
        println!("iflet-mismatch: else");
    }

    // 10. `while let [ … ] = arr` — Rust re-runs the scrutinee every
    //     iteration, so the subject assign sits INSIDE the loop; the
    //     pattern failing is what breaks. The nested tag test is what
    //     changes between passes (the array keeps its size, so the
    //     length test alone would never end it).
    let mut flags = [Color::Red, Color::Red, Color::Red];
    let mut i = 0;
    while let [Color::Red, _, _] = flags.as_slice() {
        println!("while-slice: {i}");
        i = i + 1;
        if i == 2 {
            flags = [Color::Green, Color::Red, Color::Red];
        }
    }

    // 11. `while let Some(x) = o` — the option layer re-evaluated each
    //     pass under the None≡"" convention
    let mut o = Some(5);
    while let Some(x) = o {
        println!("while-opt: {x}");
        o = None;
    }

    // 12. a length mismatch: the subject has 2, the pattern wants 3, so
    //     the else runs and `return` diverges out of main
    let [p, q, r] = short.as_slice() else {
        println!("short: else");
        return;
    };
    println!("short: unreachable {p}{q}{r}");
}
// expected-stdout:
// fixed: 10 20 30
// head: 10
// tail: 30
// direct: 7 8
// wild: 20
// rest: ok
// colors: red blue
// mixed: else
// iflet-2: 1 2
// iflet-3: 10 20 30
// iflet-mismatch: else
// while-slice: 0
// while-slice: 1
// while-opt: 5
// short: else
