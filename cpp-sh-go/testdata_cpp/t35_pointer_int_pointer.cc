// t35_pointer_int_pointer: pointer -> integer -> pointer round trip, then
// dereference. This is normal C++, but it is not a Fil-C pattern: the integer
// round trip loses pointer provenance/capability. C-style casts keep this in
// the frontend's expressible subset (reinterpret_cast is refused).
#include <cstdio>
#include <cstdint>

int main() {
    int x = 5;
    int *p = &x;
    uintptr_t addr = (uintptr_t) p;
    int *q = (int *) addr;
    *q = 9;
    printf("%d\n", *q);
    return 0;
}
