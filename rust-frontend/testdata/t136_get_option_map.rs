// t136_self_field_array_refuse — a REFUSAL PIN, and the record of a
// lowering that was written, pinned, and then WITHDRAWN because the
// oracle said it was wrong.
//
// The shape is the one every Lexer accessor in this repo is written as:
//
//     self.tokens.get(self.cur).map(|(token, _, _)| token)
//
// Three pieces have to agree:
//
//   1. `.get(i)` on a PROVEN array is `Option<&T>` — the indexed twin of
//      `first()`, and exact for the same reason (an out-of-range read IS
//      None, which the store's `''` already is). LOWERED.
//   2. the closure takes a TUPLE pattern, so the payload destructures by
//      slot. LOWERED AND PINNED — and it passed the frontend gate.
//   3. the RECEIVER is a field behind a `&self` method (`self.tokens`).
//      NOT LOWERED, and this is what the withdrawal is about.
//
// The measured failure: with (1) and (2) in place the pin compiled,
// emitted, and passed the deserializer, but the JS printed "none" where
// rustc printed "word echo" — the receiver never resolved, so every
// `Some` answered absent. Shipping it would have RAISED the dogfood
// score (the scoreboard counts a file that simply does not refuse) while
// lowering the accessors to code that reports an empty token stream.
//
// So the class is refused at the closure, which is the first point the
// tuple is needed, and the reason is the RECEIVER — not the tuple. The
// comment on the `map` arm in main.rs carries the same note. When field
// reads through `&self` resolve, (2) comes back with the pin.
//
// What this file pins today: the emit FAILS, i.e. the withdrawn lowering
// has not quietly come back without a passing oracle.
enum Token {
    Word(String),
    Punct(char),
}

struct Lexer {
    tokens: Vec<(Token, usize, usize)>,
    cur: usize,
}

impl Lexer {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.cur).map(|(token, _, _)| token)
    }
}

fn main() {
    let tokens = vec![(Token::Word("echo".to_string()), 1usize, 2usize)];
    let lx = Lexer { tokens, cur: 0 };
    match lx.peek() {
        Some(Token::Word(w)) => println!("word {}", w),
        _ => println!("none"),
    }
}
