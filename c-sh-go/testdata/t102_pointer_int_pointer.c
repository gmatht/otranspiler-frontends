// t102_pointer_int_pointer: pointer -> integer -> pointer round trip, then
// dereference. This is normal C, but it is not a Fil-C pattern: the integer
// round trip loses pointer provenance/capability.
#include <stdio.h>
#include <stdint.h>

int main(void) {
    int x = 5;
    int *p = &x;
    uintptr_t addr = (uintptr_t)p;
    int *q = (int *)addr;
    *q = 9;
    printf("%d\n", *q);
    return 0;
}
