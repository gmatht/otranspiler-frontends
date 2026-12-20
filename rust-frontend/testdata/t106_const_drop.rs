// t106_const_drop — a const whose initializer does not lower must DROP
// THAT ITEM, not refuse the run (the const/static pre-pass's per-item
// isolation, the same policy the linked-fn verify applies).
//
// The class this came from: 17 corpus files recorded
// `expression kind \`cast (\`as\`)\`` at shir.rs:15719 as their FIRST
// blocker — all of them the single `const INT_DOMAIN: (i128, i128) =
// (i64::MIN as i128, …)` of a LINKED shir.rs, not anything in the files
// themselves. One unlowerable initializer in a dependency used to end
// the whole run at a line no entry file had written.
//
// Now: the initializer is lowered under refusal isolation, and a refusal
// drops the item — globals entry, int table, const-array table, static
// type registration all go with it, so nothing later reads a value the
// program never assigned. A USE of a dropped item refuses at its own
// site (t107_const_drop_refuse) — REFUSE > GUESS is unchanged; only the
// boundary moved, exactly like file -> item for linked fns.
//
// Here BIG is never read, so nothing to refuse: the cast is dropped and
// the program runs. rustc accepts the file (an unused const is a
// warning), so the executed-stdout oracle compares real output.
const BIG: i128 = 1i64 as i128;

fn main() {
    println!("hi");
}
