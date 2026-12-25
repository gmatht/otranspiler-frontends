// t_assoc_fn — associated function call on a local type.
enum Foo { A, B }

impl Foo {
    fn make() -> i32 { 42 }
}

fn main() {
    let x = Foo::make();
    println!("{}", x);
}