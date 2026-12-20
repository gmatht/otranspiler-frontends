// t111_multi_param_slice — a PAYLOAD-element slice in a MULTI-parameter
// signature now REBUILDS instead of refusing (v0.53), and every branch
// is byte-matched against rustc by the gate.
//
// The class was refused on the belief that the positional channel
// flattens a nested array before the parameters are split (bash
// `"${a[@]}"`), so a split signature could not reassemble it — the
// callee would receive `"Ir::Num,2"` where a payload belongs and a tag
// test would answer on `"I"`. What actually crosses is WRAPPED:
// `payload_slice_arg` reads the declared-type table (`cx.fn_params`),
// and for a payload-element slice emits `{ v: <array> }`, an OBJECT
// `fnArg` passes untouched. Position i+1 therefore holds ONE value and
// the callee's slot is statically known — the single-parameter rebuild
// with a different index:
//
//     setArray(xs, [FieldRead($i+1, "v")])     // i = 1 → $2
//
// which `[].concat`s the unwrapped array into a native local, so len /
// index / element reads all hit a real array again. The setArray IS
// this parameter's binding: no plain `xs = $i+1` may precede it (the
// core routes a FieldRead over that read through the store's String()
// path and freezes the payload as "tag,item"). A SCALAR-element slice
// never gets wrapped and keeps its plain positional binding — nothing
// about it changes shape, which is why only payload-element slices take
// this branch.
//
// Both ends decide from the DECLARED parameter type, never an argument's
// own inference: `let none: [Ir; 0] = []` is Unknown exactly where
// guessing would leave one side wrapped and the other not — so the empty
// case below is the one that pins the rule.
//
// The measured failure this replaces: the callee's first parameter was
// handed element 0 of the flattened list, so `xs.len()` counted string
// characters and the tag test read `"I"`. Both must now equal rustc.
enum Ir {
    Str(String, usize),
    Num(usize),
}

// the slice is the SECOND of two parameters — position 1 is a label,
// position 2 the wrapped array (the index that matters)
fn count(label: &str, xs: &[Ir]) {
    println!("{}: {}", label, xs.len());
}

// the slice is the FIRST parameter — position 0, the mirror of the
// shape above, so the rebuild reads $1 instead of $2
fn tag_of(xs: &[Ir], i: usize) {
    match &xs[i] {
        Ir::Str(_, _) => println!("tag: str"),
        Ir::Num(_) => println!("tag: num"),
    }
}

fn main() {
    let a = [Ir::Num(2), Ir::Str("rm".to_string(), 3)];
    // Unknown inference: the DECLARED param type is the only side that
    // says "wrap", so this is where one-sided wrapping would show up
    let none: [Ir; 0] = [];

    count("count", &a);
    count("empty", &none);

    // the payload read off the rebuilt array: tag at slot 0, field after
    tag_of(&a, 0);
    tag_of(&a, 1);
}
// expected-stdout:
// count: 2
// empty: 0
// tag: num
// tag: str