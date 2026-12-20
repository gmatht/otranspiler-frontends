// t95_collect_value — `SRC.iter().map(F).collect()` in VALUE position,
// which the statement form (`let D = …` / `D = …`) never reached:
//
//   1. `.len()` RECEIVER — `xs.iter().map(f).collect::<Vec<i32>>().len()`:
//      the chain hoists into its temp and the method dispatch reads the
//      TEMP, the same hoist `hoist_for_value` applies to field/method
//      leaves.
//   2. for-loop SOURCE — `for v in xs.iter().map(f).collect()`: the
//      result rides `arrayItems` (the native-array read `let b = a`
//      lowers through), NOT `getVar`, whose scalar view returns element
//      0 — with getVar this loop printed exactly ONE of three elements.
//   3. the same with `.filter(...)`, whose element carries a REFERENCE
//      type (`Vec<&i32>`), so `*w` derefs through.
//
// Every source is a literal-built local: a chain needs a PROVEN length
// for its literal loop bound, and a `Vec` parameter carries none (it
// still refuses "iterator source length unproven" — unchanged).
// Oracle: native rustc compile+run vs A1 -> ESTree -> JS, byte for byte.

fn main() {
    let xs = vec![1, 2, 3];
    let n = xs.iter().map(|x| x * 2).collect::<Vec<i32>>().len();
    println!("len {}", n);
    for v in xs.iter().map(|x| x * 10).collect::<Vec<i32>>() {
        println!("v {}", v);
    }
    let zs = vec![6, 7, 8];
    for w in zs.iter().filter(|x| **x > 6).collect::<Vec<&i32>>() {
        println!("w {}", *w);
    }
}