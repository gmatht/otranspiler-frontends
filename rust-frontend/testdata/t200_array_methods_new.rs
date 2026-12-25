// t_array_methods_new — insert, remove, count, nth, map, any on array receivers.
fn main() {
    let mut v = vec![1, 2, 3];
    v.insert(1, 9);
    let r = v.remove(0);
    println!("{}", r);
    let c = v.len();
    println!("{}", c);
    let m = vec![1, 2, 3].iter().map(|x| *x + 1).collect::<Vec<i32>>();
    println!("{}", m[0]);
    let a = v.iter().any(|x| *x == 2);
    println!("{}", a);
    let n = v.iter().nth(1);
    println!("{}", n.unwrap_or(&0));
}
