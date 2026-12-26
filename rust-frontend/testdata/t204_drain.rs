fn main() {
    let mut v = vec![1, 2, 3, 4, 5];
    let d = v.drain(1..3);
    for x in d {
        println!("{}", x);
    }
    println!("{}", v.len());
    for x in v.iter() {
        println!("{}", x);
    }
}
