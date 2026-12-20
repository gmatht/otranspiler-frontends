// t76_try_lock_refuse — the interior-mutability class's standing
// boundary: `try_lock()` answers Option<Guard>, so its RESULT branches
// and a poisoned-lock Err carries a different action. Model-erasing the
// guard is exact only for the INFALLIBLE acquisition (lock/read/write/
// borrow), where there is no Err arm to distinguish; accepting try_lock
// would pick the Ok arm by guess. REFUSE > GUESS — the emit must fail.
use std::sync::Mutex;

static M: Mutex<i64> = Mutex::new(0);

fn main() {
    let attempt = M.try_lock();
    println!("{:?}", attempt.is_ok());
}